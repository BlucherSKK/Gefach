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
//! Direct `wl_compositor`, `wl_surface`, `wl_subcompositor`, `wp_viewporter`,
//! and `wp_fractional_scale_manager_v1` implementation.

use std::sync::{Arc, Mutex};

use wayland_protocols::wp::fractional_scale::v1::server::{
    wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::server::{
    wp_viewport::{self, WpViewport},
    wp_viewporter::{self, WpViewporter},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_callback::{self, WlCallback};
use wayland_server::protocol::wl_compositor::{self, WlCompositor};
use wayland_server::protocol::wl_region::{self, WlRegion};
use wayland_server::protocol::wl_subcompositor::{self, WlSubcompositor};
use wayland_server::protocol::wl_subsurface::{self, WlSubsurface};
use wayland_server::protocol::wl_surface::{self, WlSurface};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::GefachState;
use crate::types::{Logical, Point, Rectangle, Size};
use crate::wayland::shm::BufferData;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfaceRole {
    #[default]
    None,
    XdgToplevel,
    XdgPopup,
    LayerSurface,
    Subsurface,
    LockSurface,
    Cursor,
}

#[derive(Debug, Default)]
pub struct SurfacePending {
    pub buffer: Option<Option<WlBuffer>>,
    pub buffer_offset: (i32, i32),
    pub buffer_scale: Option<i32>,
    pub buffer_transform: Option<wayland_server::protocol::wl_output::Transform>,
    pub frame_callbacks: Vec<WlCallback>,
    pub viewport_src: Option<Option<(f64, f64, f64, f64)>>,
    pub viewport_dst: Option<Option<(i32, i32)>>,
}

#[derive(Debug)]
pub struct SurfaceState {
    pub role: SurfaceRole,
    pub buffer: Option<WlBuffer>,
    pub buffer_size: Size<i32, Logical>,
    pub buffer_scale: i32,
    pub commit_serial: u64,
    pub viewport_src: Option<(f64, f64, f64, f64)>,
    pub viewport_dst: Option<(i32, i32)>,
    pub frame_callbacks: Vec<WlCallback>,
    pub pending: SurfacePending,
    pub subsurfaces: Vec<WlSurface>,
    pub subsurface_parent: Option<WlSurface>,
    pub subsurface_pos: Point<i32, Logical>,
    pub fractional_scales: Vec<WpFractionalScaleV1>,
}

impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            role: SurfaceRole::None,
            buffer: None,
            buffer_size: Size::new(0, 0),
            buffer_scale: 1,
            commit_serial: 0,
            viewport_src: None,
            viewport_dst: None,
            frame_callbacks: Vec::new(),
            pending: SurfacePending::default(),
            subsurfaces: Vec::new(),
            subsurface_parent: None,
            subsurface_pos: Point::new(0, 0),
            fractional_scales: Vec::new(),
        }
    }
}

impl SurfaceState {
    pub fn logical_size(&self) -> Size<i32, Logical> {
        if let Some((dw, dh)) = self.viewport_dst {
            return Size::new(dw.max(0), dh.max(0));
        }
        self.buffer_size
    }
}

#[derive(Debug, Clone, Default)]
pub struct SurfaceData {
    pub inner: Arc<Mutex<SurfaceState>>,
}

impl SurfaceData {
    pub fn of(surface: &WlSurface) -> Option<Self> {
        surface.data::<SurfaceData>().cloned()
    }

    pub fn logical_size(surface: &WlSurface) -> Size<i32, Logical> {
        Self::of(surface).map(|d| d.inner.lock().unwrap().logical_size()).unwrap_or_default()
    }

    pub fn set_preferred_scale(surface: &WlSurface, scale: f64) {
        if let Some(d) = Self::of(surface) {
            let scaled = (scale.max(0.1) * 120.0).round().max(1.0) as u32;
            let mut st = d.inner.lock().unwrap();
            st.fractional_scales.retain(Resource::is_alive);
            for fs in &st.fractional_scales {
                fs.preferred_scale(scaled);
            }
        }
    }
}

/// Recursively fire pending `wl_callback.done(time_msec)` on `surface` and its subsurfaces.
pub fn send_surface_frame_callbacks(surface: &WlSurface, time_msec: u32) {
    let Some(data) = SurfaceData::of(surface) else {
        return;
    };
    let (callbacks, subs) = {
        let mut st = data.inner.lock().unwrap();
        let cbs = std::mem::take(&mut st.frame_callbacks);
        let children = st.subsurfaces.clone();
        (cbs, children)
    };
    for cb in callbacks {
        if cb.is_alive() {
            cb.done(time_msec);
        }
    }
    for sub in subs {
        send_surface_frame_callbacks(&sub, time_msec);
    }
}

