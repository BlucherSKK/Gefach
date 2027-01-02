// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Xwayland: a supervised `Xwayland` process plus an X window manager.
//!
//! The X server is not an in-process task. `Xwayland` is a separate executable and has to own
//! the X11 listen sockets. The window manager speaks X11 on the `-wm` socket from a worker
//! thread and delivers events to the calloop thread through a channel. A tokio pool is not
//! used: the compositor already runs on calloop, and a second runtime would only move the same
//! socket.

mod msg;
mod server;
mod shell;
mod wm;

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use calloop::channel::{Channel, Sender as HostSender};
use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode as PollMode, PostAction, RegistrationToken};
use tracing::{info, warn};
use wayland_protocols::xwayland::shell::v1::server::xwayland_surface_v1::XwaylandSurfaceV1;
use wayland_server::backend::{GlobalId, ObjectId};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{DisplayHandle, Resource};

use crate::state::GefachState;
use crate::types::{Logical, Point, Rectangle, Size, next_serial};
use crate::view::{MaximizeState, StackingLayer};
use crate::wayland::compositor::SurfaceData;
use crate::wayland::xdg_shell::{
    ToplevelHandle, ToplevelInner, close_foreign_toplevel, sync_foreign_toplevel,
};

use crate::config::rcxml::XwaylandMode;

pub use msg::{HostEvent, WmCommand, X11Bridge};

use msg::WindowInfo;
use server::HeldDisplay;

/// How an X window should appear once its `wl_surface` is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    Unknown,
    Managed,
    Unmanaged,
    Skip,
}

pub struct XWin {
    info: WindowInfo,
    presence: Presence,
    surface: Option<WlSurface>,
    shown: bool,
    last_sent: Option<(i32, i32, u32, u32)>,
    unmapped: bool,
}

struct PendingX11 {
    window: u32,
    modal: bool,
    skip_taskbar: bool,
    fullscreen: bool,
    maximized: MaximizeState,
    stacking: StackingLayer,
    positioned: bool,
    location: Point<i32, Logical>,
}

pub struct Unmanaged {
    pub window: u32,
    pub surface: WlSurface,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct XwaylandState {
    mode: XwaylandMode,
    shell_global: Option<GlobalId>,
    grab_global: Option<GlobalId>,
    roles: HashMap<ObjectId, XwaylandSurfaceV1>,
    surface_ids: HashMap<u32, WlSurface>,
    pub serial_surfaces: HashMap<u64, WlSurface>,
    pub serial_windows: HashMap<u64, u32>,
    pub windows: HashMap<u32, XWin>,
    pub unmanaged: Vec<Unmanaged>,
    grab: Option<WlSurface>,
    grabs: Vec<wayland_protocols::xwayland::keyboard_grab::zv1::server::zwp_xwayland_keyboard_grab_v1::ZwpXwaylandKeyboardGrabV1>,
    pending_view: Option<PendingX11>,
    host_tx: Option<HostSender<HostEvent>>,
    host_rx: Option<Channel<HostEvent>>,
    bridge: Option<X11Bridge>,
    child: Option<Child>,
    sockets: Option<HeldDisplay>,
    xwm: Option<JoinHandle<()>>,
    watch_listen_cb: Option<Box<dyn FnMut(OwnedFd) -> anyhow::Result<RegistrationToken>>>,
    watch_display_cb: Option<Box<dyn FnMut(UnixStream, String) -> anyhow::Result<RegistrationToken>>>,
    remove_source_cb: Option<Box<dyn FnMut(RegistrationToken)>>,
    listen_tokens: Vec<RegistrationToken>,
    display_token: Option<RegistrationToken>,
    pending_wm: Option<UnixStream>,
    last_spawn_at: Option<Instant>,
    ready_seen: bool,
    consecutive_failures: u32,
    armed: bool,
    focused_x: Option<u32>,
    display_exported: bool,
}

impl Default for XwaylandState {
    fn default() -> Self {
        Self::inactive(XwaylandMode::Off)
    }
}

impl XwaylandState {
    fn inactive(mode: XwaylandMode) -> Self {
        Self {
            mode,
            shell_global: None,
            grab_global: None,
            roles: HashMap::new(),
            surface_ids: HashMap::new(),
            serial_surfaces: HashMap::new(),
            serial_windows: HashMap::new(),
            windows: HashMap::new(),
            unmanaged: Vec::new(),
            grab: None,
            grabs: Vec::new(),
            pending_view: None,
            host_tx: None,
            host_rx: None,
            bridge: None,
            child: None,
            sockets: None,
            xwm: None,
            watch_listen_cb: None,
            watch_display_cb: None,
            remove_source_cb: None,
            listen_tokens: Vec::new(),
            display_token: None,
            pending_wm: None,
            last_spawn_at: None,
            ready_seen: false,
            consecutive_failures: 0,
            armed: false,
            focused_x: None,
            display_exported: false,
        }
    }

    pub fn new(display: &DisplayHandle, mode: XwaylandMode) -> Self {
        if mode == XwaylandMode::Off {
            return Self::inactive(mode);
        }
        let (host_tx, host_rx) = calloop::channel::channel();
        let mut state = Self::inactive(mode);
        state.host_tx = Some(host_tx);
        state.host_rx = Some(host_rx);
        state.advertise_shell(display);
        state
    }

