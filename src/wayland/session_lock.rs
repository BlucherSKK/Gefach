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
//! Direct `ext_session_lock_manager_v1` implementation.

use std::sync::{Arc, Mutex};

use wayland_protocols::ext::session_lock::v1::server::{
    ext_session_lock_manager_v1::{self, ExtSessionLockManagerV1},
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_output::WlOutput;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::GefachState;
use crate::types::next_serial;
use crate::wayland::compositor::{SurfaceData, SurfaceRole};
use crate::wayland::output::OutputHandle;

#[derive(Debug, Clone)]
pub struct LockSurfaceHandle {
    pub wl_surface: WlSurface,
    pub lock_surface: ExtSessionLockSurfaceV1,
}

impl LockSurfaceHandle {
    pub fn wl_surface(&self) -> &WlSurface {
        &self.wl_surface
    }

    pub fn send_configure(&self, width: u32, height: u32) {
        if self.lock_surface.is_alive() {
            self.lock_surface.configure(next_serial(), width.max(1), height.max(1));
        }
    }
}

pub struct SessionLockState {
    _global: GlobalId,
    pub active_lock: Option<ExtSessionLockV1>,
}

impl SessionLockState {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            _global: display.create_global::<GefachState, ExtSessionLockManagerV1, ()>(1, ()),
            active_lock: None,
        }
    }
}

impl GlobalDispatch<ExtSessionLockManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ExtSessionLockManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ExtSessionLockManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ExtSessionLockManagerV1,
        request: ext_session_lock_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_session_lock_manager_v1::Request::Lock {
            id,
        } = request
        {
            let lock = data_init.init(id, ());
            if state.session_locked {
                lock.finished();
                return;
            }
            state.session_locked = true;
            state.session_lock_state.active_lock = Some(lock.clone());
            state.mark_all_outputs_dirty();
            state.sync_keyboard_focus();
            lock.locked();
        }
    }
}

impl Dispatch<ExtSessionLockV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtSessionLockV1,
        request: ext_session_lock_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_session_lock_v1::Request::GetLockSurface {
                id,
                surface,
                output,
            } => {
                if let Some(sd) = SurfaceData::of(&surface) {
                    sd.inner.lock().unwrap().role = SurfaceRole::LockSurface;
                }
                let ls =
                    data_init.init(id, Arc::new(Mutex::new((surface.clone(), output.clone()))));
                let handle = LockSurfaceHandle {
                    wl_surface: surface,
                    lock_surface: ls,
                };
                if let Some(out) = OutputHandle::from_resource(&output) {
                    let name = out.name();
                    if let Some(os) = state.outputs.iter().find(|o| o.name == name) {
                        let sz = os.logical_geometry().size;
                        handle.send_configure(sz.w.max(1) as u32, sz.h.max(1) as u32);
                    }
                    state.lock_surfaces.insert(name, handle);
                    state.mark_all_outputs_dirty();
                    state.sync_keyboard_focus();
                }
            }
            ext_session_lock_v1::Request::UnlockAndDestroy => {
                if state.session_lock_state.active_lock.as_ref() == Some(resource) {
                    state.session_lock_state.active_lock = None;
                    state.session_locked = false;
                    state.lock_surfaces.clear();
                    state.mark_all_outputs_dirty();
                    state.sync_keyboard_focus();
                }
            }
            ext_session_lock_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, Arc<Mutex<(WlSurface, WlOutput)>>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtSessionLockSurfaceV1,
        request: ext_session_lock_surface_v1::Request,
        _data: &Arc<Mutex<(WlSurface, WlOutput)>>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let _ = request;
    }
}
