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
//! Direct `zwlr_layer_shell_v1` implementation with `LayerMap` arrangement.
//! Sends initial configure on the FIRST `wl_surface.commit()` (required by Waybar/GTK3).

use std::sync::{Arc, Mutex};

use wayland_protocols_wlr::layer_shell::v1::server::{
    zwlr_layer_shell_v1::{self, Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_output::WlOutput;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::state::GefachState;
use crate::types::{Logical, Point, Rectangle, Size, next_serial};
use crate::wayland::compositor::{
    SurfaceData, SurfaceRole, send_surface_frame_callbacks, surface_hit_test,
};

#[derive(Debug, Clone)]
pub struct LayerSurfaceInner {
    pub wl_surface: WlSurface,
    pub layer_surface: Option<ZwlrLayerSurfaceV1>,
    pub namespace: String,
    pub layer: Layer,
    pub size: (u32, u32),
    pub anchor: Anchor,
    pub exclusive_zone: i32,
    pub margin: (i32, i32, i32, i32), // top, right, bottom, left
    pub keyboard_interactivity: KeyboardInteractivity,
    pub initial_configure_sent: bool,
    pub configured_size: (u32, u32),
}

#[derive(Debug, Clone)]
pub struct LayerSurfaceHandle {
    pub inner: Arc<Mutex<LayerSurfaceInner>>,
}

impl LayerSurfaceHandle {
    pub fn wl_surface(&self) -> WlSurface {
        self.inner.lock().unwrap().wl_surface.clone()
    }

    pub fn layer(&self) -> Layer {
        self.inner.lock().unwrap().layer
    }

    pub fn send_configure(&self, width: u32, height: u32) {
        let mut st = self.inner.lock().unwrap();
        st.configured_size = (width, height);
        st.initial_configure_sent = true;
        if let Some(ref ls) = st.layer_surface {
            if ls.is_alive() {
                ls.configure(next_serial(), width, height);
            }
        }
    }

    pub fn send_frame(&self, time_msec: u32) {
        let wl = self.wl_surface();
        send_surface_frame_callbacks(&wl, time_msec);
    }

    pub fn surface_under(
        &self,
        pt: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let wl = self.wl_surface();
        surface_hit_test(&wl, pt)
    }

    pub fn same_surface(&self, wl: &WlSurface) -> bool {
        self.inner.lock().unwrap().wl_surface == *wl
    }

    pub fn initial_configure_sent(&self) -> bool {
        self.inner.lock().unwrap().initial_configure_sent
    }
}

#[derive(Debug, Default)]
pub struct LayerMap {
    layers: Vec<(LayerSurfaceHandle, Rectangle<i32, Logical>)>,
    non_exclusive_zone: Rectangle<i32, Logical>,
}

impl LayerMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn map_layer(&mut self, handle: LayerSurfaceHandle) {
        self.layers.push((handle, Rectangle::default()));
    }

    pub fn unmap_by_surface(&mut self, wl: &WlSurface) -> bool {
        let before = self.layers.len();
        self.layers.retain(|(h, _)| !h.same_surface(wl));
        self.layers.len() != before
    }

    pub fn find_by_surface(
        &self,
        wl: &WlSurface,
    ) -> Option<(LayerSurfaceHandle, Rectangle<i32, Logical>)> {
        self.layers.iter().find(|(h, _)| h.same_surface(wl)).cloned()
    }

    pub fn layers(&self) -> impl Iterator<Item = &LayerSurfaceHandle> {
        self.layers.iter().map(|(h, _)| h)
    }

    pub fn layers_on(&self, target: Layer) -> Vec<(LayerSurfaceHandle, Rectangle<i32, Logical>)> {
        self.layers.iter().filter(|(h, _)| h.layer() == target).cloned().collect()
    }

    pub fn layer_under(
        &self,
        target: Layer,
        local_pt: Point<f64, Logical>,
    ) -> Option<(LayerSurfaceHandle, Rectangle<i32, Logical>)> {
        for (h, geo) in self.layers.iter().rev() {
            if h.layer() == target && geo.contains_f64(local_pt) {
                return Some((h.clone(), *geo));
            }
        }
        None
    }

    pub fn non_exclusive_zone(&self) -> Rectangle<i32, Logical> {
        self.non_exclusive_zone
    }

    pub fn arrange(&mut self, output_size: Size<i32, Logical>) {
        let mut left = 0i32;
        let mut top = 0i32;
        let mut right = output_size.w.max(1);
        let mut bottom = output_size.h.max(1);

        for (handle, geo) in &mut self.layers {
            let st = handle.inner.lock().unwrap();
            let (mut req_w, mut req_h) = (st.size.0 as i32, st.size.1 as i32);
            let anchor = st.anchor;
            let (mt, mr, mb, ml) = st.margin;
            let excl = st.exclusive_zone;
            let surf_sz = SurfaceData::logical_size(&st.wl_surface);
            drop(st);

            let area_w = (right - left).max(1);
            let area_h = (bottom - top).max(1);

            let h_both = anchor.contains(Anchor::Left | Anchor::Right);
            let v_both = anchor.contains(Anchor::Top | Anchor::Bottom);

            if req_w == 0 && h_both {
                req_w = (area_w - ml - mr).max(1);
            } else if req_w == 0 {
                req_w = surf_sz.w.max(0);
            }
            if req_h == 0 && v_both {
                req_h = (area_h - mt - mb).max(1);
            } else if req_h == 0 {
                req_h = surf_sz.h.max(0);
            }

            let x = if anchor.contains(Anchor::Left) {
                left + ml
            } else if anchor.contains(Anchor::Right) {
                right - mr - req_w
            } else {
                left + (area_w - req_w) / 2
            };

            let y = if anchor.contains(Anchor::Top) {
                top + mt
            } else if anchor.contains(Anchor::Bottom) {
                bottom - mb - req_h
            } else {
                top + (area_h - req_h) / 2
            };

            *geo = Rectangle::new(Point::new(x, y), Size::new(req_w.max(0), req_h.max(0)));

            if excl > 0 {
                if anchor.contains(Anchor::Top) && !anchor.contains(Anchor::Bottom) {
                    top = (top + mt + excl).min(bottom - 1);
                } else if anchor.contains(Anchor::Bottom) && !anchor.contains(Anchor::Top) {
                    bottom = (bottom - mb - excl).max(top + 1);
                } else if anchor.contains(Anchor::Left) && !anchor.contains(Anchor::Right) {
                    left = (left + ml + excl).min(right - 1);
                } else if anchor.contains(Anchor::Right) && !anchor.contains(Anchor::Left) {
                    right = (right - mr - excl).max(left + 1);
                }
            }
        }

        self.non_exclusive_zone = Rectangle::new(
            Point::new(left, top),
            Size::new((right - left).max(1), (bottom - top).max(1)),
        );
    }
}

pub struct LayerShellState {
    _global: GlobalId,
}

impl LayerShellState {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            _global: display.create_global::<GefachState, ZwlrLayerShellV1, ()>(4, ()),
        }
    }
}