    pub fn bridge(&self) -> Option<X11Bridge> {
        self.bridge.clone()
    }
}

impl Drop for XwaylandState {
    fn drop(&mut self) {
        if let Some(ref mut remove_cb) = self.remove_source_cb {
            for token in self.listen_tokens.drain(..) {
                remove_cb(token);
            }
            if let Some(token) = self.display_token.take() {
                remove_cb(token);
            }
        }
        self.pending_wm = None;
        if let Some(bridge) = &self.bridge {
            bridge.send(WmCommand::Shutdown);
        }
        self.watch_listen_cb = None;
        self.watch_display_cb = None;
        self.remove_source_cb = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.xwm.take() {
            let _ = handle.join();
        }
        if let Some(sockets) = self.sockets.take() {
            if let Some(path) = &sockets.socket_path {
                let _ = std::fs::remove_file(path);
            }
            let _ = std::fs::remove_file(&sockets.auth_path);
        }
    }
}

/// Insert the XWM channel and reserve the X11 display sockets before autostart.
pub fn register<T: 'static>(
    handle: &LoopHandle<'static, T>,
    state: &mut GefachState,
    state_of: fn(&mut T) -> &mut GefachState,
) -> anyhow::Result<()> {
    let Some(rx) = state.xwayland.host_rx.take() else {
        return Ok(());
    };
    handle
        .insert_source(rx, move |event, _, data| {
            if let calloop::channel::Event::Msg(ev) = event {
                dispatch(state_of(data), ev);
            }
        })
        .map_err(|err| anyhow::anyhow!("xwayland channel: {err}"))?;
    let Some(tx) = state.xwayland.host_tx.clone() else {
        return Ok(());
    };
    let listen_loop = handle.clone();
    let listen_tx = tx.clone();
    state.xwayland.watch_listen_cb = Some(Box::new(move |fd: OwnedFd| {
        let tx = listen_tx.clone();
        listen_loop
            .insert_source(Generic::new(fd, Interest::READ, PollMode::Level), move |_, _, _| {
                let _ = tx.send(HostEvent::ListenerReady);
                Ok(PostAction::Remove)
            })
            .map_err(|err| anyhow::anyhow!("xwayland listen source: {err}"))
    }));
    let display_loop = handle.clone();
    state.xwayland.watch_display_cb =
        Some(Box::new(move |stream: UnixStream, display_name: String| {
            let tx = tx.clone();
            let mut acc = Vec::new();
            let mut finished = false;
            display_loop
                .insert_source(
                    Generic::new(stream, Interest::READ, PollMode::Level),
                    move |_, stream, _| {
                        if finished {
                            return Ok(PostAction::Remove);
                        }
                        let mut buf = [0u8; 32];
                        let mut reader = &**stream;
                        loop {
                            match reader.read(&mut buf) {
                                Ok(0) => {
                                    finished = true;
                                    if acc.contains(&b'\n') {
                                        let _ = tx.send(HostEvent::Ready {
                                            display: display_name.clone(),
                                        });
                                    } else {
                                        let _ = tx.send(HostEvent::Failed(
                                            "Xwayland closed displayfd before reporting ready"
                                                .to_string(),
                                        ));
                                    }
                                    return Ok(PostAction::Remove);
                                }
                                Ok(n) => {
                                    acc.extend_from_slice(&buf[..n]);
                                    if acc.contains(&b'\n') {
                                        finished = true;
                                        let _ = tx.send(HostEvent::Ready {
                                            display: display_name.clone(),
                                        });
                                        return Ok(PostAction::Remove);
                                    }
                                }
                                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                                    return Ok(PostAction::Continue);
                                }
                                Err(err) => {
                                    finished = true;
                                    let _ = tx.send(HostEvent::Failed(format!(
                                        "Xwayland displayfd: {err}"
                                    )));
                                    return Ok(PostAction::Remove);
                                }
                            }
                        }
                    },
                )
                .map_err(|err| anyhow::anyhow!("xwayland displayfd source: {err}"))
        }));
    let remove_loop = handle.clone();
    state.xwayland.remove_source_cb = Some(Box::new(move |token: RegistrationToken| {
        remove_loop.remove(token);
    }));
    prepare(state);
    Ok(())
}

fn prepare(state: &mut GefachState) {
    if state.xwayland.mode == XwaylandMode::Off {
        return;
    }
    if server::find_xwayland().is_none() {
        warn!("Xwayland was not found on PATH; X11 clients will not run");
        return;
    }
    if state.xwayland.sockets.is_none() {
        match server::hold_display() {
            Ok(held) => state.xwayland.sockets = Some(held),
            Err(err) => {
                warn!("Xwayland display setup failed: {err}");
                return;
            }
        }
    }
    export_display_env(state);
}

/// Start `Xwayland` (always mode) or watch its listen sockets (lazy mode) once the compositor
/// outputs and main loop are ready.
pub fn start(state: &mut GefachState) {
    if state.xwayland.armed || state.xwayland.mode == XwaylandMode::Off {
        return;
    }
    if state.xwayland.sockets.is_none() {
        prepare(state);
    }
    if state.xwayland.sockets.is_none() {
        return;
    }
    state.xwayland.armed = true;
    match state.xwayland.mode {
        XwaylandMode::Always => spawn_now(state),
        XwaylandMode::Lazy => arm_lazy(state),
        XwaylandMode::Off => {}
    }
}

/// Clear the tracked `Xwayland` child handle after `waitpid` already reaped it.
pub fn note_child_reaped(state: &mut GefachState, pid: u32) {
    if state.xwayland.child.as_ref().is_some_and(|c| c.id() == pid) {
        state.xwayland.child = None;
    }
}

