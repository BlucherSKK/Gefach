// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
//! `xdg_toplevel_drag_v1`: move a toplevel with an ongoing `wl_data_device` drag.
//!
//! A client attaches a toplevel (usually still unmapped) to the drag source. Once that
//! window has a size, Gefach moves it as an interactive move, with the protocol offset
//! kept under the pointer. The attached window is not a drop target. Releasing the
//! button away from an accepting surface still finishes the drag with
//! `dnd_drop_performed` and `dnd_finished`, so the new window stays. Escape cancels
//! the source and the client deletes the window.

use wayland_protocols::xdg::toplevel_drag::v1::server::{
    xdg_toplevel_drag_manager_v1::{self, XdgToplevelDragManagerV1},
    xdg_toplevel_drag_v1::{self, XdgToplevelDragV1},
};
use wayland_server::protocol::wl_data_source::WlDataSource;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::GefachState;
use crate::wayland::compositor::SurfaceData;
use crate::wayland::data_device::DataDeviceState;
use crate::wayland::xdg_shell::ToplevelHandle;

pub struct ToplevelDragSession {
    pub resource: XdgToplevelDragV1,
    pub manager: XdgToplevelDragManagerV1,
    pub source: WlDataSource,
    pub attached: Option<AttachedToplevel>,
    /// `dnd_drop_performed` or `cancelled` has been sent for `source`.
    pub ended: bool,
}

pub struct AttachedToplevel {
    pub toplevel: wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel,
    pub x_offset: i32,
    pub y_offset: i32,
}

impl DataDeviceState {
    pub(crate) fn toplevel_drag_global(
        display: &DisplayHandle,
    ) -> wayland_server::backend::GlobalId {
        display.create_global::<GefachState, XdgToplevelDragManagerV1, ()>(1, ())
    }

    pub fn mark_toplevel_drag_ended(&mut self, source: &WlDataSource) {
        for session in &mut self.toplevel_drags {
            if &session.source == source {
                session.ended = true;
            }
        }
    }

    /// Attachment of the grab that is still running.
    pub fn current_toplevel_attachment(&self) -> Option<&AttachedToplevel> {
        let source = self.drag_source_handle()?;
        self.toplevel_drags.iter().find_map(|session| {
            if session.ended || session.source != source || !session.resource.is_alive() {
                None
            } else {
                session.attached.as_ref().filter(|attached| attached.toplevel.is_alive())
            }
        })
    }

    pub fn clear_toplevel_attachment_for_surface(&mut self, surface: &WlSurface) -> bool {
        let mut cleared = false;
        for session in &mut self.toplevel_drags {
            let matches = session.attached.as_ref().is_some_and(|attached| {
                attached
                    .toplevel
                    .data::<ToplevelHandle>()
                    .and_then(|handle| handle.try_wl_surface())
                    == Some(surface.clone())
            });
            if matches {
                session.attached = None;
                cleared = true;
            }
        }
        cleared
    }
}

fn toplevel_is_mapped(
    toplevel: &wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel,
) -> bool {
    let Some(handle) = toplevel.data::<ToplevelHandle>() else {
        return false;
    };
    let Some(surface) = handle.try_wl_surface() else {
        return false;
    };
    SurfaceData::of(&surface).is_some_and(|data| data.inner.lock().unwrap().buffer.is_some())
}

fn session_mut<'a>(
    state: &'a mut GefachState,
    source: &WlDataSource,
) -> Option<&'a mut ToplevelDragSession> {
    state.data_device_state.toplevel_drags.iter_mut().find(|session| &session.source == source)
}

impl GlobalDispatch<XdgToplevelDragManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<XdgToplevelDragManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgToplevelDragManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &XdgToplevelDragManagerV1,
        request: xdg_toplevel_drag_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_toplevel_drag_manager_v1::Request::GetXdgToplevelDrag {
                id,
                data_source,
            } => {
                let duplicate =
                    state.data_device_state.toplevel_drags.iter().any(|session| {
                        &session.source == &data_source && session.resource.is_alive()
                    });
                let used = data_source
                    .data::<crate::wayland::data_device::SourceMimes>()
                    .is_some_and(|data| *data.used.lock().unwrap());
                if duplicate || used || !data_source.is_alive() {
                    resource.post_error(
                        xdg_toplevel_drag_manager_v1::Error::InvalidSource,
                        "data source cannot be used for toplevel drag",
                    );
                    return;
                }
                let drag = data_init.init(id, data_source.clone());
                state.data_device_state.toplevel_drags.push(ToplevelDragSession {
                    resource: drag,
                    manager: resource.clone(),
                    source: data_source,
                    attached: None,
                    ended: false,
                });
            }
            xdg_toplevel_drag_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<XdgToplevelDragV1, WlDataSource> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &XdgToplevelDragV1,
        request: xdg_toplevel_drag_v1::Request,
        data: &WlDataSource,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_toplevel_drag_v1::Request::Destroy => {
                let allow = state.data_device_state.toplevel_drags.iter().any(|session| {
                    &session.resource == resource && (session.ended || !session.source.is_alive())
                });
                if !allow {
                    resource
                        .post_error(xdg_toplevel_drag_v1::Error::OngoingDrag, "drag has not ended");
                }
            }
            xdg_toplevel_drag_v1::Request::Attach {
                toplevel,
                x_offset,
                y_offset,
            } => {
                let blocked = session_mut(state, data)
                    .and_then(|session| session.attached.as_ref())
                    .is_some_and(|attached| {
                        attached.toplevel.is_alive() && toplevel_is_mapped(&attached.toplevel)
                    });
                if blocked {
                    resource.post_error(
                        xdg_toplevel_drag_v1::Error::ToplevelAttached,
                        "valid toplevel already attached",
                    );
                    return;
                }
                if let Some(session) = session_mut(state, data) {
                    session.attached = Some(AttachedToplevel {
                        toplevel,
                        x_offset,
                        y_offset,
                    });
                }
                state.sync_toplevel_drag_window();
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &XdgToplevelDragV1,
        _data: &WlDataSource,
    ) {
        state.data_device_state.toplevel_drags.retain(|session| &session.resource != resource);
    }
}

/// `set_selection` on a toplevel-drag source is `invalid_source`.
pub fn reject_selection_source(state: &mut GefachState, source: &WlDataSource) -> bool {
    let Some(manager) = state
        .data_device_state
        .toplevel_drags
        .iter()
        .find(|session| &session.source == source && session.resource.is_alive())
        .map(|session| session.manager.clone())
    else {
        return false;
    };
    if manager.is_alive() {
        manager.post_error(
            xdg_toplevel_drag_manager_v1::Error::InvalidSource,
            "data source is reserved for toplevel drag",
        );
    }
    true
}
