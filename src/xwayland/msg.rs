// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Messages between the X11 worker thread and the compositor thread.
//!
//! `Xwayland` itself stays a child process: it is the X server. This channel is only the
//! window-manager connection (`-wm`), read and written off the calloop thread.

use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Snapshot of ICCCM / EWMH properties the worker read for one X window.
#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub title: String,
    pub class: String,
    pub instance: String,
    pub transient: Option<u32>,
    pub override_redirect: bool,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Atom names such as `_NET_WM_WINDOW_TYPE_DIALOG`.
    pub types: Vec<String>,
    /// Atom names such as `_NET_WM_STATE_MODAL`.
    pub states: Vec<String>,
    pub delete: bool,
    pub take_focus: bool,
}

#[derive(Debug)]
pub enum HostEvent {
    /// `Xwayland` wrote its display number. `DISPLAY` can be exported.
    Ready {
        display: String,
    },
    Failed(String),
    Died,
    /// A client is waiting on the X socket. Lazy mode spawns the server.
    ListenerReady,
    Created {
        id: u32,
    },
    Info {
        id: u32,
        info: WindowInfo,
    },
    /// Managed client asked to be mapped. The compositor must answer with [`WmCommand::Map`].
    MapAsk {
        id: u32,
    },
    /// Client requested focus/activation via `_NET_ACTIVE_WINDOW`.
    Activate {
        id: u32,
        source: u32,
    },
    /// Override-redirect window mapped itself.
    MappedOverride {
        id: u32,
    },
    Unmapped {
        id: u32,
    },
    Destroyed {
        id: u32,
    },
    Geometry {
        id: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        override_redirect: bool,
    },
    /// Managed client asked for a new size or position.
    ClientConfigure {
        id: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        mask: u16,
    },
    Serial {
        id: u32,
        serial: u64,
    },
    LegacySurface {
        id: u32,
        surface_id: u32,
    },
    /// X selection owner changed. `owned_by_us` means the bridge itself took it.
    Selection {
        primary: bool,
        mimes: Vec<String>,
        owned_by_us: bool,
    },
    /// An X client asked for selection bytes that live on the Wayland side.
    Need {
        token: u64,
        primary: bool,
        mime: String,
    },
}

#[derive(Debug)]
pub enum WmCommand {
    Configure {
        id: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
    },
    Map {
        id: u32,
    },
    Unmap {
        id: u32,
    },
    /// `None` moves X input focus back to the WM window.
    Focus {
        id: Option<u32>,
        take_focus: bool,
    },
    Delete {
        id: u32,
    },
    Kill {
        id: u32,
    },
    Own {
        primary: bool,
        mimes: Vec<String>,
    },
    Disown {
        primary: bool,
    },
    Provide {
        token: u64,
        bytes: Vec<u8>,
    },
    /// A Wayland client is reading the X selection. Write the bytes to `fd` and close it.
    Transfer {
        primary: bool,
        mime: String,
        fd: OwnedFd,
    },
    Shutdown,
}

/// Command path from the compositor thread to the X window-manager thread.
#[derive(Clone, Debug)]
pub struct X11Bridge {
    tx: Sender<WmCommand>,
    wake: Arc<Mutex<UnixStream>>,
}

impl X11Bridge {
    pub(crate) fn new(tx: Sender<WmCommand>, wake: UnixStream) -> Self {
        Self {
            tx,
            wake: Arc::new(Mutex::new(wake)),
        }
    }

    pub(crate) fn send(&self, cmd: WmCommand) {
        if self.tx.send(cmd).is_ok() {
            let _ = self.wake.lock().unwrap().write_all(&[1]);
        }
    }

    pub fn transfer(&self, primary: bool, mime: String, fd: OwnedFd) {
        self.send(WmCommand::Transfer {
            primary,
            mime,
            fd,
        });
    }
}