fn arm_lazy(state: &mut GefachState) {
    if state.xwayland.child.is_some() {
        return;
    }
    stop_watcher(state);
    if state.xwayland.sockets.is_none() {
        match server::hold_display() {
            Ok(held) => state.xwayland.sockets = Some(held),
            Err(err) => {
                warn!("Xwayland lazy mode: {err}");
                return;
            }
        }
        export_display_env(state);
    }
    let dups: Vec<OwnedFd> = state
        .xwayland
        .sockets
        .as_ref()
        .map(|held| held.listen.iter().filter_map(server::dup_raw).collect())
        .unwrap_or_default();
    if dups.is_empty() {
        warn!("Xwayland lazy mode has no listen socket");
        return;
    }
    let Some(watch_cb) = state.xwayland.watch_listen_cb.as_mut() else {
        return;
    };
    let mut tokens = Vec::with_capacity(dups.len());
    for dup in dups {
        match watch_cb(dup) {
            Ok(token) => tokens.push(token),
            Err(err) => warn!("{err}"),
        }
    }
    state.xwayland.listen_tokens = tokens;
    state.xwayland.armed = !state.xwayland.listen_tokens.is_empty();
}

fn stop_watcher(state: &mut GefachState) {
    if let Some(ref mut remove_cb) = state.xwayland.remove_source_cb {
        for token in state.xwayland.listen_tokens.drain(..) {
            remove_cb(token);
        }
    } else {
        state.xwayland.listen_tokens.clear();
    }
}

fn release_sockets(state: &mut GefachState) {
    stop_watcher(state);
    if let Some(sockets) = state.xwayland.sockets.take() {
        if let Some(path) = &sockets.socket_path {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(&sockets.auth_path);
    }
    if state.xwayland.display_exported {
        state.xwayland.display_exported = false;
        unsafe {
            std::env::remove_var("DISPLAY");
            std::env::remove_var("XAUTHORITY");
        }
    }
}

fn recover_after_exit(state: &mut GefachState, failed: bool) {
    let healthy = !failed
        && state.xwayland.ready_seen
        && (state.xwayland.mode == XwaylandMode::Lazy
            || state
                .xwayland
                .last_spawn_at
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(5)));
    if healthy {
        state.xwayland.consecutive_failures = 0;
    } else {
        state.xwayland.consecutive_failures = state.xwayland.consecutive_failures.saturating_add(1);
    }
    state.xwayland.ready_seen = false;
    state.xwayland.armed = false;
    if state.xwayland.consecutive_failures >= 5 {
        warn!(
            "Xwayland failed {} times in a row; releasing X11 sockets so clients do not hang",
            state.xwayland.consecutive_failures
        );
        release_sockets(state);
        return;
    }
    match state.xwayland.mode {
        XwaylandMode::Lazy => arm_lazy(state),
        XwaylandMode::Always => {
            state.xwayland.armed = true;
            spawn_now(state);
        }
        XwaylandMode::Off => {}
    }
}

pub fn dispatch(state: &mut GefachState, event: HostEvent) {
    match event {
        HostEvent::Ready {
            display: display_name,
        } => {
            state.xwayland.display_token = None;
            state.xwayland.ready_seen = true;
            export_display_env(state);
            if let Some(wm) = state.xwayland.pending_wm.take() {
                start_xwm_thread(state, wm);
            }
            info!("Xwayland ready on {display_name}");
        }
        HostEvent::Failed(err) => {
            warn!("Xwayland failed: {err}");
            drop_all_windows(state);
            reap(state);
            recover_after_exit(state, true);
        }
        HostEvent::Died => {
            info!("Xwayland exited");
            drop_all_windows(state);
            reap(state);
            recover_after_exit(state, false);
        }
        HostEvent::ListenerReady => {
            if state.xwayland.child.is_none() {
                spawn_now(state);
            }
        }
        HostEvent::Created {
            id,
        } => {
            state.xwayland.windows.entry(id).or_insert_with(|| XWin {
                info: empty_info(),
                presence: Presence::Unknown,
                surface: None,
                shown: false,
                last_sent: None,
                unmapped: false,
            });
        }
        HostEvent::Info {
            id,
            info,
        } => apply_info(state, id, info),
        HostEvent::MapAsk {
            id,
        } => {
            ensure_window(state, id);
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                if win.presence == Presence::Unknown {
                    win.presence = classify(&win.info);
                }
                win.unmapped = false;
            }
            let presence = state.xwayland.windows.get(&id).map(|win| win.presence);
            if presence != Some(Presence::Skip) {
                command(
                    state,
                    WmCommand::Map {
                        id,
                    },
                );
            }
            try_show(state, id);
        }
        HostEvent::MappedOverride {
            id,
        } => {
            ensure_window(state, id);
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                win.presence = Presence::Unmanaged;
                win.unmapped = false;
            }
            try_show(state, id);
        }
        HostEvent::Unmapped {
            id,
        } => hide_window(state, id),
        HostEvent::Destroyed {
            id,
        } => {
            hide_window(state, id);
            let serials: Vec<u64> = state
                .xwayland
                .serial_windows
                .iter()
                .filter(|(_, window)| **window == id)
                .map(|(serial, _)| *serial)
                .collect();
            for serial in serials {
                state.xwayland.serial_surfaces.remove(&serial);
            }
            state.xwayland.windows.remove(&id);
            state.xwayland.serial_windows.retain(|_, window| *window != id);
        }
        HostEvent::Geometry {
            id,
            x,
            y,
            w,
            h,
            override_redirect,
        } => {
            ensure_window(state, id);
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                win.info.x = x;
                win.info.y = y;
                win.info.w = w;
                win.info.h = h;
                if override_redirect {
                    win.presence = Presence::Unmanaged;
                }
            }
            if let Some(un) = state.xwayland.unmanaged.iter_mut().find(|un| un.window == id) {
                un.x = x;
                un.y = y;
                un.w = w.max(1) as i32;
                un.h = h.max(1) as i32;
            }
            let last = state.xwayland.windows.get(&id).and_then(|win| win.last_sent);
            if last.is_none() {
                let moving_id = state.interactive_move.as_ref().map(|mv| mv.view_id);
                let resizing_id = state.interactive_resize.as_ref().map(|rz| rz.view_id);
                if let Some(view) = state.views.iter_mut().find(|view| view.x11_window == Some(id))
                {
                    if !view.fullscreen
                        && !view.maximized.is_any()
                        && view.tiled.is_none()
                        && view.constrained_outer.is_none()
                        && !view.hold_client_position
                        && moving_id != Some(view.id)
                        && resizing_id != Some(view.id)
                    {
                        view.location = Point::new(x, y);
                    } else if view.hold_client_position && view.location == Point::new(x, y) {
                        view.hold_client_position = false;
                    }
                }
            }
        }
        HostEvent::ClientConfigure {
            id,
            x,
            y,
            w,
            h,
            mask,
        } => {
            ensure_window(state, id);
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                if mask & 1 != 0 {
                    win.info.x = x;
                }
                if mask & 2 != 0 {
                    win.info.y = y;
                }
                if mask & 4 != 0 {
                    win.info.w = w;
                }
                if mask & 8 != 0 {
                    win.info.h = h;
                }
            }
            apply_client_size(state, id, mask);
            sync_views(state);
        }
        HostEvent::Activate {
            id,
            source,
        } => {
            if source == 2 || state.has_fresh_user_serial() {
                if let Some(vid) =
                    state.views.iter().find(|v| v.x11_window == Some(id)).map(|v| v.id)
                {
                    state.dismiss_grabbed_popups();
                    state.activate_view(vid);
                }
            }
        }
        HostEvent::Serial {
            id,
            serial,
        } => note_x_serial(state, id, serial),
        HostEvent::LegacySurface {
            id,
            surface_id,
        } => {
            if let Some(surface) = state.xwayland.surface_ids.get(&surface_id).cloned() {
                attach_surface(state, id, surface);
            }
        }
        HostEvent::Selection {
            primary,
            mimes,
            owned_by_us,
        } => {
            if !owned_by_us {
                install_x_selection(state, primary, mimes);
            }
        }
        HostEvent::Need {
            token,
            primary,
            mime,
        } => satisfy_wayland_selection(state, token, primary, mime),
    }
}