/// Hit-test a surface and its subsurfaces (front-to-back) in coordinates local to `surface`.
pub fn surface_hit_test(
    surface: &WlSurface,
    pt: Point<f64, Logical>,
) -> Option<(WlSurface, Point<f64, Logical>)> {
    let data = SurfaceData::of(surface)?;
    let (size, subs) = {
        let st = data.inner.lock().unwrap();
        let list: Vec<(WlSurface, Point<i32, Logical>)> = st
            .subsurfaces
            .iter()
            .filter_map(|s| {
                let sd = SurfaceData::of(s)?;
                let pos = sd.inner.lock().unwrap().subsurface_pos;
                Some((s.clone(), pos))
            })
            .collect();
        (st.logical_size(), list)
    };

    for (sub, pos) in subs.into_iter().rev() {
        let sub_pt = Point::new(pt.x - pos.x as f64, pt.y - pos.y as f64);
        if let Some(hit) = surface_hit_test(&sub, sub_pt) {
            return Some(hit);
        }
    }

    if size.w > 0 && size.h > 0 && Rectangle::from_size(size).contains_f64(pt) {
        return Some((surface.clone(), pt));
    }
    None
}

pub struct CompositorState {
    _compositor_global: GlobalId,
    _subcompositor_global: GlobalId,
    _viewporter_global: GlobalId,
    _fractional_scale_global: GlobalId,
}

impl CompositorState {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            _compositor_global: display.create_global::<GefachState, WlCompositor, ()>(6, ()),
            _subcompositor_global: display.create_global::<GefachState, WlSubcompositor, ()>(1, ()),
            _viewporter_global: display.create_global::<GefachState, WpViewporter, ()>(1, ()),
            _fractional_scale_global: display
                .create_global::<GefachState, WpFractionalScaleManagerV1, ()>(1, ()),
        }
    }
}

impl GlobalDispatch<WlCompositor, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlCompositor>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlCompositor, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlCompositor,
        request: wl_compositor::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface {
                id,
            } => {
                data_init.init(id, SurfaceData::default());
            }
            wl_compositor::Request::CreateRegion {
                id,
            } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegion, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlRegion,
        _request: wl_region::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<WlCallback, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlCallback,
        _request: wl_callback::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<WlSurface, SurfaceData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &WlSurface,
        request: wl_surface::Request,
        data: &SurfaceData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_surface::Request::Attach {
                buffer,
                x,
                y,
            } => {
                let mut st = data.inner.lock().unwrap();
                st.pending.buffer = Some(buffer);
                st.pending.buffer_offset = (x, y);
            }
            wl_surface::Request::Frame {
                callback,
            } => {
                let cb = data_init.init(callback, ());
                data.inner.lock().unwrap().pending.frame_callbacks.push(cb);
            }
            wl_surface::Request::SetBufferScale {
                scale,
            } => {
                if scale > 0 {
                    data.inner.lock().unwrap().pending.buffer_scale = Some(scale);
                }
            }
            wl_surface::Request::SetBufferTransform {
                transform,
            } => {
                if let wayland_server::WEnum::Value(t) = transform {
                    data.inner.lock().unwrap().pending.buffer_transform = Some(t);
                }
            }
            wl_surface::Request::Commit => {
                let old_buf = {
                    let mut st = data.inner.lock().unwrap();
                    let pending = std::mem::take(&mut st.pending);
                    if let Some(sc) = pending.buffer_scale {
                        st.buffer_scale = sc.max(1);
                    }
                    if let Some(vs) = pending.viewport_src {
                        st.viewport_src = vs;
                    }
                    if let Some(vd) = pending.viewport_dst {
                        st.viewport_dst = vd;
                    }
                    st.frame_callbacks.extend(pending.frame_callbacks);
                    let mut released = None;
                    if let Some(maybe_buf) = pending.buffer {
                        if st.buffer.as_ref() != maybe_buf.as_ref() {
                            released = st.buffer.take();
                        }
                        if let Some(ref b) = maybe_buf {
                            let (bw, bh) = b
                                .data::<BufferData>()
                                .map(BufferData::dimensions)
                                .unwrap_or((0, 0));
                            let sc = st.buffer_scale.max(1);
                            st.buffer_size = Size::new(bw / sc, bh / sc);
                        } else {
                            st.buffer_size = Size::new(0, 0);
                        }
                        st.buffer = maybe_buf;
                        st.commit_serial = st.commit_serial.wrapping_add(1);
                    }
                    released
                };
                if let Some(buf) = old_buf {
                    if buf.is_alive() {
                        buf.release();
                    }
                }
                state.on_surface_commit(resource);
            }
            wl_surface::Request::Destroy => {
                let parent = data.inner.lock().unwrap().subsurface_parent.take();
                if let Some(p) = parent {
                    if let Some(pd) = SurfaceData::of(&p) {
                        pd.inner.lock().unwrap().subsurfaces.retain(|s| s != resource);
                    }
                }
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<WlSubcompositor, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlSubcompositor>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlSubcompositor, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlSubcompositor,
        request: wl_subcompositor::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_subcompositor::Request::GetSubsurface {
            id,
            surface,
            parent,
        } = request
        {
            if let Some(sd) = SurfaceData::of(&surface) {
                let mut st = sd.inner.lock().unwrap();
                st.role = SurfaceRole::Subsurface;
                st.subsurface_parent = Some(parent.clone());
            }
            if let Some(pd) = SurfaceData::of(&parent) {
                let mut pst = pd.inner.lock().unwrap();
                if !pst.subsurfaces.contains(&surface) {
                    pst.subsurfaces.push(surface.clone());
                }
            }
            data_init.init(id, surface);
        }
    }
}

