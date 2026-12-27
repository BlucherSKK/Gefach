// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `xwayland_shell_v1` and `zwp_xwayland_keyboard_grab_v1`.
//!
//! Both globals are visible only to the Wayland client that is the `Xwayland` process.

use std::sync::Mutex;

use wayland_protocols::xwayland::keyboard_grab::zv1::server::{
    zwp_xwayland_keyboard_grab_manager_v1::{self, ZwpXwaylandKeyboardGrabManagerV1},
    zwp_xwayland_keyboard_grab_v1::{self, ZwpXwaylandKeyboardGrabV1},
};
use wayland_protocols::xwayland::shell::v1::server::{
    xwayland_shell_v1::{self, XwaylandShellV1},
    xwayland_surface_v1::{self, XwaylandSurfaceV1},
};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::{GefachState, client_is_xwayland};
use crate::wayland::compositor::{SurfaceData, SurfaceRole};

use super::XwaylandState;

pub struct XwlRole {
    pub surface: WlSurface,
    pub pending_serial: Mutex<Option<u64>>,
    pub committed: Mutex<bool>,
}

impl XwaylandState {
    pub(super) fn advertise_shell(&mut self, display: &DisplayHandle) {
        self.shell_global = Some(display.create_global::<GefachState, XwaylandShellV1, ()>(1, ()));
        self.grab_global =
            Some(display.create_global::<GefachState, ZwpXwaylandKeyboardGrabManagerV1, ()>(1, ()));
    }
}

impl GlobalDispatch<XwaylandShellV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XwaylandShellV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        client_is_xwayland(&client)
    }
}

impl Dispatch<XwaylandShellV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &XwaylandShellV1,
        request: xwayland_shell_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xwayland_shell_v1::Request::Destroy => {}
            xwayland_shell_v1::Request::GetXwaylandSurface {
                id,
                surface,
            } => {
                let role = SurfaceData::of(&surface).map(|data| data.inner.lock().unwrap().role);
                if role
                    .is_some_and(|role| role != SurfaceRole::None && role != SurfaceRole::Xwayland)
                {
                    resource.post_error(
                        xwayland_shell_v1::Error::Role,
                        "wl_surface already has a role",
                    );
                } else if let Some(data) = SurfaceData::of(&surface) {
                    data.inner.lock().unwrap().role = SurfaceRole::Xwayland;
                }
                let role_data = XwlRole {
                    surface: surface.clone(),
                    pending_serial: Mutex::new(None),
                    committed: Mutex::new(false),
                };
                let created = data_init.init(id, role_data);
                state.xwayland.surface_ids.insert(surface.id().protocol_id(), surface.clone());
                state.xwayland.roles.insert(surface.id(), created);
            }
            _ => {}
        }
    }
}

impl Dispatch<XwaylandSurfaceV1, XwlRole> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &XwaylandSurfaceV1,
        request: xwayland_surface_v1::Request,
        data: &XwlRole,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            xwayland_surface_v1::Request::Destroy => {
                let _ = resource;
            }
            xwayland_surface_v1::Request::SetSerial {
                serial_lo,
                serial_hi,
            } => {
                let serial = (u64::from(serial_hi) << 32) | u64::from(serial_lo);
                if serial == 0 {
                    resource.post_error(
                        xwayland_surface_v1::Error::InvalidSerial,
                        "serial must be non-zero",
                    );
                    return;
                }
                if *data.committed.lock().unwrap() {
                    resource.post_error(
                        xwayland_surface_v1::Error::AlreadyAssociated,
                        "xwayland surface serial was already committed",
                    );
                    return;
                }
                *data.pending_serial.lock().unwrap() = Some(serial);
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<ZwpXwaylandKeyboardGrabManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpXwaylandKeyboardGrabManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        client_is_xwayland(&client)
    }
}

impl Dispatch<ZwpXwaylandKeyboardGrabManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpXwaylandKeyboardGrabManagerV1,
        request: zwp_xwayland_keyboard_grab_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_xwayland_keyboard_grab_manager_v1::Request::Destroy => {}
            zwp_xwayland_keyboard_grab_manager_v1::Request::GrabKeyboard {
                id,
                surface,
                ..
            } => {
                let grab = data_init.init(id, surface.clone());
                state.xwayland.grab = Some(surface);
                state.xwayland.grabs.push(grab);
                if state.focused_layer_surface.is_none() {
                    super::note_keyboard_focus(state);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpXwaylandKeyboardGrabV1, WlSurface> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpXwaylandKeyboardGrabV1,
        request: zwp_xwayland_keyboard_grab_v1::Request,
        data: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_xwayland_keyboard_grab_v1::Request::Destroy = request {
            state.xwayland.grabs.retain(|grab| grab != resource);
            if state.xwayland.grab.as_ref() == Some(data) {
                state.xwayland.grab = None;
                super::restore_keyboard_focus(state);
            }
        }
    }
}

/// Apply a double-buffered `set_serial` on `wl_surface.commit`.
pub fn commit_surface(state: &mut GefachState, surface: &WlSurface) {
    let Some(role) = state.xwayland.roles.get(&surface.id()).cloned() else {
        return;
    };
    if !role.is_alive() {
        return;
    }
    let Some(data) = role.data::<XwlRole>() else {
        return;
    };
    let serial = data.pending_serial.lock().unwrap().take();
    let Some(serial) = serial else {
        return;
    };
    if *data.committed.lock().unwrap() {
        role.post_error(
            xwayland_surface_v1::Error::AlreadyAssociated,
            "xwayland surface serial was already committed",
        );
        return;
    }
    *data.committed.lock().unwrap() = true;
    super::note_wayland_serial(state, serial, surface.clone());
}

pub fn destroy_surface(state: &mut GefachState, surface: &WlSurface) {
    let id = surface.id();
    state.xwayland.roles.remove(&id);
    state.xwayland.surface_ids.retain(|_, known| known.id() != id);
    state.xwayland.serial_surfaces.retain(|_, known| known.id() != id);
    super::surface_gone(state, surface);
}