fn empty_info() -> WindowInfo {
    WindowInfo {
        title: String::new(),
        class: String::new(),
        instance: String::new(),
        transient: None,
        override_redirect: false,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
        types: Vec::new(),
        states: Vec::new(),
        delete: true,
        take_focus: false,
    }
}

fn ensure_window(state: &mut GefachState, id: u32) {
    state.xwayland.windows.entry(id).or_insert_with(|| XWin {
        info: empty_info(),
        presence: Presence::Unknown,
        surface: None,
        shown: false,
        last_sent: None,
        unmapped: false,
    });
}

fn classify(info: &WindowInfo) -> Presence {
    if info.override_redirect {
        return Presence::Unmanaged;
    }
    for kind in &info.types {
        match kind.as_str() {
            "_NET_WM_WINDOW_TYPE_DESKTOP" => return Presence::Skip,
            "_NET_WM_WINDOW_TYPE_DOCK"
            | "_NET_WM_WINDOW_TYPE_TOOLBAR"
            | "_NET_WM_WINDOW_TYPE_MENU"
            | "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU"
            | "_NET_WM_WINDOW_TYPE_POPUP_MENU"
            | "_NET_WM_WINDOW_TYPE_TOOLTIP"
            | "_NET_WM_WINDOW_TYPE_NOTIFICATION"
            | "_NET_WM_WINDOW_TYPE_COMBO"
            | "_NET_WM_WINDOW_TYPE_DND" => return Presence::Unmanaged,
            _ => {}
        }
    }
    Presence::Managed
}

fn apply_info(state: &mut GefachState, id: u32, info: WindowInfo) {
    ensure_window(state, id);
    let shown = state.xwayland.windows.get(&id).is_some_and(|win| win.shown);
    if let Some(win) = state.xwayland.windows.get_mut(&id) {
        let presence = if shown {
            win.presence
        } else {
            classify(&info)
        };
        win.presence = presence;
        win.info = info.clone();
    }
    let view_id = state.views.iter().find(|view| view.x11_window == Some(id)).map(|view| view.id);
    if let Some(vid) = view_id {
        if let Some(view) = state.views.iter_mut().find(|view| view.id == vid) {
            {
                let mut inner = view.toplevel.inner.lock().unwrap();
                if inner.title != info.title {
                    inner.title = info.title.clone();
                    inner.title_serial = inner.title_serial.wrapping_add(1);
                }
                if !info.class.is_empty() {
                    inner.app_id = info.class.clone();
                }
            }
            if info.states.iter().any(|s| s == "_NET_WM_STATE_MODAL") {
                view.modal = true;
            }
            view.skip_taskbar = info.states.iter().any(|s| s == "_NET_WM_STATE_SKIP_TASKBAR");
            view.mark_ssd_dirty();
        }
        sync_foreign_toplevel(state, vid);
        state.mark_desktop_dirty();
    }
    try_show(state, id);
}