impl Dispatch<WlSubsurface, WlSurface> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlSubsurface,
        request: wl_subsurface::Request,
        surface: &WlSurface,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_subsurface::Request::SetPosition {
                x,
                y,
            } => {
                if let Some(sd) = SurfaceData::of(surface) {
                    sd.inner.lock().unwrap().subsurface_pos = Point::new(x, y);
                }
            }
            wl_subsurface::Request::PlaceAbove {
                sibling,
            } => {
                if let Some(parent) = SurfaceData::of(surface)
                    .and_then(|d| d.inner.lock().unwrap().subsurface_parent.clone())
                {
                    if let Some(pd) = SurfaceData::of(&parent) {
                        let mut pst = pd.inner.lock().unwrap();
                        pst.subsurfaces.retain(|s| s != surface);
                        let pos = pst
                            .subsurfaces
                            .iter()
                            .position(|s| s == &sibling)
                            .map(|i| i + 1)
                            .unwrap_or(pst.subsurfaces.len());
                        pst.subsurfaces.insert(pos, surface.clone());
                    }
                }
            }
            wl_subsurface::Request::PlaceBelow {
                sibling,
            } => {
                if let Some(parent) = SurfaceData::of(surface)
                    .and_then(|d| d.inner.lock().unwrap().subsurface_parent.clone())
                {
                    if let Some(pd) = SurfaceData::of(&parent) {
                        let mut pst = pd.inner.lock().unwrap();
                        pst.subsurfaces.retain(|s| s != surface);
                        let pos = pst.subsurfaces.iter().position(|s| s == &sibling).unwrap_or(0);
                        pst.subsurfaces.insert(pos, surface.clone());
                    }
                }
            }
            wl_subsurface::Request::Destroy => {
                if let Some(parent) = SurfaceData::of(surface)
                    .and_then(|d| d.inner.lock().unwrap().subsurface_parent.take())
                {
                    if let Some(pd) = SurfaceData::of(&parent) {
                        pd.inner.lock().unwrap().subsurfaces.retain(|s| s != surface);
                    }
                }
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<WpViewporter, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpViewporter>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpViewporter, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WpViewporter,
        request: wp_viewporter::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_viewporter::Request::GetViewport {
            id,
            surface,
        } = request
        {
            data_init.init(id, surface);
        }
    }
}

impl Dispatch<WpViewport, WlSurface> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WpViewport,
        request: wp_viewport::Request,
        surface: &WlSurface,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let Some(sd) = SurfaceData::of(surface) else {
            return;
        };
        match request {
            wp_viewport::Request::SetSource {
                x,
                y,
                width,
                height,
            } => {
                let mut st = sd.inner.lock().unwrap();
                if x < 0.0 || y < 0.0 || width < 0.0 || height < 0.0 {
                    st.pending.viewport_src = Some(None);
                } else {
                    st.pending.viewport_src = Some(Some((x, y, width, height)));
                }
            }
            wp_viewport::Request::SetDestination {
                width,
                height,
            } => {
                let mut st = sd.inner.lock().unwrap();
                if width <= 0 || height <= 0 {
                    st.pending.viewport_dst = Some(None);
                } else {
                    st.pending.viewport_dst = Some(Some((width, height)));
                }
            }
            wp_viewport::Request::Destroy => {
                let mut st = sd.inner.lock().unwrap();
                st.pending.viewport_src = Some(None);
                st.pending.viewport_dst = Some(None);
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<WpFractionalScaleManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpFractionalScaleManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpFractionalScaleManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &WpFractionalScaleManagerV1,
        request: wp_fractional_scale_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_fractional_scale_manager_v1::Request::GetFractionalScale {
            id,
            surface,
        } = request
        {
            let fs = data_init.init(id, surface.clone());
            let scale = state.primary_output_index().map(|i| state.outputs[i].scale).unwrap_or(1.0);
            if let Some(sd) = SurfaceData::of(&surface) {
                sd.inner.lock().unwrap().fractional_scales.push(fs.clone());
            }
            fs.preferred_scale((scale.max(0.1) * 120.0).round().max(1.0) as u32);
        }
    }
}

impl Dispatch<WpFractionalScaleV1, WlSurface> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &WpFractionalScaleV1,
        request: wp_fractional_scale_v1::Request,
        surface: &WlSurface,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_fractional_scale_v1::Request::Destroy = request {
            if let Some(sd) = SurfaceData::of(surface) {
                sd.inner.lock().unwrap().fractional_scales.retain(|r| r != resource);
            }
        }
    }
}
