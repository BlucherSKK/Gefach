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
//! Direct `wl_output` (v4) and `zxdg_output_manager_v1` (v3) implementation.

use std::sync::{Arc, Mutex};

use wayland_protocols::xdg::xdg_output::zv1::server::{
    zxdg_output_manager_v1::{self, ZxdgOutputManagerV1},
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_output::{self, Mode as WlMode, WlOutput};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::GefachState;
use crate::types::{Point, Size, Subpixel, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputMode {
    pub size: Size<i32, crate::types::Physical>,
    pub refresh: i32,
}

#[derive(Debug, Clone)]
pub struct OutputInner {
    pub name: String,
    pub make: String,
    pub model: String,
    pub physical_size: (i32, i32),
    pub subpixel: Subpixel,
    pub modes: Vec<OutputMode>,
    pub preferred_mode: Option<OutputMode>,
    pub current_mode: Option<OutputMode>,
    pub transform: Transform,
    pub scale: f64,
    pub location: Point<i32, crate::types::Logical>,
    pub resources: Vec<WlOutput>,
    pub xdg_outputs: Vec<ZxdgOutputV1>,
}

#[derive(Clone)]
pub struct OutputHandle {
    inner: Arc<Mutex<OutputInner>>,
    global: Arc<Mutex<Option<GlobalId>>>,
}

impl OutputHandle {
    pub fn new(
        name: String,
        make: String,
        model: String,
        physical_size: (i32, i32),
        subpixel: Subpixel,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(OutputInner {
                name,
                make,
                model,
                physical_size,
                subpixel,
                modes: Vec::new(),
                preferred_mode: None,
                current_mode: None,
                transform: Transform::Normal,
                scale: 1.0,
                location: Point::new(0, 0),
                resources: Vec::new(),
                xdg_outputs: Vec::new(),
            })),
            global: Arc::new(Mutex::new(None)),
        }
    }

    pub fn create_global(&self, display: &DisplayHandle) {
        let mut guard = self.global.lock().unwrap();
        if guard.is_none() {
            let gid = display.create_global::<GefachState, WlOutput, OutputHandle>(4, self.clone());
            *guard = Some(gid);
        }
    }

    pub fn name(&self) -> String {
        self.inner.lock().unwrap().name.clone()
    }

    /// A `wl_output` bound by `client`, if that client has seen this output.
    pub fn resource_for_client(&self, client: &wayland_server::Client) -> Option<WlOutput> {
        self.inner
            .lock()
            .unwrap()
            .resources
            .iter()
            .find(|r| r.is_alive() && r.client().as_ref() == Some(client))
            .cloned()
    }

    pub fn scale(&self) -> f64 {
        self.inner.lock().unwrap().scale
    }

    pub fn add_mode(&self, mode: OutputMode) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.modes.contains(&mode) {
            inner.modes.push(mode);
        }
    }

    pub fn set_preferred(&self, mode: OutputMode) {
        self.inner.lock().unwrap().preferred_mode = Some(mode);
    }

    pub fn change_current_state(
        &self,
        mode: Option<OutputMode>,
        transform: Option<Transform>,
        scale: Option<f64>,
        location: Option<Point<i32, crate::types::Logical>>,
    ) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(m) = mode {
            inner.current_mode = Some(m);
            if !inner.modes.contains(&m) {
                inner.modes.push(m);
            }
        }
        if let Some(t) = transform {
            inner.transform = t;
        }
        if let Some(s) = scale {
            inner.scale = s.max(0.1);
        }
        if let Some(l) = location {
            inner.location = l;
        }
        let snapshot = inner.clone();
        drop(inner);
        Self::broadcast(&snapshot);
    }

    pub fn owns_resource(&self, res: &WlOutput) -> bool {
        self.inner.lock().unwrap().resources.iter().any(|r| r == res)
    }

    pub fn from_resource(res: &WlOutput) -> Option<Self> {
        res.data::<OutputHandle>().cloned()
    }

    pub fn client_outputs(&self, client: &Client) -> Vec<WlOutput> {
        self.inner
            .lock()
            .unwrap()
            .resources
            .iter()
            .filter(|r| r.client().as_ref() == Some(client) && r.is_alive())
            .cloned()
            .collect()
    }

    fn logical_size(inner: &OutputInner) -> (i32, i32) {
        let Some(m) = inner.current_mode else {
            return (1, 1);
        };
        let (tw, th) = inner.transform.transform_size(m.size.w, m.size.h);
        let s = inner.scale.max(0.1);
        (((tw as f64) / s).round().max(1.0) as i32, ((th as f64) / s).round().max(1.0) as i32)
    }

    fn send_to_wl_output(inner: &OutputInner, res: &WlOutput) {
        if !res.is_alive() {
            return;
        }
        res.geometry(
            inner.location.x,
            inner.location.y,
            inner.physical_size.0,
            inner.physical_size.1,
            inner.subpixel.to_wl_subpixel(),
            inner.make.clone(),
            inner.model.clone(),
            inner.transform.to_wl_transform(),
        );
        for m in &inner.modes {
            let mut flags = WlMode::empty();
            if inner.current_mode == Some(*m) {
                flags |= WlMode::Current;
            }
            if inner.preferred_mode == Some(*m) {
                flags |= WlMode::Preferred;
            }
            res.mode(flags, m.size.w, m.size.h, m.refresh);
        }
        if res.version() >= 2 {
            res.scale(inner.scale.round().max(1.0) as i32);
        }
        if res.version() >= 4 {
            res.name(inner.name.clone());
            res.description(format!("{} {}", inner.make, inner.model));
        }
        if res.version() >= 2 {
            res.done();
        }
    }

    fn send_to_xdg_output(inner: &OutputInner, res: &ZxdgOutputV1) {
        if !res.is_alive() {
            return;
        }
        let (lw, lh) = Self::logical_size(inner);
        res.logical_position(inner.location.x, inner.location.y);
        res.logical_size(lw, lh);
        if res.version() >= 2 {
            res.name(inner.name.clone());
            res.description(format!("{} {}", inner.make, inner.model));
        }
        if res.version() < 3 {
            res.done();
        }
    }

    fn broadcast(inner: &OutputInner) {
        for xr in &inner.xdg_outputs {
            Self::send_to_xdg_output(inner, xr);
        }
        for r in &inner.resources {
            Self::send_to_wl_output(inner, r);
        }
    }
}