fn apply_client_size(state: &mut GefachState, id: u32, mask: u16) {
    let Some(info) =
        state.xwayland.windows.get(&id).map(|win| (win.info.x, win.info.y, win.info.w, win.info.h))
    else {
        return;
    };
    let (x, y, w, h) = info;
    let moving_id = state.interactive_move.as_ref().map(|mv| mv.view_id);
    let resizing_id = state.interactive_resize.as_ref().map(|rz| rz.view_id);
    let Some(idx) = state.views.iter().position(|view| view.x11_window == Some(id)) else {
        return;
    };
    let view_id = state.views[idx].id;
    let wm_owned = state.views[idx].fullscreen
        || state.views[idx].maximized.is_any()
        || state.views[idx].tiled.is_some()
        || state.views[idx].constrained_outer.is_some()
        || moving_id == Some(view_id)
        || resizing_id == Some(view_id);
    if state.views[idx].hold_client_position && !wm_owned {
        let same_x = (mask & 1) == 0 || x == state.views[idx].location.x;
        let same_y = (mask & 2) == 0 || y == state.views[idx].location.y;
        if same_x && same_y {
            state.views[idx].hold_client_position = false;
        } else if let Some(win) = state.xwayland.windows.get_mut(&id) {
            // The client still has the pre-dock position. Keep the compositor's.
            win.last_sent = None;
            return;
        }
    }
    if wm_owned {
        if let Some(win) = state.xwayland.windows.get_mut(&id) {
            win.last_sent = None;
        }
        return;
    }
    let view = &mut state.views[idx];
    if mask & 1 != 0 {
        view.location.x = x;
    }
    if mask & 2 != 0 {
        view.location.y = y;
    }
    if mask & (4 | 8) != 0 {
        let mut inner = view.toplevel.inner.lock().unwrap();
        let cur = inner.geometry.map(|g| (g.size.w, g.size.h)).unwrap_or((1, 1));
        let nw = if mask & 4 != 0 {
            w.max(1) as i32
        } else {
            cur.0.max(1)
        };
        let nh = if mask & 8 != 0 {
            h.max(1) as i32
        } else {
            cur.1.max(1)
        };
        inner.geometry = Some(Rectangle::new(Point::new(0, 0), Size::new(nw, nh)));
        inner.pending_size = Some((nw, nh));
        inner.pending_size_unapplied = false;
        drop(inner);
        view.mark_ssd_dirty();
        state.note_view_size_changed(view_id);
    }
}

pub fn note_wayland_serial(state: &mut GefachState, serial: u64, surface: WlSurface) {
    state.xwayland.serial_surfaces.insert(serial, surface.clone());
    if let Some(id) = state.xwayland.serial_windows.get(&serial).copied() {
        attach_surface(state, id, surface);
    }
}

fn note_x_serial(state: &mut GefachState, id: u32, serial: u64) {
    ensure_window(state, id);
    state.xwayland.serial_windows.insert(serial, id);
    if let Some(surface) = state.xwayland.serial_surfaces.get(&serial).cloned() {
        attach_surface(state, id, surface);
    }
}

fn attach_surface(state: &mut GefachState, id: u32, surface: WlSurface) {
    ensure_window(state, id);
    if let Some(win) = state.xwayland.windows.get_mut(&id) {
        win.surface = Some(surface);
    }
    try_show(state, id);
}

fn try_show(state: &mut GefachState, id: u32) {
    let Some(win) = state.xwayland.windows.get(&id) else {
        return;
    };
    if win.shown || win.unmapped {
        return;
    }
    let Some(surface) = win.surface.clone() else {
        return;
    };
    if !surface.is_alive() {
        return;
    }
    let presence = win.presence;
    let info = win.info.clone();
    match presence {
        Presence::Managed => show_managed(state, id, surface, &info),
        Presence::Unmanaged => show_unmanaged(state, id, surface, &info),
        Presence::Unknown | Presence::Skip => {}
    }
}

fn show_unmanaged(state: &mut GefachState, id: u32, surface: WlSurface, info: &WindowInfo) {
    state.xwayland.unmanaged.retain(|un| un.window != id);
    state.xwayland.unmanaged.push(Unmanaged {
        window: id,
        surface,
        x: info.x,
        y: info.y,
        w: info.w.max(1) as i32,
        h: info.h.max(1) as i32,
    });
    if let Some(win) = state.xwayland.windows.get_mut(&id) {
        win.shown = true;
    }
    state.mark_all_outputs_dirty();
}

fn show_managed(state: &mut GefachState, id: u32, surface: WlSurface, info: &WindowInfo) {
    if state.views.iter().any(|view| view.x11_window == Some(id)) {
        if let Some(win) = state.xwayland.windows.get_mut(&id) {
            win.shown = true;
        }
        return;
    }
    let parent = info.transient.and_then(|parent| {
        state.xwayland.windows.get(&parent).and_then(|win| win.surface.clone()).or_else(|| {
            state
                .views
                .iter()
                .find(|view| view.x11_window == Some(parent))
                .and_then(|view| view.toplevel.try_wl_surface())
        })
    });
    let w = info.w.max(1) as i32;
    let h = info.h.max(1) as i32;
    let positioned = info.x != 0 || info.y != 0;
    let fullscreen = info.states.iter().any(|s| s == "_NET_WM_STATE_FULLSCREEN");
    let maximized = MaximizeState {
        horizontal: info.states.iter().any(|s| s == "_NET_WM_STATE_MAXIMIZED_HORZ"),
        vertical: info.states.iter().any(|s| s == "_NET_WM_STATE_MAXIMIZED_VERT"),
    };
    let stacking = if info.states.iter().any(|s| s == "_NET_WM_STATE_ABOVE") {
        StackingLayer::Top
    } else if info.states.iter().any(|s| s == "_NET_WM_STATE_BELOW") {
        StackingLayer::Bottom
    } else {
        StackingLayer::Normal
    };
    let handle = ToplevelHandle {
        inner: std::sync::Arc::new(std::sync::Mutex::new(ToplevelInner {
            wl_surface: Some(surface),
            title: info.title.clone(),
            app_id: if info.class.is_empty() {
                info.instance.clone()
            } else {
                info.class.clone()
            },
            geometry: Some(Rectangle::new(Point::new(0, 0), Size::new(w, h))),
            parent,
            ..ToplevelInner::default()
        })),
    };
    state.xwayland.pending_view = Some(PendingX11 {
        window: id,
        modal: info.states.iter().any(|s| s == "_NET_WM_STATE_MODAL"),
        skip_taskbar: info.states.iter().any(|s| s == "_NET_WM_STATE_SKIP_TASKBAR"),
        fullscreen,
        maximized,
        stacking,
        positioned,
        location: Point::new(info.x, info.y),
    });
    let ssd = state.rc.decoration.draw_ssd() && !fullscreen;
    state.register_new_view(handle, ssd);
    if let Some(win) = state.xwayland.windows.get_mut(&id) {
        win.shown = true;
    }
    sync_views(state);
}

