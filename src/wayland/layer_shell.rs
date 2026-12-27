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
    pub pending_keyboard_interactivity: KeyboardInteractivity,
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

    pub fn keyboard_interactivity(&self) -> KeyboardInteractivity {
        self.inner.lock().unwrap().keyboard_interactivity
    }

    pub fn apply_pending(&self) {
        let mut st = self.inner.lock().unwrap();
        st.keyboard_interactivity = st.pending_keyboard_interactivity;
    }

    pub fn is_alive(&self) -> bool {
        let st = self.inner.lock().unwrap();
        st.wl_surface.is_alive() && st.layer_surface.as_ref().is_some_and(Resource::is_alive)
    }

    pub fn is_mapped(&self) -> bool {
        let wl = {
            let st = self.inner.lock().unwrap();
            if !st.wl_surface.is_alive()
                || !st.layer_surface.as_ref().is_some_and(Resource::is_alive)
            {
                return false;
            }
            st.wl_surface.clone()
        };
        // The shm buffer is released after the GLES upload, but the layer stays
        // mapped. A null commit clears `buffer_px`.
        SurfaceData::of(&wl).is_some_and(|sd| {
            let st = sd.inner.lock().unwrap();
            (st.buffer_px.0 > 0 && st.buffer_px.1 > 0)
                || st.buffer.as_ref().is_some_and(Resource::is_alive)
        })
    }

    pub fn has_exclusive_keyboard(&self) -> bool {
        matches!(self.layer(), Layer::Overlay | Layer::Top)
            && self.keyboard_interactivity() == KeyboardInteractivity::Exclusive
            && self.is_mapped()
    }

    pub fn accepts_keyboard_on_demand(&self) -> bool {
        self.is_mapped()
            && (self.keyboard_interactivity() == KeyboardInteractivity::OnDemand
                || (self.keyboard_interactivity() == KeyboardInteractivity::Exclusive
                    && matches!(self.layer(), Layer::Bottom | Layer::Background)))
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

    pub fn configured_size(&self) -> (u32, u32) {
        self.inner.lock().unwrap().configured_size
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

    pub fn prune_dead(&mut self) -> bool {
        let before = self.layers.len();
        self.layers.retain(|(h, _)| h.is_alive());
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
            let (req_w, req_h) = (st.size.0 as i32, st.size.1 as i32);
            let anchor = st.anchor;
            let (mt, mr, mb, ml) = st.margin;
            let excl = st.exclusive_zone;
            let surf_sz = SurfaceData::logical_size(&st.wl_surface);
            drop(st);

            let (geo_rect, next_zone) = compute_layer_geometry(
                output_size,
                (left, top, right, bottom),
                (req_w, req_h),
                anchor,
                (mt, mr, mb, ml),
                excl,
                surf_sz,
            );
            *geo = geo_rect;
            (left, top, right, bottom) = next_zone;
        }

        self.non_exclusive_zone = Rectangle::new(
            Point::new(left, top),
            Size::new((right - left).max(1), (bottom - top).max(1)),
        );
    }
}

fn compute_layer_geometry(
    output_size: Size<i32, Logical>,
    zone: (i32, i32, i32, i32),
    requested_size: (i32, i32),
    anchor: Anchor,
    margin: (i32, i32, i32, i32),
    excl: i32,
    surf_sz: Size<i32, Logical>,
) -> (Rectangle<i32, Logical>, (i32, i32, i32, i32)) {
    let (mut left, mut top, mut right, mut bottom) = zone;
    let (mut req_w, mut req_h) = requested_size;
    let (mt, mr, mb, ml) = margin;

    let (bounds_l, bounds_t, bounds_r, bounds_b) = if excl == -1 {
        (0, 0, output_size.w.max(1), output_size.h.max(1))
    } else {
        (left, top, right, bottom)
    };
    let area_w = (bounds_r - bounds_l).max(1);
    let area_h = (bounds_b - bounds_t).max(1);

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
        bounds_l + ml
    } else if anchor.contains(Anchor::Right) {
        bounds_r - mr - req_w
    } else {
        bounds_l + (area_w - req_w) / 2
    };

    let y = if anchor.contains(Anchor::Top) {
        bounds_t + mt
    } else if anchor.contains(Anchor::Bottom) {
        bounds_b - mb - req_h
    } else {
        bounds_t + (area_h - req_h) / 2
    };

    let geo = Rectangle::new(Point::new(x, y), Size::new(req_w.max(0), req_h.max(0)));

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

    (geo, (left, top, right, bottom))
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

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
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
                    pending_keyboard_interactivity: KeyboardInteractivity::None,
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
                    data.inner.lock().unwrap().pending_keyboard_interactivity = ki;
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
                state.on_layer_surface_removed(&wl);
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        _resource: &ZwlrLayerSurfaceV1,
        data: &LayerSurfaceHandle,
    ) {
        // The resource's user data holds this handle, and the handle held the
        // resource. Drop that clone or the surface and its shm pool never unmap.
        data.inner.lock().unwrap().layer_surface = None;
        let wl = data.wl_surface();
        state.on_layer_surface_removed(&wl);
    }
}

pub fn layer_surface_wl_output(output: Option<&WlOutput>) -> Option<WlOutput> {
    output.cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_map_exclusive_zone_minus_one_ignores_panel_zone() {
        let out_size = Size::new(2560, 1440);
        let initial_zone = (0, 0, out_size.w, out_size.h);

        // Top panel reserving 32px.
        let (panel_geo, zone_after_panel) = compute_layer_geometry(
            out_size,
            initial_zone,
            (0, 32),
            Anchor::Top | Anchor::Left | Anchor::Right,
            (0, 0, 0, 0),
            32,
            Size::new(0, 0),
        );
        assert_eq!(panel_geo, Rectangle::new(Point::new(0, 0), Size::new(2560, 32)));
        assert_eq!(zone_after_panel, (0, 32, 2560, 1440));

        // Fullscreen overlay (e.g. slurp) with exclusive_zone == -1 must cover full output.
        let (overlay_geo, zone_after_overlay) = compute_layer_geometry(
            out_size,
            zone_after_panel,
            (0, 0),
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            (0, 0, 0, 0),
            -1,
            Size::new(0, 0),
        );
        assert_eq!(overlay_geo, Rectangle::new(Point::new(0, 0), Size::new(2560, 1440)));
        assert_eq!(zone_after_overlay, zone_after_panel);

        // Normal surface with exclusive_zone == 0 still respects the panel zone.
        let (normal_geo, _) = compute_layer_geometry(
            out_size,
            zone_after_panel,
            (0, 0),
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            (0, 0, 0, 0),
            0,
            Size::new(0, 0),
        );
        assert_eq!(normal_geo, Rectangle::new(Point::new(0, 32), Size::new(2560, 1408)));
    }
}
