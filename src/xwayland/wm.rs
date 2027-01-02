// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! X11 window manager for the `Xwayland` `-wm` socket.
//!
//! The thread owns the `x11rb` connection. Events go to the compositor through a calloop
//! channel. Commands come back through `std::sync::mpsc`. That is the mpsc client: it is not
//! a substitute for the `Xwayland` process.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Receiver;

use calloop::channel::Sender;
use tracing::warn;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::composite::{self, Redirect};
use x11rb::protocol::xfixes::{self, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigWindow,
    ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, GetPropertyReply,
    InputFocus, PropMode, Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, StackMode,
    Window, WindowClass,
};
use x11rb::protocol::{Event, xproto};
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_FROM_PARENT, CURRENT_TIME, NONE};

use super::msg::{HostEvent, WindowInfo, WmCommand};

const CHUNK: usize = 64 * 1024;

struct Atoms {
    wm_protocols: Atom,
    wm_delete: Atom,
    wm_take_focus: Atom,
    wm_name: Atom,
    wm_class: Atom,
    wm_state: Atom,
    net_wm_name: Atom,
    net_wm_state: Atom,
    net_wm_window_type: Atom,
    net_supporting: Atom,
    net_supported: Atom,
    net_active: Atom,
    wm_transient: Atom,
    clipboard: Atom,
    primary: Atom,
    targets: Atom,
    utf8: Atom,
    text: Atom,
    string: Atom,
    incr: Atom,
    wl_surface_id: Atom,
    wl_surface_serial: Atom,
    gefach_sel: Atom,
    plain: Atom,
    plain_utf8: Atom,
    /// `WM_S0`. Xwayland calls `ListenOnOpenFD` only after a client owns this selection.
    wm_sn: Atom,
}

struct WinFlags {
    delete: bool,
    take_focus: bool,
}

struct PendingReq {
    requestor: Window,
    selection: Atom,
    target: Atom,
    property: Atom,
    time: u32,
}

enum ConvertDest {
    Targets {
        primary: bool,
    },
    ToFd {
        file: std::fs::File,
        buf: Vec<u8>,
        incr: bool,
    },
}

struct IncrOut {
    requestor: Window,
    property: Atom,
    bytes: Vec<u8>,
    pos: usize,
}

struct Wm {
    conn: RustConnection<DefaultStream>,
    root: Window,
    wm_window: Window,
    atoms: Atoms,
    names: HashMap<Atom, String>,
    interned: HashMap<Vec<u8>, Atom>,
    windows: HashMap<Window, WinFlags>,
    time: u32,
    mimes_clip: Vec<String>,
    mimes_primary: Vec<String>,
    own_clip: bool,
    own_primary: bool,
    token: u64,
    pending_req: HashMap<u64, PendingReq>,
    convert: Option<(Atom, ConvertDest)>,
    incr_out: Option<IncrOut>,
    host: Sender<HostEvent>,
    cmds: Receiver<WmCommand>,
    wake: UnixStream,
    /// Composite overlay. It covers the screen and is not a client window.
    overlay: Window,
}

pub fn run(
    stream: UnixStream,
    host: Sender<HostEvent>,
    cmds: Receiver<WmCommand>,
    wake: UnixStream,
) {
    let mut wm = match Wm::handshake(stream, host.clone(), cmds, wake) {
        Ok(wm) => wm,
        Err(err) => {
            warn!("XWM handshake: {err}");
            let _ = host.send(HostEvent::Failed(err));
            return;
        }
    };
    if let Err(err) = wm.pump() {
        warn!("XWM: {err}");
    }
    let _ = wm.host.send(HostEvent::Died);
}