/// Apply the X11 window that `register_new_view` is about to place and focus.
pub fn finish_pending_view(state: &mut GefachState) {
    let Some(pending) = state.xwayland.pending_view.take() else {
        return;
    };
    let Some(view) = state.views.last_mut() else {
        state.xwayland.pending_view = Some(pending);
        return;
    };
    view.x11_window = Some(pending.window);
    view.modal = pending.modal;
    view.skip_taskbar = pending.skip_taskbar || view.skip_taskbar;
    view.fullscreen = pending.fullscreen;
    view.maximized = pending.maximized;
    view.stacking = pending.stacking;
    if pending.positioned || pending.fullscreen {
        view.location = pending.location;
        view.placed = true;
    }
}

fn hide_window(state: &mut GefachState, id: u32) {
    if let Some(win) = state.xwayland.windows.get_mut(&id) {
        win.shown = false;
        win.unmapped = true;
        win.surface = None;
        win.presence = Presence::Unknown;
    }
    state.xwayland.unmanaged.retain(|un| un.window != id);
    let ids: Vec<u64> =
        state.views.iter().filter(|view| view.x11_window == Some(id)).map(|view| view.id).collect();
    for vid in ids {
        state.start_burn_close_for_view_id(vid);
        close_foreign_toplevel(state, vid);
        state.views.retain(|view| view.id != vid);
        state.focus_history.retain(|existing| *existing != vid);
        if state.active_view_id == Some(vid) {
            state.active_view_id = None;
            let ws = state.workspaces.current;
            let next = state
                .views
                .iter()
                .rev()
                .find(|view| view.is_visible_on_workspace(ws))
                .map(|view| view.id);
            state.focus_view(next);
        }
    }
    if state.xwayland.focused_x == Some(id) {
        state.xwayland.focused_x = None;
    }
    state.mark_desktop_dirty();
}

fn drop_all_windows(state: &mut GefachState) {
    let ids: Vec<u32> = state.xwayland.windows.keys().copied().collect();
    for id in ids {
        hide_window(state, id);
    }
    state.xwayland.windows.clear();
    state.xwayland.unmanaged.clear();
    state.xwayland.grab = None;
}

pub fn surface_gone(state: &mut GefachState, surface: &WlSurface) {
    let ids: Vec<u32> = state
        .xwayland
        .windows
        .iter()
        .filter(|(_, win)| win.surface.as_ref() == Some(surface))
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        if let Some(win) = state.xwayland.windows.get_mut(&id) {
            win.surface = None;
            win.shown = false;
        }
    }
    state.xwayland.unmanaged.retain(|un| &un.surface != surface);
    if state.xwayland.grab.as_ref() == Some(surface) {
        state.xwayland.grab = None;
        restore_keyboard_focus(state);
    }
}

pub fn on_commit(state: &mut GefachState, surface: &WlSurface) {
    shell::commit_surface(state, surface);
    if state
        .views
        .iter()
        .any(|view| view.x11_window.is_some() && view.toplevel.same_surface(surface))
    {
        sync_views(state);
    }
}

pub fn on_destroy(state: &mut GefachState, surface: &WlSurface) {
    shell::destroy_surface(state, surface);
}

/// Push view geometry, minimize and focus into the X server.
pub fn sync_views(state: &mut GefachState) {
    let mut cmds = Vec::new();
    for view in &state.views {
        let Some(id) = view.x11_window else {
            continue;
        };
        let Some(win) = state.xwayland.windows.get(&id) else {
            continue;
        };
        if view.minimized {
            if !win.unmapped {
                cmds.push((id, None, true));
            }
            continue;
        }
        if win.unmapped {
            cmds.push((id, None, false));
        }
        let (w, h) = {
            let inner = view.toplevel.inner.lock().unwrap();
            inner.pending_size.unwrap_or_else(|| {
                let geom = inner.geometry.unwrap_or_else(|| Rectangle::from_size(Size::new(1, 1)));
                (geom.size.w.max(1), geom.size.h.max(1))
            })
        };
        let next = (view.location.x, view.location.y, w.max(1) as u32, h.max(1) as u32);
        if win.last_sent != Some(next) {
            cmds.push((id, Some(next), false));
        }
    }
    for (id, geom, unmap) in cmds {
        if unmap {
            command(
                state,
                WmCommand::Unmap {
                    id,
                },
            );
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                win.unmapped = true;
            }
            continue;
        }
        if let Some((x, y, w, h)) = geom {
            command(
                state,
                WmCommand::Configure {
                    id,
                    x,
                    y,
                    w,
                    h,
                },
            );
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                win.last_sent = Some((x, y, w, h));
                win.unmapped = false;
            }
            if let Some(view) = state.views.iter().find(|view| view.x11_window == Some(id)) {
                view.toplevel.inner.lock().unwrap().geometry =
                    Some(Rectangle::new(Point::new(0, 0), Size::new(w as i32, h as i32)));
            }
        } else {
            command(
                state,
                WmCommand::Map {
                    id,
                },
            );
            if let Some(win) = state.xwayland.windows.get_mut(&id) {
                win.unmapped = false;
            }
        }
    }
    note_keyboard_focus(state);
}

