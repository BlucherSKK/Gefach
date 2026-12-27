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
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use calloop::LoopHandle;
use calloop::channel::{Channel, Sender as HostSender};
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

pub use msg::{WmCommand, X11Bridge};

use msg::{HostEvent, WindowInfo};
use server::HeldDisplay;

/// How an X window should appear once its `wl_surface` is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    Unknown,
    Managed,
    Unmanaged,
    Skip,
}

struct XWin {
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
    serial_surfaces: HashMap<u64, WlSurface>,
    serial_windows: HashMap<u64, u32>,
    windows: HashMap<u32, XWin>,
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
    watcher: Option<JoinHandle<()>>,
    watch_stop: Option<Arc<AtomicBool>>,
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
            watcher: None,
            watch_stop: None,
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
        if let Some(bridge) = &self.bridge {
            bridge.send(WmCommand::Shutdown);
        }
        if let Some(flag) = self.watch_stop.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.xwm.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.watcher.take() {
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

/// Insert the XWM channel and, for `always`, spawn `Xwayland` before autostart.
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
    arm(state);
    Ok(())
}

fn arm(state: &mut GefachState) {
    if state.xwayland.armed || state.xwayland.mode == XwaylandMode::Off {
        return;
    }
    state.xwayland.armed = true;
    match state.xwayland.mode {
        XwaylandMode::Always => spawn_now(state, true),
        XwaylandMode::Lazy => arm_lazy(state),
        XwaylandMode::Off => {}
    }
}

fn arm_lazy(state: &mut GefachState) {
    if state.xwayland.child.is_some() {
        return;
    }
    if state.xwayland.sockets.is_none() {
        match server::hold_display() {
            Ok(held) => state.xwayland.sockets = Some(held),
            Err(err) => {
                warn!("Xwayland lazy mode: {err}");
                return;
            }
        }
    }
    let Some(fd) = state.xwayland.sockets.as_ref().and_then(|held| held.listen.first()) else {
        warn!("Xwayland lazy mode has no listen socket");
        return;
    };
    let Some(dup) = server::dup_raw(fd) else {
        warn!("Xwayland lazy mode could not watch the listen socket");
        return;
    };
    let Some(tx) = state.xwayland.host_tx.clone() else {
        return;
    };
    stop_watcher(state);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let handle = std::thread::Builder::new().name("gefach-xlisten".into()).spawn(move || {
        watch_listen(dup, flag, tx);
    });
    match handle {
        Ok(handle) => {
            state.xwayland.watcher = Some(handle);
            state.xwayland.watch_stop = Some(stop);
            state.xwayland.armed = true;
        }
        Err(err) => warn!("Xwayland listen thread: {err}"),
    }
}

fn stop_watcher(state: &mut GefachState) {
    if let Some(flag) = state.xwayland.watch_stop.take() {
        flag.store(true, Ordering::Relaxed);
    }
    if let Some(handle) = state.xwayland.watcher.take() {
        let _ = handle.join();
    }
}

fn watch_listen(fd: OwnedFd, stop: Arc<AtomicBool>, tx: HostSender<HostEvent>) {
    while !stop.load(Ordering::Relaxed) {
        let mut pfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 200) };
        if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
            let _ = tx.send(HostEvent::ListenerReady);
            return;
        }
    }
}