impl Wm {
    fn handshake(
        stream: UnixStream,
        host: Sender<HostEvent>,
        cmds: Receiver<WmCommand>,
        wake: UnixStream,
    ) -> Result<Self, String> {
        let (stream, _) = DefaultStream::from_unix_stream(stream).map_err(|err| err.to_string())?;
        let conn = RustConnection::connect_to_stream(stream, 0).map_err(|err| err.to_string())?;
        let root = conn.setup().roots.first().ok_or("Xwayland advertised no screen")?.root;
        let visual = conn.setup().roots[0].root_visual;
        let wm_window = conn.generate_id().map_err(|err| err.to_string())?;
        conn.create_window(
            COPY_FROM_PARENT as u8,
            wm_window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )
        .map_err(|err| err.to_string())?
        .check()
        .map_err(|err| err.to_string())?;
        let mut interned = HashMap::new();
        let atoms = intern_all(&conn, &mut interned)?;
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(
                EventMask::SUBSTRUCTURE_REDIRECT
                    | EventMask::SUBSTRUCTURE_NOTIFY
                    | EventMask::STRUCTURE_NOTIFY
                    | EventMask::PROPERTY_CHANGE,
            ),
        )
        .map_err(|err| err.to_string())?
        .check()
        .map_err(|err| format!("another window manager is already running: {err}"))?;
        // Rootless Xwayland creates a wl_surface only after this client has
        // CompositeRedirectSubwindows(Manual). Without it the X window maps and stays invisible.
        let overlay = redirect_manual(&conn, root)?;
        let _ = conn.change_property32(
            PropMode::REPLACE,
            root,
            atoms.net_supporting,
            AtomEnum::WINDOW,
            &[wm_window],
        );
        let _ = conn.change_property32(
            PropMode::REPLACE,
            root,
            atoms.net_supported,
            AtomEnum::ATOM,
            &[
                atoms.net_active,
                atoms.net_supporting,
                atoms.net_wm_name,
                atoms.net_wm_state,
                atoms.net_wm_window_type,
            ],
        );
        let _ = conn.change_property32(
            PropMode::REPLACE,
            wm_window,
            atoms.net_supporting,
            AtomEnum::WINDOW,
            &[wm_window],
        );
        let _ = conn.change_property8(
            PropMode::REPLACE,
            wm_window,
            atoms.net_wm_name,
            atoms.utf8,
            b"gefach",
        );
        let _ = conn.map_window(wm_window);
        if conn.extension_information(xfixes::X11_EXTENSION_NAME).ok().flatten().is_some() {
            let _ = xfixes::query_version(&conn, 5, 0).map(|cookie| cookie.reply());
            let mask = SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE;
            let _ = xfixes::select_selection_input(&conn, wm_window, atoms.clipboard, mask);
            let _ = xfixes::select_selection_input(&conn, wm_window, atoms.primary, mask);
        }
        // Xwayland keeps the listen sockets open but does not accept on them until some
        // client owns WM_S0. Without that, xprop (xdg-mime, wl-copy, Kate) sits in the
        // accept queue forever.
        let _ = conn.change_property32(
            PropMode::REPLACE,
            wm_window,
            atoms.wm_sn,
            AtomEnum::WINDOW,
            &[wm_window],
        );
        conn.set_selection_owner(wm_window, atoms.wm_sn, CURRENT_TIME)
            .map_err(|err| err.to_string())?
            .check()
            .map_err(|err| format!("WM_S0 selection: {err}"))?;
        conn.flush().map_err(|err| err.to_string())?;
        Ok(Self {
            conn,
            root,
            wm_window,
            atoms,
            names: HashMap::new(),
            interned,
            windows: HashMap::new(),
            time: CURRENT_TIME,
            mimes_clip: Vec::new(),
            mimes_primary: Vec::new(),
            own_clip: false,
            own_primary: false,
            token: 1,
            pending_req: HashMap::new(),
            convert: None,
            incr_out: None,
            host,
            cmds,
            wake,
            overlay,
        })
    }

    fn client_window(&self, window: Window) -> bool {
        window != self.root && window != self.wm_window && window != self.overlay
    }

    fn pump(&mut self) -> Result<(), String> {
        loop {
            self.drain_cmds()?;
            let mut pollfds = [
                libc::pollfd {
                    fd: self.conn.stream().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.wake.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let rc = unsafe { libc::poll(pollfds.as_mut_ptr(), 2, -1) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err.to_string());
            }
            if pollfds[1].revents != 0 {
                let mut buf = [0u8; 64];
                let _ = self.wake.read(&mut buf);
            }
            if pollfds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Ok(());
            }
            if pollfds[0].revents & libc::POLLIN != 0 {
                loop {
                    match self.conn.poll_for_event() {
                        Ok(Some(event)) => self.on_event(event)?,
                        Ok(None) => break,
                        Err(err) => return Err(err.to_string()),
                    }
                }
            }
        }
    }

    fn drain_cmds(&mut self) -> Result<(), String> {
        loop {
            match self.cmds.try_recv() {
                Ok(WmCommand::Shutdown) => return Err("shutdown".into()),
                Ok(cmd) => self.on_cmd(cmd)?,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Err("command channel closed".into());
                }
            }
        }
        Ok(())
    }

    fn on_cmd(&mut self, cmd: WmCommand) -> Result<(), String> {
        match cmd {
            WmCommand::Configure {
                id,
                x,
                y,
                w,
                h,
            } => {
                let aux = ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(w.max(1))
                    .height(h.max(1))
                    .stack_mode(StackMode::ABOVE);
                let _ = self.conn.configure_window(id, &aux);
            }
            WmCommand::Map {
                id,
            } => {
                let _ = self.conn.map_window(id);
                self.set_wm_state(id, 1);
            }
            WmCommand::Unmap {
                id,
            } => {
                let _ = self.conn.unmap_window(id);
                self.set_wm_state(id, 3);
            }
            WmCommand::Focus {
                id,
                take_focus,
            } => {
                let target = id.unwrap_or(self.wm_window);
                let _ = self.conn.set_input_focus(InputFocus::POINTER_ROOT, target, self.stamp());
                if let Some(id) = id {
                    if take_focus {
                        self.take_focus(id);
                    }
                    let _ = self.conn.change_property32(
                        PropMode::REPLACE,
                        self.root,
                        self.atoms.net_active,
                        AtomEnum::WINDOW,
                        &[id],
                    );
                }
            }
            WmCommand::Delete {
                id,
            } => {
                let delete = self.windows.get(&id).is_some_and(|flags| flags.delete);
                if delete {
                    let event = ClientMessageEvent::new(
                        32,
                        id,
                        self.atoms.wm_protocols,
                        [self.atoms.wm_delete, self.stamp(), 0, 0, 0],
                    );
                    let _ = self.conn.send_event(false, id, EventMask::NO_EVENT, event);
                } else {
                    let _ = self.conn.kill_client(id);
                }
            }
            WmCommand::Kill {
                id,
            } => {
                let _ = self.conn.kill_client(id);
            }
            WmCommand::Own {
                primary,
                mimes,
            } => {
                let selection = self.selection_atom(primary);
                if primary {
                    self.mimes_primary = mimes;
                    self.own_primary = true;
                } else {
                    self.mimes_clip = mimes;
                    self.own_clip = true;
                }
                let _ = self.conn.set_selection_owner(self.wm_window, selection, self.stamp());
            }
            WmCommand::Disown {
                primary,
            } => {
                if primary {
                    self.own_primary = false;
                    self.mimes_primary.clear();
                } else {
                    self.own_clip = false;
                    self.mimes_clip.clear();
                }
                let _ =
                    self.conn.set_selection_owner(NONE, self.selection_atom(primary), self.stamp());
            }
            WmCommand::Provide {
                token,
                bytes,
            } => {
                if let Some(req) = self.pending_req.remove(&token) {
                    self.answer_bytes(req, &bytes);
                }
            }
            WmCommand::Transfer {
                primary,
                mime,
                fd,
            } => {
                let selection = self.selection_atom(primary);
                let target = self.atom_for_mime(&mime);
                let file = std::fs::File::from(fd);
                self.convert = Some((
                    self.atoms.gefach_sel,
                    ConvertDest::ToFd {
                        file,
                        buf: Vec::new(),
                        incr: false,
                    },
                ));
                let _ = self.conn.convert_selection(
                    self.wm_window,
                    selection,
                    target,
                    self.atoms.gefach_sel,
                    self.stamp(),
                );
            }
            WmCommand::Shutdown => return Err("shutdown".into()),
        }
        self.conn.flush().map_err(|err| err.to_string())?;
        Ok(())
    }

    fn on_event(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::CreateNotify(ev) => {
                if self.client_window(ev.window) {
                    self.watch(ev.window);
                    let _ = self.host.send(HostEvent::Created {
                        id: ev.window,
                    });
                    self.publish_info(ev.window);
                }
            }
            Event::MapRequest(ev) => {
                if ev.window == self.overlay {
                    let _ = self.conn.unmap_window(ev.window);
                } else if self.client_window(ev.window) {
                    self.note_time(CURRENT_TIME);
                    self.watch(ev.window);
                    self.publish_info(ev.window);
                    let _ = self.host.send(HostEvent::MapAsk {
                        id: ev.window,
                    });
                }
            }
            Event::MapNotify(ev) => {
                if ev.override_redirect && ev.event == self.root && self.client_window(ev.window) {
                    self.watch(ev.window);
                    self.publish_info(ev.window);
                    let _ = self.host.send(HostEvent::MappedOverride {
                        id: ev.window,
                    });
                }
            }
            Event::UnmapNotify(ev) => {
                if ev.event == self.root && self.client_window(ev.window) {
                    let _ = self.host.send(HostEvent::Unmapped {
                        id: ev.window,
                    });
                }
            }
            Event::DestroyNotify(ev) => {
                self.windows.remove(&ev.window);
                if ev.event == self.root && self.client_window(ev.window) {
                    let _ = self.host.send(HostEvent::Destroyed {
                        id: ev.window,
                    });
                }
            }
            Event::ConfigureNotify(ev) => {
                if ev.event == self.root && self.client_window(ev.window) {
                    let _ = self.host.send(HostEvent::Geometry {
                        id: ev.window,
                        x: i32::from(ev.x),
                        y: i32::from(ev.y),
                        w: u32::from(ev.width),
                        h: u32::from(ev.height),
                        override_redirect: ev.override_redirect,
                    });
                }
            }
            Event::ConfigureRequest(ev) => {
                if self.client_window(ev.window) {
                    let mask = u16::from(ev.value_mask);
                    if self.windows.contains_key(&ev.window) {
                        let _ = self.host.send(HostEvent::ClientConfigure {
                            id: ev.window,
                            x: i32::from(ev.x),
                            y: i32::from(ev.y),
                            w: u32::from(ev.width),
                            h: u32::from(ev.height),
                            mask,
                        });
                    } else {
                        let mut aux = ConfigureWindowAux::new();
                        if mask & u16::from(ConfigWindow::X) != 0 {
                            aux = aux.x(i32::from(ev.x));
                        }
                        if mask & u16::from(ConfigWindow::Y) != 0 {
                            aux = aux.y(i32::from(ev.y));
                        }
                        if mask & u16::from(ConfigWindow::WIDTH) != 0 {
                            aux = aux.width(u32::from(ev.width));
                        }
                        if mask & u16::from(ConfigWindow::HEIGHT) != 0 {
                            aux = aux.height(u32::from(ev.height));
                        }
                        let _ = self.conn.configure_window(ev.window, &aux);
                    }
                }
            }
            Event::ClientMessage(ev) => self.on_client_message(ev),
            Event::PropertyNotify(ev) => {
                self.note_time(ev.time);
                if ev.window == self.wm_window && ev.atom == self.atoms.gefach_sel {
                    self.on_sel_property(ev.state);
                } else if self.incr_out.as_ref().is_some_and(|incr| {
                    incr.requestor == ev.window
                        && incr.property == ev.atom
                        && ev.state == Property::DELETE
                }) {
                    self.incr_step();
                } else if ev.state == Property::NEW_VALUE && self.windows.contains_key(&ev.window) {
                    self.publish_info(ev.window);
                }
            }
            Event::SelectionRequest(ev) => {
                self.note_time(ev.time);
                self.on_selection_request(ev);
            }
            Event::SelectionClear(ev) => {
                self.note_time(ev.time);
                if ev.selection == self.atoms.wm_sn {
                    let _ = self.conn.set_selection_owner(
                        self.wm_window,
                        self.atoms.wm_sn,
                        self.stamp(),
                    );
                }
            }
            Event::SelectionNotify(ev) => {
                self.note_time(ev.time);
                if ev.property == self.atoms.gefach_sel {
                    self.finish_convert();
                } else if let Some((
                    _,
                    ConvertDest::ToFd {
                        file,
                        ..
                    },
                )) = self.convert.as_mut()
                {
                    let _ = file;
                    self.fail_convert();
                }
            }
            Event::XfixesSelectionNotify(ev) => {
                self.note_time(ev.timestamp);
                let primary = ev.selection == self.atoms.primary;
                let clipboard = ev.selection == self.atoms.clipboard;
                if clipboard || primary {
                    let ours = ev.owner == self.wm_window;
                    if ours {
                        let _ = self.host.send(HostEvent::Selection {
                            primary,
                            mimes: Vec::new(),
                            owned_by_us: true,
                        });
                    } else if ev.owner == NONE {
                        let _ = self.host.send(HostEvent::Selection {
                            primary,
                            mimes: Vec::new(),
                            owned_by_us: false,
                        });
                    } else {
                        self.convert = Some((
                            self.atoms.gefach_sel,
                            ConvertDest::Targets {
                                primary,
                            },
                        ));
                        let _ = self.conn.convert_selection(
                            self.wm_window,
                            ev.selection,
                            self.atoms.targets,
                            self.atoms.gefach_sel,
                            self.stamp(),
                        );
                    }
                }
            }
            Event::Error(err) => {
                warn!("X11 error opcode {} code {}", err.major_opcode, err.error_code);
            }
            _ => {}
        }
        self.conn.flush().map_err(|err| err.to_string())?;
        Ok(())
    }

    fn on_client_message(&mut self, ev: xproto::ClientMessageEvent) {
        if !self.client_window(ev.window) {
            return;
        }
        let data = ev.data.as_data32();
        if ev.type_ == self.atoms.wl_surface_serial {
            let serial = (u64::from(data[1]) << 32) | u64::from(data[0]);
            if serial != 0 {
                let _ = self.host.send(HostEvent::Serial {
                    id: ev.window,
                    serial,
                });
            }
        } else if ev.type_ == self.atoms.wl_surface_id && data[0] != 0 {
            let _ = self.host.send(HostEvent::LegacySurface {
                id: ev.window,
                surface_id: data[0],
            });
        } else if ev.type_ == self.atoms.net_active {
            let _ = self.host.send(HostEvent::Activate {
                id: ev.window,
                source: data[0],
            });
        }
    }

    fn watch(&mut self, window: Window) {
        if window == self.wm_window || window == self.root {
            return;
        }
        self.windows.entry(window).or_insert(WinFlags {
            delete: false,
            take_focus: false,
        });
        let _ = self.conn.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().event_mask(
                EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY | EventMask::FOCUS_CHANGE,
            ),
        );
    }

    fn publish_info(&mut self, window: Window) {
        if window == self.wm_window || window == self.root {
            return;
        }
        let Ok(cookie) = self.conn.get_geometry(window) else {
            return;
        };
        let Ok(geom) = cookie.reply() else {
            return;
        };
        let override_redirect = self
            .conn
            .get_window_attributes(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|attrs| attrs.override_redirect);
        let title = self
            .prop_string(window, self.atoms.net_wm_name)
            .or_else(|| self.prop_string(window, self.atoms.wm_name))
            .unwrap_or_default();
        let (instance, class) = self.wm_class(window);
        let transient = self.prop_u32(window, self.atoms.wm_transient).next();
        let types = self.atom_names(window, self.atoms.net_wm_window_type);
        let states = self.atom_names(window, self.atoms.net_wm_state);
        let protocols = self.prop_u32s(window, self.atoms.wm_protocols);
        let delete = protocols.contains(&self.atoms.wm_delete);
        let take_focus = protocols.contains(&self.atoms.wm_take_focus);
        if let Some(flags) = self.windows.get_mut(&window) {
            flags.delete = delete;
            flags.take_focus = take_focus;
        }
        let _ = self.host.send(HostEvent::Info {
            id: window,
            info: WindowInfo {
                title,
                class,
                instance,
                transient,
                override_redirect,
                x: i32::from(geom.x),
                y: i32::from(geom.y),
                w: u32::from(geom.width),
                h: u32::from(geom.height),
                types,
                states,
                delete,
                take_focus,
            },
        });
    }

    fn prop_reply(&mut self, window: Window, property: Atom) -> Option<GetPropertyReply> {
        self.conn.get_property(false, window, property, NONE, 0, 256 * 1024).ok()?.reply().ok()
    }

    fn prop_string(&mut self, window: Window, property: Atom) -> Option<String> {
        let reply = self.prop_reply(window, property)?;
        if reply.format != 8 || reply.value.is_empty() {
            return None;
        }
        let end = reply.value.iter().position(|b| *b == 0).unwrap_or(reply.value.len());
        Some(String::from_utf8_lossy(&reply.value[..end]).into_owned())
    }

    fn prop_u32(&mut self, window: Window, property: Atom) -> impl Iterator<Item = u32> {
        self.prop_u32s(window, property).into_iter()
    }

    fn prop_u32s(&mut self, window: Window, property: Atom) -> Vec<u32> {
        self.prop_reply(window, property)
            .and_then(|reply| reply.value32().map(|iter| iter.collect()))
            .unwrap_or_default()
    }

    fn atom_names(&mut self, window: Window, property: Atom) -> Vec<String> {
        self.prop_u32s(window, property).into_iter().map(|atom| self.atom_name(atom)).collect()
    }

    fn atom_name(&mut self, atom: Atom) -> String {
        if let Some(name) = self.names.get(&atom) {
            return name.clone();
        }
        let name = self
            .conn
            .get_atom_name(atom)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| String::from_utf8_lossy(&reply.name).into_owned())
            .unwrap_or_default();
        self.names.insert(atom, name.clone());
        name
    }

    fn wm_class(&mut self, window: Window) -> (String, String) {
        let Some(reply) = self.prop_reply(window, self.atoms.wm_class) else {
            return (String::new(), String::new());
        };
        let mut parts = reply.value.split(|b| *b == 0).filter(|p| !p.is_empty());
        let instance =
            parts.next().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
        let class =
            parts.next().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
        (instance, class)
    }

    fn set_wm_state(&mut self, window: Window, state: u32) {
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms.wm_state,
            self.atoms.wm_state,
            &[state, NONE],
        );
    }

    fn take_focus(&mut self, window: Window) {
        let event = ClientMessageEvent::new(
            32,
            window,
            self.atoms.wm_protocols,
            [self.atoms.wm_take_focus, self.stamp(), 0, 0, 0],
        );
        let _ = self.conn.send_event(false, window, EventMask::NO_EVENT, event);
    }

    fn stamp(&self) -> u32 {
        if self.time == 0 {
            CURRENT_TIME
        } else {
            self.time
        }
    }

    fn note_time(&mut self, time: u32) {
        if time != 0 && time != CURRENT_TIME {
            self.time = time;
        }
    }

    fn selection_atom(&self, primary: bool) -> Atom {
        if primary {
            self.atoms.primary
        } else {
            self.atoms.clipboard
        }
    }

    fn owns(&self, selection: Atom) -> bool {
        if selection == self.atoms.primary {
            self.own_primary
        } else if selection == self.atoms.clipboard {
            self.own_clip
        } else {
            false
        }
    }

    fn mimes_of(&self, selection: Atom) -> &[String] {
        if selection == self.atoms.primary {
            &self.mimes_primary
        } else {
            &self.mimes_clip
        }
    }

    fn on_selection_request(&mut self, ev: xproto::SelectionRequestEvent) {
        let property = if ev.property == NONE {
            ev.target
        } else {
            ev.property
        };
        if !self.owns(ev.selection) {
            self.selection_notify(&ev, NONE);
            return;
        }
        if ev.target == self.atoms.targets {
            let mut atoms = vec![self.atoms.targets];
            let mimes = self.mimes_of(ev.selection).to_vec();
            let mut extra = Vec::new();
            for mime in &mimes {
                extra.push(self.atom_for_mime(mime));
            }
            if mimes.iter().any(|mime| is_text(mime)) {
                extra.extend([
                    self.atoms.utf8,
                    self.atoms.text,
                    self.atoms.string,
                    self.atoms.plain,
                    self.atoms.plain_utf8,
                ]);
            }
            atoms.extend(extra);
            atoms.sort_unstable();
            atoms.dedup();
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                ev.requestor,
                property,
                AtomEnum::ATOM,
                &atoms,
            );
            self.selection_notify(&ev, property);
            return;
        }
        let mime = self.mime_for_target(ev.target);
        let offered = self.mimes_of(ev.selection);
        let ok =
            mime.as_ref().is_some_and(|mime| offered.iter().any(|have| mime_matches(have, mime)));
        if !ok {
            self.selection_notify(&ev, NONE);
            return;
        }
        let token = self.token;
        self.token = self.token.wrapping_add(1);
        self.pending_req.insert(
            token,
            PendingReq {
                requestor: ev.requestor,
                selection: ev.selection,
                target: ev.target,
                property,
                time: ev.time,
            },
        );
        let _ = self.host.send(HostEvent::Need {
            token,
            primary: ev.selection == self.atoms.primary,
            mime: mime.unwrap_or_else(|| "text/plain;charset=utf-8".into()),
        });
    }

    fn answer_bytes(&mut self, req: PendingReq, bytes: &[u8]) {
        if bytes.len() > CHUNK {
            let _ = self.conn.change_window_attributes(
                req.requestor,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            );
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                req.property,
                self.atoms.incr,
                &[bytes.len() as u32],
            );
            self.incr_out = Some(IncrOut {
                requestor: req.requestor,
                property: req.property,
                bytes: bytes.to_vec(),
                pos: 0,
            });
            self.notify(req.time, req.requestor, req.selection, req.target, req.property);
            return;
        }
        let type_ = if req.target == self.atoms.utf8
            || req.target == self.atoms.text
            || req.target == self.atoms.string
        {
            req.target
        } else {
            req.target
        };
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            req.requestor,
            req.property,
            type_,
            bytes,
        );
        self.notify(req.time, req.requestor, req.selection, req.target, req.property);
    }

    fn incr_step(&mut self) {
        let Some(incr) = self.incr_out.as_mut() else {
            return;
        };
        if incr.pos >= incr.bytes.len() {
            let requestor = incr.requestor;
            let property = incr.property;
            self.incr_out = None;
            let _ = self.conn.change_property8(
                PropMode::REPLACE,
                requestor,
                property,
                AtomEnum::STRING,
                &[],
            );
            return;
        }
        let end = (incr.pos + CHUNK).min(incr.bytes.len());
        let chunk = incr.bytes[incr.pos..end].to_vec();
        incr.pos = end;
        let requestor = incr.requestor;
        let property = incr.property;
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            requestor,
            property,
            AtomEnum::STRING,
            &chunk,
        );
    }

    fn finish_convert(&mut self) {
        let Some(reply) = self.prop_reply(self.wm_window, self.atoms.gefach_sel) else {
            self.fail_convert();
            return;
        };
        let incr = reply.type_ == self.atoms.incr;
        match self.convert.as_mut() {
            Some((
                _,
                ConvertDest::Targets {
                    primary,
                },
            )) => {
                let primary = *primary;
                let mimes = if reply.format == 32 {
                    reply
                        .value32()
                        .map(|iter| {
                            iter.map(|atom| {
                                self.mime_for_target(atom).unwrap_or_else(|| self.atom_name(atom))
                            })
                            .collect()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                self.convert = None;
                let _ = self.conn.delete_property(self.wm_window, self.atoms.gefach_sel);
                let _ = self.host.send(HostEvent::Selection {
                    primary,
                    mimes,
                    owned_by_us: false,
                });
            }
            Some((
                _,
                ConvertDest::ToFd {
                    incr: flag,
                    buf,
                    ..
                },
            )) if incr => {
                *flag = true;
                buf.clear();
                let _ = self.conn.delete_property(self.wm_window, self.atoms.gefach_sel);
            }
            Some((
                _,
                ConvertDest::ToFd {
                    file,
                    ..
                },
            )) => {
                let _ = file.write_all(&reply.value);
                self.convert = None;
                let _ = self.conn.delete_property(self.wm_window, self.atoms.gefach_sel);
            }
            None => {}
        }
    }

    fn on_sel_property(&mut self, state: Property) {
        if state != Property::NEW_VALUE {
            return;
        }
        let Some(reply) = self.prop_reply(self.wm_window, self.atoms.gefach_sel) else {
            return;
        };
        let empty = reply.value.is_empty();
        if let Some((
            _,
            ConvertDest::ToFd {
                file,
                buf,
                incr,
            },
        )) = self.convert.as_mut()
        {
            if *incr {
                if empty {
                    let _ = file.write_all(buf);
                    self.convert = None;
                } else {
                    buf.extend_from_slice(&reply.value);
                    let _ = self.conn.delete_property(self.wm_window, self.atoms.gefach_sel);
                }
            }
        }
    }

    fn fail_convert(&mut self) {
        self.convert = None;
    }

    fn selection_notify(&mut self, ev: &xproto::SelectionRequestEvent, property: Atom) {
        self.notify(ev.time, ev.requestor, ev.selection, ev.target, property);
    }

    fn notify(
        &mut self,
        time: u32,
        requestor: Window,
        selection: Atom,
        target: Atom,
        property: Atom,
    ) {
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time,
            requestor,
            selection,
            target,
            property,
        };
        let _ = self.conn.send_event(false, requestor, EventMask::NO_EVENT, event);
    }

    fn atom_for_mime(&mut self, mime: &str) -> Atom {
        let name: &[u8] = match mime {
            "text/plain" => b"text/plain",
            "text/plain;charset=utf-8" | "UTF8_STRING" => b"UTF8_STRING",
            "TEXT" => b"TEXT",
            "STRING" => b"STRING",
            other => return self.intern(other.as_bytes()),
        };
        self.intern(name)
    }

    fn mime_for_target(&mut self, target: Atom) -> Option<String> {
        if target == self.atoms.utf8 || target == self.atoms.plain_utf8 {
            return Some("text/plain;charset=utf-8".into());
        }
        if target == self.atoms.text || target == self.atoms.string || target == self.atoms.plain {
            return Some("text/plain".into());
        }
        if target == self.atoms.targets || target == self.atoms.incr {
            return None;
        }
        let name = self.atom_name(target);
        if name.contains('/') {
            Some(name)
        } else {
            None
        }
    }

    fn intern(&mut self, name: &[u8]) -> Atom {
        if let Some(atom) = self.interned.get(name) {
            return *atom;
        }
        let atom = self
            .conn
            .intern_atom(false, name)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.atom)
            .unwrap_or(NONE);
        self.interned.insert(name.to_vec(), atom);
        atom
    }
}