impl GlobalDispatch<ZwlrLayerShellV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrLayerShellV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrLayerShellV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwlrLayerShellV1,
        request: zwlr_layer_shell_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_layer_shell_v1::Request::GetLayerSurface {
            id,
            surface,
            output,
            layer,
            namespace,
        } = request
        {
            let layer_val = match layer {
                WEnum::Value(l) => l,
                WEnum::Unknown(_) => Layer::Top,
            };
            if let Some(sd) = SurfaceData::of(&surface) {
                sd.inner.lock().unwrap().role = SurfaceRole::LayerSurface;
            }
            let handle = LayerSurfaceHandle {
                inner: Arc::new(Mutex::new(LayerSurfaceInner {
                    wl_surface: surface,
                    layer_surface: None,
                    namespace,
                    layer: layer_val,
                    size: (0, 0),
                    anchor: Anchor::empty(),
                    exclusive_zone: 0,
                    margin: (0, 0, 0, 0),
                    keyboard_interactivity: KeyboardInteractivity::None,
                    initial_configure_sent: false,
                    configured_size: (0, 0),
                })),
            };
            let ls_res = data_init.init(id, handle.clone());
            handle.inner.lock().unwrap().layer_surface = Some(ls_res);
            // Do NOT send configure yet — wait for first wl_surface.commit() (Waybar/GTK3 requirement).
            state.add_layer_surface(handle, output);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, LayerSurfaceHandle> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwlrLayerSurfaceV1,
        request: zwlr_layer_surface_v1::Request,
        data: &LayerSurfaceHandle,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_layer_surface_v1::Request::SetSize {
                width,
                height,
            } => {
                data.inner.lock().unwrap().size = (width, height);
            }
            zwlr_layer_surface_v1::Request::SetAnchor {
                anchor,
            } => {
                if let WEnum::Value(a) = anchor {
                    data.inner.lock().unwrap().anchor = a;
                }
            }
            zwlr_layer_surface_v1::Request::SetExclusiveZone {
                zone,
            } => {
                data.inner.lock().unwrap().exclusive_zone = zone;
            }
            zwlr_layer_surface_v1::Request::SetMargin {
                top,
                right,
                bottom,
                left,
            } => {
                data.inner.lock().unwrap().margin = (top, right, bottom, left);
            }
            zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                keyboard_interactivity,
            } => {
                if let WEnum::Value(ki) = keyboard_interactivity {
                    data.inner.lock().unwrap().keyboard_interactivity = ki;
                }
            }
            zwlr_layer_surface_v1::Request::SetLayer {
                layer,
            } => {
                if let WEnum::Value(l) = layer {
                    data.inner.lock().unwrap().layer = l;
                }
            }
            zwlr_layer_surface_v1::Request::AckConfigure {
                ..
            } => {}
            zwlr_layer_surface_v1::Request::Destroy => {
                let wl = data.wl_surface();
                for out in &mut state.outputs {
                    out.layer_map.unmap_by_surface(&wl);
                    out.layer_map.arrange(out.logical_geometry().size);
                }
                state.refresh_outputs_and_notify();
            }
            _ => {}
        }
    }
}

pub fn layer_surface_wl_output(output: Option<&WlOutput>) -> Option<WlOutput> {
    output.cloned()
}