pub fn dispatch(state: &mut GefachState, event: HostEvent) {
    match event {
        HostEvent::Ready {
            display,
        } => export_display(state, &display),
        HostEvent::Failed(err) => {
            warn!("Xwayland failed: {err}");
            reap(state);
        }
        HostEvent::Died => {
            info!("Xwayland exited");
            drop_all_windows(state);
            reap(state);
            if state.xwayland.mode == XwaylandMode::Lazy {
                state.xwayland.armed = false;
                arm_lazy(state);
            }
        }
        HostEvent::ListenerReady => {
            if state.xwayland.child.is_none() {
                spawn_now(state, false);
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
            if last != Some((x, y, w, h)) {
                if let Some(view) = state.views.iter_mut().find(|view| view.x11_window == Some(id))
                {
                    if !view.fullscreen {
                        view.location = Point::new(x, y);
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
            apply_client_size(state, id);
            sync_views(state);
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
                inner.title = info.title.clone();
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
    }
    try_show(state, id);
}

fn apply_client_size(state: &mut GefachState, id: u32) {
    let Some(info) =
        state.xwayland.windows.get(&id).map(|win| (win.info.x, win.info.y, win.info.w, win.info.h))
    else {
        return;
    };
    let (x, y, w, h) = info;
    if let Some(view) = state.views.iter_mut().find(|view| view.x11_window == Some(id)) {
        view.location = Point::new(x, y);
        view.toplevel.inner.lock().unwrap().geometry =
            Some(Rectangle::new(Point::new(0, 0), Size::new(w.max(1) as i32, h.max(1) as i32)));
        view.mark_ssd_dirty();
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

pub fn note_keyboard_focus(state: &mut GefachState) {
    if let Some(grab) = state.xwayland.grab.clone() {
        if grab.is_alive() {
            state.seat.keyboard.set_focus(Some(grab), next_serial());
            return;
        }
    }
    let want = state.active_view_id.and_then(|id| {
        state.views.iter().find(|view| view.id == id).and_then(|view| view.x11_window)
    });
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
    let surface = state.active_view_id.and_then(|id| {
        state
            .views
            .iter()
            .find(|view| view.id == id)
            .and_then(|view| view.toplevel.try_wl_surface())
    });
    state.seat.keyboard.set_focus(surface, next_serial());
    state.xwayland.focused_x = None;
    note_keyboard_focus(state);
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

fn export_display(state: &mut GefachState, name: &str) {
    if state.xwayland.display_exported {
        return;
    }
    state.xwayland.display_exported = true;
    let auth = state.xwayland.sockets.as_ref().map(|held| held.auth_path.clone());
    unsafe {
        std::env::set_var("DISPLAY", name);
        if let Some(auth) = auth {
            std::env::set_var("XAUTHORITY", auth);
        }
    }
    crate::config::session::sync_activation_environment();
    info!("Xwayland ready on {name}");
}

fn reap(state: &mut GefachState) {
    if let Some(mut child) = state.xwayland.child.take() {
        let _ = child.wait();
    }
    state.xwayland.bridge = None;
    state.xwayland.display_exported = false;
}

fn rearm_lazy(state: &mut GefachState) {
    if state.xwayland.mode == XwaylandMode::Lazy && state.xwayland.child.is_none() {
        arm_lazy(state);
    }
}

fn spawn_now(state: &mut GefachState, wait: bool) {
    if state.xwayland.child.is_some() {
        return;
    }
    if server::find_xwayland().is_none() {
        warn!("Xwayland was not found on PATH; X11 clients will not run");
        return;
    }
    stop_watcher(state);
    let (ours, theirs) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(err) => {
            warn!("Xwayland wayland socket: {err}");
            rearm_lazy(state);
            return;
        }
    };
    if let Err(err) = state
        .display_handle
        .insert_client(ours, Arc::new(crate::state::GefachClientState::xwayland()))
    {
        warn!("Xwayland wayland client: {err}");
        rearm_lazy(state);
        return;
    }
    let spawned = if let Some(held) = state.xwayland.sockets.take() {
        match server::spawn_held(theirs, held) {
            Ok(spawned) => spawned,
            Err((held, err)) => {
                warn!("Xwayland: {err}");
                state.xwayland.sockets = Some(held);
                rearm_lazy(state);
                return;
            }
        }
    } else {
        match server::spawn(theirs) {
            Ok(spawned) => spawned,
            Err(err) => {
                warn!("Xwayland: {err}");
                rearm_lazy(state);
                return;
            }
        }
    };
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (wake_read, wake_write) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(err) => {
            warn!("Xwayland wake pipe: {err}");
            let mut child = spawned.child;
            let _ = child.kill();
            let _ = child.wait();
            state.xwayland.sockets = Some(spawned.held);
            rearm_lazy(state);
            return;
        }
    };
    let _ = wake_read.set_nonblocking(true);
    let _ = wake_write.set_nonblocking(true);
    let Some(host) = state.xwayland.host_tx.clone() else {
        let mut child = spawned.child;
        let _ = child.kill();
        let _ = child.wait();
        state.xwayland.sockets = Some(spawned.held);
        rearm_lazy(state);
        return;
    };
    let display_name = spawned.held.display_name.clone();
    let mut display_fd = spawned.display_fd;
    let wm = spawned.wm;
    state.xwayland.bridge = Some(X11Bridge::new(cmd_tx, wake_write));
    state.xwayland.child = Some(spawned.child);
    state.xwayland.sockets = Some(spawned.held);
    match std::thread::Builder::new().name("gefach-xwm".into()).spawn(move || {
        wm::run(wm, host, cmd_rx, wake_read);
    }) {
        Ok(handle) => state.xwayland.xwm = Some(handle),
        Err(err) => warn!("Xwayland worker thread: {err}"),
    }
    if wait && !server::wait_ready(&mut display_fd, Duration::from_secs(3)) {
        warn!("Xwayland did not report its display within 3s");
    }
    export_display(state, &display_name);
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