/// Manual composite redirect is what makes rootless Xwayland allocate a `wl_surface`.
fn redirect_manual(conn: &RustConnection<DefaultStream>, root: Window) -> Result<Window, String> {
    if conn
        .extension_information(composite::X11_EXTENSION_NAME)
        .map_err(|err| err.to_string())?
        .is_none()
    {
        return Err(
            "Xwayland has no Composite extension, so X11 windows get no Wayland surface".into()
        );
    }
    composite::query_version(conn, 0, 4)
        .map_err(|err| err.to_string())?
        .reply()
        .map_err(|err| format!("CompositeQueryVersion: {err}"))?;
    composite::redirect_subwindows(conn, root, Redirect::MANUAL)
        .map_err(|err| err.to_string())?
        .check()
        .map_err(|err| format!("CompositeRedirectSubwindows: {err}"))?;
    let overlay = composite::get_overlay_window(conn, root)
        .map_err(|err| err.to_string())?
        .reply()
        .map_err(|err| format!("CompositeGetOverlayWindow: {err}"))?
        .overlay_win;
    let _ = conn.unmap_window(overlay);
    Ok(overlay)
}

fn intern_all(
    conn: &RustConnection<DefaultStream>,
    cache: &mut HashMap<Vec<u8>, Atom>,
) -> Result<Atoms, String> {
    let mut one = |name: &[u8]| -> Result<Atom, String> {
        let atom = conn
            .intern_atom(false, name)
            .map_err(|err| err.to_string())?
            .reply()
            .map_err(|err| err.to_string())?
            .atom;
        cache.insert(name.to_vec(), atom);
        Ok(atom)
    };
    Ok(Atoms {
        wm_protocols: one(b"WM_PROTOCOLS")?,
        wm_delete: one(b"WM_DELETE_WINDOW")?,
        wm_take_focus: one(b"WM_TAKE_FOCUS")?,
        wm_name: one(b"WM_NAME")?,
        wm_class: one(b"WM_CLASS")?,
        wm_state: one(b"WM_STATE")?,
        net_wm_name: one(b"_NET_WM_NAME")?,
        net_wm_state: one(b"_NET_WM_STATE")?,
        net_wm_window_type: one(b"_NET_WM_WINDOW_TYPE")?,
        net_supporting: one(b"_NET_SUPPORTING_WM_CHECK")?,
        net_supported: one(b"_NET_SUPPORTED")?,
        net_active: one(b"_NET_ACTIVE_WINDOW")?,
        wm_transient: one(b"WM_TRANSIENT_FOR")?,
        clipboard: one(b"CLIPBOARD")?,
        primary: one(b"PRIMARY")?,
        targets: one(b"TARGETS")?,
        utf8: one(b"UTF8_STRING")?,
        text: one(b"TEXT")?,
        string: one(b"STRING")?,
        incr: one(b"INCR")?,
        wl_surface_id: one(b"WL_SURFACE_ID")?,
        wl_surface_serial: one(b"WL_SURFACE_SERIAL")?,
        gefach_sel: one(b"_GEFACH_SELECTION")?,
        plain: one(b"text/plain")?,
        plain_utf8: one(b"text/plain;charset=utf-8")?,
        wm_sn: one(b"WM_S0")?,
    })
}

fn is_text(mime: &str) -> bool {
    mime.starts_with("text/plain") || mime == "UTF8_STRING" || mime == "TEXT" || mime == "STRING"
}

fn mime_matches(offered: &str, want: &str) -> bool {
    if offered == want {
        return true;
    }
    is_text(offered) && is_text(want)
}