/// Live `zwp_xwayland_keyboard_grab_v1` surface, if Xwayland still holds one.
pub fn keyboard_grab_surface(state: &GefachState) -> Option<WlSurface> {
    state.xwayland.grab.clone().filter(|surface| surface.is_alive())
}

pub fn note_keyboard_focus(state: &mut GefachState) {
    if state.focused_layer_surface.is_some() {
        if state.xwayland.focused_x.take().is_some() {
            command(
                state,
                WmCommand::Focus {
                    id: None,
                    take_focus: false,
                },
            );
        }
        return;
    }
    let want = state.active_view_id.and_then(|id| {
        state.views.iter().find(|view| view.id == id).and_then(|view| view.x11_window)
    });
    // The grab receives keys only while an X11 window is focused. A Wayland
    // window keeps the seat focus just applied, and Xwayland is told that no
    // X11 window has focus so it stops forwarding keys to the previous client.
    if want.is_some() {
        if let Some(grab) = keyboard_grab_surface(state) {
            state.seat.keyboard.set_focus(Some(grab), next_serial());
        }
    }
    let take_focus = want
        .is_some_and(|id| state.xwayland.windows.get(&id).is_some_and(|win| win.info.take_focus));
    if state.xwayland.focused_x != want {
        state.xwayland.focused_x = want;
        command(
            state,
            WmCommand::Focus {
                id: want,
                take_focus,
            },
        );
    }
}

pub fn restore_keyboard_focus(state: &mut GefachState) {
    state.xwayland.focused_x = None;
    state.sync_keyboard_focus();
}

pub fn close_x11(state: &mut GefachState, window: u32, kill: bool) {
    if kill {
        command(
            state,
            WmCommand::Kill {
                id: window,
            },
        );
    } else {
        command(
            state,
            WmCommand::Delete {
                id: window,
            },
        );
    }
}

pub fn push_wayland_selection(state: &mut GefachState, primary: bool) {
    if state.xwayland.mode == XwaylandMode::Off {
        return;
    }
    if primary && !state.rc.primary_selection {
        return;
    }
    let slot = if primary {
        &state.data_device_state.primary
    } else {
        &state.data_device_state.clipboard
    };
    match slot {
        Some(sel) if sel.is_x11() => {}
        Some(sel) => {
            let Some(mimes) = sel.export_mimes() else {
                return;
            };
            command(
                state,
                WmCommand::Own {
                    primary,
                    mimes,
                },
            );
        }
        None => command(
            state,
            WmCommand::Disown {
                primary,
            },
        ),
    }
}

fn install_x_selection(state: &mut GefachState, primary: bool, mut mimes: Vec<String>) {
    if primary && !state.rc.primary_selection {
        return;
    }
    let Some(bridge) = state.xwayland.bridge.clone() else {
        return;
    };
    if mimes.is_empty() {
        let current = if primary {
            &state.data_device_state.primary
        } else {
            &state.data_device_state.clipboard
        };
        if current.as_ref().is_some_and(|sel| sel.is_x11()) {
            let dh = state.display_handle.clone();
            let focus = state.seat.keyboard.focused_surface().and_then(|surface| surface.client());
            if primary {
                state.data_device_state.set_primary(&dh, None, focus.as_ref(), true);
            } else {
                state.data_device_state.set_clipboard(&dh, None, focus.as_ref());
            }
        }
        return;
    }
    if mimes.iter().any(|mime| mime.starts_with("text/plain") || mime == "UTF8_STRING") {
        if !mimes.iter().any(|mime| mime == "text/plain") {
            mimes.push("text/plain".into());
        }
        if !mimes.iter().any(|mime| mime == "text/plain;charset=utf-8") {
            mimes.push("text/plain;charset=utf-8".into());
        }
    }
    let sel = crate::wayland::data_device::ActiveSelection::x11(primary, mimes, bridge);
    let dh = state.display_handle.clone();
    let focus = state.seat.keyboard.focused_surface().and_then(|surface| surface.client());
    if primary {
        state.data_device_state.set_primary(&dh, Some(sel), focus.as_ref(), true);
    } else {
        state.data_device_state.set_clipboard(&dh, Some(sel), focus.as_ref());
    }
}

fn satisfy_wayland_selection(state: &mut GefachState, token: u64, primary: bool, mime: String) {
    let slot = if primary {
        state.data_device_state.primary.clone()
    } else {
        state.data_device_state.clipboard.clone()
    };
    let Some(bridge) = state.xwayland.bridge.clone() else {
        return;
    };
    let Some(sel) = slot else {
        bridge.send(WmCommand::Provide {
            token,
            bytes: Vec::new(),
        });
        return;
    };
    if sel.is_x11() {
        bridge.send(WmCommand::Provide {
            token,
            bytes: Vec::new(),
        });
        return;
    }
    std::thread::Builder::new()
        .name("gefach-xsel".into())
        .spawn(move || {
            let bytes = read_selection(&sel, mime);
            bridge.send(WmCommand::Provide {
                token,
                bytes,
            });
        })
        .ok();
}

fn read_selection(sel: &crate::wayland::data_device::ActiveSelection, mime: String) -> Vec<u8> {
    let Ok((mut read, write)) = std::io::pipe() else {
        return Vec::new();
    };
    let Ok(fd) = owned_from_pipe(write) else {
        return Vec::new();
    };
    sel.send(mime, fd);
    let mut bytes = Vec::new();
    let _ = read.read_to_end(&mut bytes);
    bytes
}

fn owned_from_pipe(write: std::io::PipeWriter) -> std::io::Result<OwnedFd> {
    Ok(unsafe { OwnedFd::from_raw_fd(write.into_raw_fd()) })
}

fn command(state: &mut GefachState, cmd: WmCommand) {
    if let Some(bridge) = &state.xwayland.bridge {
        bridge.send(cmd);
    }
}