pub struct OutputManagerState {
    _xdg_output_global: GlobalId,
}

impl OutputManagerState {
    pub fn new_with_xdg_output(display: &DisplayHandle) -> Self {
        let gid = display.create_global::<GefachState, ZxdgOutputManagerV1, ()>(3, ());
        Self {
            _xdg_output_global: gid,
        }
    }
}

impl GlobalDispatch<WlOutput, OutputHandle> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlOutput>,
        output: &OutputHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let wl = data_init.init(resource, output.clone());
        let mut inner = output.inner.lock().unwrap();
        inner.resources.retain(Resource::is_alive);
        inner.resources.push(wl.clone());
        let snap = inner.clone();
        drop(inner);
        OutputHandle::send_to_wl_output(&snap, &wl);
    }
}

impl Dispatch<WlOutput, OutputHandle> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &WlOutput,
        request: wl_output::Request,
        data: &OutputHandle,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_output::Request::Release = request {
            data.inner.lock().unwrap().resources.retain(|r| r != resource && r.is_alive());
        }
    }

    fn destroyed(
        _state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &WlOutput,
        data: &OutputHandle,
    ) {
        data.inner.lock().unwrap().resources.retain(|r| r != resource && r.is_alive());
    }
}

impl GlobalDispatch<ZxdgOutputManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZxdgOutputManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZxdgOutputManagerV1,
        request: zxdg_output_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_output_manager_v1::Request::GetXdgOutput {
            id,
            output,
        } = request
        {
            let Some(handle) = OutputHandle::from_resource(&output) else {
                let _ = data_init.init(id, None);
                return;
            };
            let xo = data_init.init(id, Some(handle.clone()));
            let mut inner = handle.inner.lock().unwrap();
            inner.xdg_outputs.retain(Resource::is_alive);
            inner.xdg_outputs.push(xo.clone());
            let snap = inner.clone();
            drop(inner);
            OutputHandle::send_to_xdg_output(&snap, &xo);
            if xo.version() >= 3 && output.version() >= 2 && output.is_alive() {
                output.done();
            }
        }
    }
}

impl Dispatch<ZxdgOutputV1, Option<OutputHandle>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &ZxdgOutputV1,
        request: zxdg_output_v1::Request,
        data: &Option<OutputHandle>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_output_v1::Request::Destroy = request {
            if let Some(h) = data {
                h.inner.lock().unwrap().xdg_outputs.retain(|r| r != resource && r.is_alive());
            }
        }
    }

    fn destroyed(
        _state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &ZxdgOutputV1,
        data: &Option<OutputHandle>,
    ) {
        if let Some(h) = data {
            h.inner.lock().unwrap().xdg_outputs.retain(|r| r != resource && r.is_alive());
        }
    }
}