fn export_display_env(state: &mut GefachState) {
    let Some(held) = state.xwayland.sockets.as_ref() else {
        return;
    };
    let name = held.display_name.clone();
    let auth = held.auth_path.clone();
    state.xwayland.display_exported = true;
    unsafe {
        std::env::set_var("DISPLAY", name);
        std::env::set_var("XAUTHORITY", auth);
    }
}

fn reap(state: &mut GefachState) {
    if let Some(token) = state.xwayland.display_token.take() {
        if let Some(ref mut remove_cb) = state.xwayland.remove_source_cb {
            remove_cb(token);
        }
    }
    state.xwayland.pending_wm = None;
    if let Some(bridge) = &state.xwayland.bridge {
        bridge.send(WmCommand::Shutdown);
    }
    if let Some(mut child) = state.xwayland.child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    if let Some(handle) = state.xwayland.xwm.take() {
        let _ = handle.join();
    }
    state.xwayland.bridge = None;
}

fn start_xwm_thread(state: &mut GefachState, wm: UnixStream) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (wake_read, wake_write) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(err) => {
            warn!("Xwayland wake pipe: {err}");
            return;
        }
    };
    let _ = wake_read.set_nonblocking(true);
    let _ = wake_write.set_nonblocking(true);
    let Some(host) = state.xwayland.host_tx.clone() else {
        return;
    };
    state.xwayland.bridge = Some(X11Bridge::new(cmd_tx, wake_write));
    match std::thread::Builder::new().name("gefach-xwm".into()).stack_size(256 * 1024).spawn(
        move || {
            wm::run(wm, host, cmd_rx, wake_read);
        },
    ) {
        Ok(handle) => state.xwayland.xwm = Some(handle),
        Err(err) => {
            warn!("Xwayland worker thread: {err}");
            state.xwayland.bridge = None;
        }
    }
}

fn spawn_now(state: &mut GefachState) {
    if state.xwayland.child.is_some() {
        return;
    }
    if server::find_xwayland().is_none() {
        warn!("Xwayland was not found on PATH; X11 clients will not run");
        return;
    }
    stop_watcher(state);
    if let Some(token) = state.xwayland.display_token.take() {
        if let Some(ref mut remove_cb) = state.xwayland.remove_source_cb {
            remove_cb(token);
        }
    }
    let (ours, theirs) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(err) => {
            warn!("Xwayland wayland socket: {err}");
            recover_after_exit(state, true);
            return;
        }
    };
    if let Err(err) = state
        .display_handle
        .insert_client(ours, Arc::new(crate::state::GefachClientState::xwayland()))
    {
        warn!("Xwayland wayland client: {err}");
        recover_after_exit(state, true);
        return;
    }
    let Some(held) = state.xwayland.sockets.take() else {
        prepare(state);
        let Some(held) = state.xwayland.sockets.take() else {
            return;
        };
        spawn_with_held(state, theirs, held);
        return;
    };
    spawn_with_held(state, theirs, held);
}

fn spawn_with_held(state: &mut GefachState, theirs: UnixStream, held: HeldDisplay) {
    let terminate = state.xwayland.mode == XwaylandMode::Lazy;
    let spawned = match server::spawn_held(theirs, held, terminate) {
        Ok(spawned) => spawned,
        Err((held, err)) => {
            warn!("Xwayland: {err}");
            state.xwayland.sockets = Some(held);
            recover_after_exit(state, true);
            return;
        }
    };
    let display_name = spawned.held.display_name.clone();
    let display_fd = spawned.display_fd;
    state.xwayland.pending_wm = Some(spawned.wm);
    state.xwayland.child = Some(spawned.child);
    state.xwayland.sockets = Some(spawned.held);
    state.xwayland.last_spawn_at = Some(Instant::now());
    state.xwayland.ready_seen = false;
    export_display_env(state);
    if let Some(ref mut watch_display_cb) = state.xwayland.watch_display_cb {
        match watch_display_cb(display_fd, display_name) {
            Ok(token) => state.xwayland.display_token = Some(token),
            Err(err) => {
                warn!("{err}");
                reap(state);
                recover_after_exit(state, true);
            }
        }
    }
}

/// Hit-test override-redirect X windows. Coordinates are global logical pixels.
pub fn unmanaged_under(
    state: &GefachState,
    pt: Point<f64, Logical>,
) -> Option<(WlSurface, Point<f64, Logical>)> {
    for un in state.xwayland.unmanaged.iter().rev() {
        if !un.surface.is_alive() {
            continue;
        }
        let rel = Point::new(pt.x - un.x as f64, pt.y - un.y as f64);
        if let Some(hit) = crate::wayland::compositor::surface_hit_test(&un.surface, rel) {
            return Some(hit);
        }
        let rect = Rectangle::new(Point::new(0, 0), Size::new(un.w.max(1), un.h.max(1)));
        if rect.contains_f64(rel) {
            let allows = SurfaceData::of(&un.surface)
                .map(|data| {
                    data.inner
                        .lock()
                        .unwrap()
                        .input_region
                        .as_ref()
                        .is_none_or(|region| region.contains(rel))
                })
                .unwrap_or(true);
            if allows {
                return Some((un.surface.clone(), rel));
            }
        }
    }
    None
}

pub fn push_unmanaged(
    items: &mut Vec<crate::render::RenderItem>,
    state: &GefachState,
    out_loc: Point<i32, Logical>,
) {
    for un in &state.xwayland.unmanaged {
        if !un.surface.is_alive() {
            continue;
        }
        let pos = Point::new(un.x - out_loc.x, un.y - out_loc.y);
        crate::render::push_surface_tree(items, &un.surface, pos);
    }
}
