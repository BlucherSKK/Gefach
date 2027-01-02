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
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
};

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
    /// `wl_data_device.start_drag` icon. The role stays for the lifetime of the surface.
    DragIcon,
    /// `xwayland_shell_v1` surface owned by the Xwayland process.
    Xwayland,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionOp {
    Add(Rectangle<i32, Logical>),
    Subtract(Rectangle<i32, Logical>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegionState {
    pub ops: Vec<RegionOp>,
}

impl RegionState {
    pub fn contains(&self, pt: Point<f64, Logical>) -> bool {
        let mut inside = false;
        for op in &self.ops {
            match op {
                RegionOp::Add(r) if r.contains_f64(pt) => inside = true,
                RegionOp::Subtract(r) if r.contains_f64(pt) => inside = false,
                _ => {}
            }
        }
        inside
    }
}

#[derive(Debug, Clone, Default)]
pub struct RegionData {
    pub inner: Arc<Mutex<RegionState>>,
}

impl RegionData {
    pub fn snapshot(&self) -> RegionState {
        self.inner.lock().unwrap().clone()
    }
}

#[derive(Debug, Default)]
pub struct SurfacePending {
    pub buffer: Option<Option<WlBuffer>>,
    /// Delta of the new buffer's top-left relative to the current one. `None` if this
    /// commit did not send `wl_surface.attach` x/y or `wl_surface.offset`.
    pub buffer_offset: Option<(i32, i32)>,
    pub buffer_scale: Option<i32>,
    pub buffer_transform: Option<wayland_server::protocol::wl_output::Transform>,
    pub frame_callbacks: Vec<WlCallback>,
    pub viewport_src: Option<Option<(f64, f64, f64, f64)>>,
    pub viewport_dst: Option<Option<(i32, i32)>>,
    pub input_region: Option<Option<RegionState>>,
    /// `wp_alpha_modifier_v1` multiplier, applied on commit. `u32::MAX` is opaque.
    pub alpha_multiplier: Option<u32>,
    /// `wp_tearing_control_v1` async hint, applied on commit.
    pub tearing_async: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum SubsurfaceOrderOp {
    Above {
        child: Weak<WlSurface>,
        sibling: Weak<WlSurface>,
    },
    Below {
        child: Weak<WlSurface>,
        sibling: Weak<WlSurface>,
    },
}

#[derive(Debug)]
pub struct SurfaceState {
    pub role: SurfaceRole,
    pub buffer: Option<WlBuffer>,
    pub buffer_size: Size<i32, Logical>,
    /// Accumulated buffer top-left relative to the surface origin. Drag icons are drawn
    /// so this point sits on the pointer: clients send the hotspot as a negative delta.
    pub buffer_origin: (i32, i32),
    pub buffer_scale: i32,
    /// Pixel size of the attached buffer. Kept after the shm buffer is released
    /// so a cached texture can still honor `wp_viewport` source rectangles.
    pub buffer_px: (i32, i32),
    pub buffer_transform: wayland_server::protocol::wl_output::Transform,
    pub commit_serial: u64,
    pub viewport_src: Option<(f64, f64, f64, f64)>,
    pub viewport_dst: Option<(i32, i32)>,
    pub input_region: Option<RegionState>,
    pub frame_callbacks: Vec<WlCallback>,
    pub pending: SurfacePending,
    pub subsurfaces: Vec<WlSurface>,
    /// Leading entries in `subsurfaces` stacked below `self`.
    pub subsurfaces_below_count: usize,
    pub subsurface_parent: Option<Weak<WlSurface>>,
    pub subsurface_pos: Point<i32, Logical>,
    /// Double-buffered `wl_subsurface.set_position`, applied on parent commit.
    pub pending_subsurface_pos: Option<Point<i32, Logical>>,
    /// Wayland subsurfaces start synchronized; `set_desync` clears this.
    pub subsurface_sync: bool,
    /// Committed state cached while effectively synchronized.
    pub cached: Option<SurfacePending>,
    /// Double-buffered `place_above`/`place_below` operations, applied on parent commit.
    pub pending_subsurface_order: Vec<SubsurfaceOrderOp>,
    pub fractional_scales: Vec<Weak<WpFractionalScaleV1>>,
    pub last_preferred_scale: Option<u32>,
    /// Premultiplied opacity from `wp_alpha_modifier_v1`. 1.0 is unchanged.
    pub alpha: f32,
    /// Fullscreen client asked to present without waiting for vblank.
    pub tearing_async: bool,
    /// The current shm buffer was already `release`d after the GLES upload.
    /// A second release is a protocol error.
    pub shm_released: bool,
    /// Last attached buffer had no alpha. Kept after the shm buffer is released
    /// so a fullscreen surface can still occlude what is behind it.
    pub buffer_opaque: bool,
}

impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            role: SurfaceRole::None,
            buffer: None,
            buffer_size: Size::new(0, 0),
            buffer_origin: (0, 0),
            buffer_scale: 1,
            buffer_px: (0, 0),
            buffer_transform: wayland_server::protocol::wl_output::Transform::Normal,
            commit_serial: 0,
            viewport_src: None,
            viewport_dst: None,
            input_region: None,
            frame_callbacks: Vec::new(),
            pending: SurfacePending::default(),
            subsurfaces: Vec::new(),
            subsurfaces_below_count: 0,
            subsurface_parent: None,
            subsurface_pos: Point::new(0, 0),
            pending_subsurface_pos: None,
            subsurface_sync: false,
            cached: None,
            pending_subsurface_order: Vec::new(),
            fractional_scales: Vec::new(),
            last_preferred_scale: None,
            alpha: 1.0,
            tearing_async: false,
            shm_released: false,
            buffer_opaque: false,
        }
    }
}

fn oriented_buffer_size(
    bw: i32,
    bh: i32,
    scale: i32,
    transform: wayland_server::protocol::wl_output::Transform,
) -> Size<i32, Logical> {
    use wayland_server::protocol::wl_output::Transform;
    let (w, h) = match transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => (bh, bw),
        _ => (bw, bh),
    };
    let sc = scale.max(1);
    Size::new(w / sc, h / sc)
}

fn buffer_is_opaque(buf: &WlBuffer) -> bool {
    use wayland_server::protocol::wl_shm::Format as ShmFormat;
    match buf.data::<BufferData>() {
        Some(BufferData::Shm(spec)) => {
            matches!(spec.format, ShmFormat::Xrgb8888 | ShmFormat::Xbgr8888)
        }
        Some(BufferData::SinglePixel {
            a,
            ..
        }) => *a == u32::MAX,
        Some(BufferData::Dmabuf(d)) => {
            d.format == crate::types::Fourcc::XRGB8888.0
                || d.format == crate::types::Fourcc::XBGR8888.0
        }
        None => false,
    }
}

impl SurfaceState {
    pub fn logical_size(&self) -> Size<i32, Logical> {
        if self.buffer_px.0 <= 0 || self.buffer_px.1 <= 0 {
            return Size::new(0, 0);
        }
        if let Some((dw, dh)) = self.viewport_dst {
            return Size::new(dw.max(0), dh.max(0));
        }
        if let Some((_, _, sw, sh)) = self.viewport_src {
            return Size::new(sw.round().max(0.0) as i32, sh.round().max(0.0) as i32);
        }
        self.buffer_size
    }
}

pub fn is_effectively_synchronized(surface: &WlSurface) -> bool {
    let mut cur = surface.clone();
    for _ in 0..32 {
        let Some(sd) = SurfaceData::of(&cur) else {
            return false;
        };
        let (is_sub, sync, parent) = {
            let st = sd.inner.lock().unwrap();
            (st.role == SurfaceRole::Subsurface, st.subsurface_sync, st.subsurface_parent.clone())
        };
        if !is_sub {
            return false;
        }
        if sync {
            return true;
        }
        let Some(p) = parent.and_then(|w| w.upgrade().ok()) else {
            return false;
        };
        cur = p;
    }
    false
}

fn merge_pending(dst: &mut SurfacePending, src: SurfacePending) -> Option<WlBuffer> {
    let mut superseded = None;
    if let Some(new_buf) = src.buffer {
        if let Some(Some(old_buf)) = dst.buffer.take() {
            if new_buf.as_ref() != Some(&old_buf) {
                superseded = Some(old_buf);
            }
        }
        dst.buffer = Some(new_buf);
    }
    if let Some((dx, dy)) = src.buffer_offset {
        dst.buffer_offset = Some(match dst.buffer_offset {
            Some((ox, oy)) => (ox.wrapping_add(dx), oy.wrapping_add(dy)),
            None => (dx, dy),
        });
    }
    if let Some(sc) = src.buffer_scale {
        dst.buffer_scale = Some(sc);
    }
    if let Some(tf) = src.buffer_transform {
        dst.buffer_transform = Some(tf);
    }
    dst.frame_callbacks.extend(src.frame_callbacks);
    if let Some(vs) = src.viewport_src {
        dst.viewport_src = Some(vs);
    }
    if let Some(vd) = src.viewport_dst {
        dst.viewport_dst = Some(vd);
    }
    if let Some(ir) = src.input_region {
        dst.input_region = Some(ir);
    }
    if let Some(mul) = src.alpha_multiplier {
        dst.alpha_multiplier = Some(mul);
    }
    if let Some(tear) = src.tearing_async {
        dst.tearing_async = Some(tear);
    }
    superseded
}

fn apply_pending_to_state(
    st: &mut SurfaceState,
    pending: SurfacePending,
) -> (Option<WlBuffer>, bool) {
    let scale_changed = pending.buffer_scale.is_some();
    let transform_changed = pending.buffer_transform.is_some();
    if let Some(sc) = pending.buffer_scale {
        st.buffer_scale = sc.max(1);
    }
    if let Some(tf) = pending.buffer_transform {
        st.buffer_transform = tf;
    }
    if let Some(vs) = pending.viewport_src {
        st.viewport_src = vs;
    }
    if let Some(vd) = pending.viewport_dst {
        st.viewport_dst = vd;
    }
    if let Some(ir) = pending.input_region {
        st.input_region = ir;
    }
    if let Some(mul) = pending.alpha_multiplier {
        st.alpha = (mul as f32) / (u32::MAX as f32);
    }
    if let Some(tear) = pending.tearing_async {
        st.tearing_async = tear;
    }
    let queued_frame = !pending.frame_callbacks.is_empty();
    st.frame_callbacks.extend(pending.frame_callbacks);
    if let Some((dx, dy)) = pending.buffer_offset {
        st.buffer_origin.0 = st.buffer_origin.0.wrapping_add(dx);
        st.buffer_origin.1 = st.buffer_origin.1.wrapping_add(dy);
    }
    let mut released = None;
    if let Some(maybe_buf) = pending.buffer {
        if st.buffer.as_ref() != maybe_buf.as_ref() && !st.shm_released {
            released = st.buffer.take();
        }
        st.shm_released = false;
        if let Some(ref b) = maybe_buf {
            let (bw, bh) = b.data::<BufferData>().map(BufferData::dimensions).unwrap_or((0, 0));
            st.buffer_px = (bw, bh);
            st.buffer_size = oriented_buffer_size(bw, bh, st.buffer_scale, st.buffer_transform);
            st.buffer_opaque = buffer_is_opaque(b);
        } else {
            st.buffer_px = (0, 0);
            st.buffer_size = Size::new(0, 0);
            st.buffer_opaque = false;
        }
        st.buffer = maybe_buf;
        st.commit_serial = st.commit_serial.wrapping_add(1);
    } else if scale_changed || transform_changed {
        let (bw, bh) = if st.buffer_px.0 > 0 && st.buffer_px.1 > 0 {
            st.buffer_px
        } else if let Some(ref b) = st.buffer {
            b.data::<BufferData>().map(BufferData::dimensions).unwrap_or((0, 0))
        } else {
            (0, 0)
        };
        if bw > 0 && bh > 0 {
            st.buffer_px = (bw, bh);
            st.buffer_size = oriented_buffer_size(bw, bh, st.buffer_scale, st.buffer_transform);
        }
    }
    (released, queued_frame)
}

fn remove_subsurface_child(pst: &mut SurfaceState, child: &WlSurface) {
    let mut i = 0;
    while i < pst.subsurfaces.len() {
        if &pst.subsurfaces[i] == child {
            pst.subsurfaces.remove(i);
            if i < pst.subsurfaces_below_count {
                pst.subsurfaces_below_count -= 1;
            }
        } else {
            i += 1;
        }
    }
}

fn apply_subsurface_order_ops(parent: &WlSurface, pst: &mut SurfaceState) {
    let ops = std::mem::take(&mut pst.pending_subsurface_order);
    for op in ops {
        let (is_above, child_w, sibling_w) = match op {
            SubsurfaceOrderOp::Above {
                child,
                sibling,
            } => (true, child, sibling),
            SubsurfaceOrderOp::Below {
                child,
                sibling,
            } => (false, child, sibling),
        };
        let (Ok(child), Ok(sibling)) = (child_w.upgrade(), sibling_w.upgrade()) else {
            continue;
        };
        if !child.is_alive() || !sibling.is_alive() || child == sibling {
            continue;
        }
        if !pst.subsurfaces.contains(&child) {
            continue;
        }
        remove_subsurface_child(pst, &child);
        if sibling == *parent {
            let idx = pst.subsurfaces_below_count.min(pst.subsurfaces.len());
            pst.subsurfaces.insert(idx, child);
            if !is_above {
                pst.subsurfaces_below_count = idx + 1;
            }
        } else if let Some(sib_pos) = pst.subsurfaces.iter().position(|s| s == &sibling) {
            let insert_at = if is_above {
                sib_pos + 1
            } else {
                sib_pos
            };
            pst.subsurfaces.insert(insert_at, child);
            if sib_pos < pst.subsurfaces_below_count {
                pst.subsurfaces_below_count += 1;
            }
        } else {
            pst.subsurfaces.push(child);
        }
    }
}

fn apply_committed_subsurfaces(state: &mut GefachState, parent: &WlSurface, depth: u8) {
    if depth >= 32 {
        return;
    }
    let Some(pd) = SurfaceData::of(parent) else {
        return;
    };
    let children = {
        let mut pst = pd.inner.lock().unwrap();
        apply_subsurface_order_ops(parent, &mut pst);
        pst.subsurfaces.clone()
    };
    for child in children {
        let Some(cd) = SurfaceData::of(&child) else {
            continue;
        };
        let (applied, should_recurse) = {
            let mut cst = cd.inner.lock().unwrap();
            if let Some(pos) = cst.pending_subsurface_pos.take() {
                cst.subsurface_pos = pos;
            }
            if cst.subsurface_sync || cst.cached.is_some() {
                if let Some(cached) = cst.cached.take() {
                    let res = apply_pending_to_state(&mut cst, cached);
                    (Some(res), true)
                } else {
                    (None, cst.subsurface_sync)
                }
            } else {
                (None, false)
            }
        };
        if let Some((old_buf, queued_frame)) = applied {
            if let Some(buf) = old_buf {
                if buf.is_alive() {
                    buf.release();
                }
            }
            if queued_frame {
                state.note_frame_callback(&child);
            }
            crate::protocols::drm_ext::wait_acquire(state, &child);
        }
        if should_recurse {
            apply_committed_subsurfaces(state, &child, depth + 1);
        }
    }
}

fn flush_desynced_subtree(state: &mut GefachState, surface: &WlSurface, depth: u8) {
    if depth >= 32 {
        return;
    }
    let Some(sd) = SurfaceData::of(surface) else {
        return;
    };
    let (applied, children) = {
        let mut st = sd.inner.lock().unwrap();
        let applied = st.cached.take().map(|cached| apply_pending_to_state(&mut st, cached));
        (applied, st.subsurfaces.clone())
    };
    if let Some((old_buf, queued_frame)) = applied {
        if let Some(buf) = old_buf {
            if buf.is_alive() {
                buf.release();
            }
        }
        if queued_frame {
            state.note_frame_callback(surface);
        }
        crate::protocols::drm_ext::wait_acquire(state, surface);
        apply_committed_subsurfaces(state, surface, depth + 1);
        state.mark_all_outputs_dirty();
    }
    for child in children {
        let desynced =
            SurfaceData::of(&child).is_some_and(|cd| !cd.inner.lock().unwrap().subsurface_sync);
        if desynced {
            flush_desynced_subtree(state, &child, depth + 1);
        }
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
            st.fractional_scales.retain(Weak::is_alive);
            if st.last_preferred_scale == Some(scaled) {
                return;
            }
            st.last_preferred_scale = Some(scaled);
            for fs in &st.fractional_scales {
                if let Ok(fs) = fs.upgrade() {
                    fs.preferred_scale(scaled);
                }
            }
        }
    }

    /// `wl_buffer.release` after the GLES upload has copied an shm buffer.
    /// Mako keeps two buffers and marks each busy until this event. Releasing
    /// only when a different buffer is attached leaves both busy, so the frame
    /// that would hide the toast is never committed.
    pub fn release_copied_shm(surface: &WlSurface) {
        let Some(data) = Self::of(surface) else {
            return;
        };
        let buf = {
            let mut st = data.inner.lock().unwrap();
            if st.shm_released {
                return;
            }
            let Some(buf) = st.buffer.take() else {
                return;
            };
            st.shm_released = true;
            buf
        };
        if buf.is_alive() {
            buf.release();
        }
    }

    /// The shm pool was released after the GLES upload. The only copy of the
    /// pixels is the cached texture, so dropping that texture blanks the window
    /// until the client commits again.
    pub fn pixels_live_only_in_texture(surface: &WlSurface) -> bool {
        let Some(data) = Self::of(surface) else {
            return false;
        };
        let st = data.inner.lock().unwrap();
        st.shm_released && st.buffer.is_none()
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
    let (self_hit, below, above) = {
        let st = data.inner.lock().unwrap();
        let size = st.logical_size();
        let hit = size.w > 0
            && size.h > 0
            && Rectangle::from_size(size).contains_f64(pt)
            && st.input_region.as_ref().is_none_or(|r| r.contains(pt));
        if st.subsurfaces.is_empty() {
            return hit.then(|| (surface.clone(), pt));
        }
        let below_count = st.subsurfaces_below_count.min(st.subsurfaces.len());
        let mut below = Vec::with_capacity(below_count);
        let mut above = Vec::with_capacity(st.subsurfaces.len() - below_count);
        for (idx, s) in st.subsurfaces.iter().enumerate() {
            let Some(sd) = SurfaceData::of(s) else {
                continue;
            };
            let pos = sd.inner.lock().unwrap().subsurface_pos;
            if idx < below_count {
                below.push((s.clone(), pos));
            } else {
                above.push((s.clone(), pos));
            }
        }
        (hit, below, above)
    };

    for (sub, pos) in above.into_iter().rev() {
        let sub_pt = Point::new(pt.x - pos.x as f64, pt.y - pos.y as f64);
        if let Some(hit) = surface_hit_test(&sub, sub_pt) {
            return Some(hit);
        }
    }

    if self_hit {
        return Some((surface.clone(), pt));
    }

    for (sub, pos) in below.into_iter().rev() {
        let sub_pt = Point::new(pt.x - pos.x as f64, pt.y - pos.y as f64);
        if let Some(hit) = surface_hit_test(&sub, sub_pt) {
            return Some(hit);
        }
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
                data_init.init(id, RegionData::default());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegion, RegionData> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlRegion,
        request: wl_region::Request,
        data: &RegionData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_region::Request::Add {
                x,
                y,
                width,
                height,
            } => {
                if width > 0 && height > 0 {
                    data.inner.lock().unwrap().ops.push(RegionOp::Add(Rectangle::new(
                        Point::new(x, y),
                        Size::new(width, height),
                    )));
                }
            }
            wl_region::Request::Subtract {
                x,
                y,
                width,
                height,
            } => {
                if width > 0 && height > 0 {
                    data.inner.lock().unwrap().ops.push(RegionOp::Subtract(Rectangle::new(
                        Point::new(x, y),
                        Size::new(width, height),
                    )));
                }
            }
            wl_region::Request::Destroy => {}
            _ => {}
        }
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
                if resource.version() >= 5 {
                    if x != 0 || y != 0 {
                        resource.post_error(
                            wl_surface::Error::InvalidOffset,
                            "non-zero attach offset requires wl_surface.offset",
                        );
                    }
                } else {
                    st.pending.buffer_offset = Some((x, y));
                }
            }
            wl_surface::Request::Offset {
                x,
                y,
            } => {
                data.inner.lock().unwrap().pending.buffer_offset = Some((x, y));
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
            wl_surface::Request::SetInputRegion {
                region,
            } => {
                // Snapshot immediately because clients (e.g. Firefox/GTK3) often destroy
                // the wl_region right after set_input_region and before wl_surface.commit.
                let snapshot = region
                    .map(|r| r.data::<RegionData>().map(RegionData::snapshot).unwrap_or_default());
                data.inner.lock().unwrap().pending.input_region = Some(snapshot);
            }
            wl_surface::Request::Commit => {
                if is_effectively_synchronized(resource) {
                    let superseded = {
                        let mut st = data.inner.lock().unwrap();
                        let pending = std::mem::take(&mut st.pending);
                        if let Some(ref mut cached) = st.cached {
                            merge_pending(cached, pending)
                        } else {
                            st.cached = Some(pending);
                            None
                        }
                    };
                    if let Some(buf) = superseded {
                        if buf.is_alive() {
                            buf.release();
                        }
                    }
                    return;
                }
                let is_unmapping = {
                    let st = data.inner.lock().unwrap();
                    let pending_null = matches!(st.pending.buffer, Some(None));
                    let cached_null = st.pending.buffer.is_none()
                        && st.cached.as_ref().is_some_and(|c| matches!(c.buffer, Some(None)));
                    st.buffer_px.0 > 0 && st.buffer_px.1 > 0 && (pending_null || cached_null)
                };
                if is_unmapping {
                    state.capture_closing_burn_for_surface(resource);
                }
                let (superseded, old_buf, queued_frame) = {
                    let mut st = data.inner.lock().unwrap();
                    let pending = std::mem::take(&mut st.pending);
                    let (superseded, combined) = if let Some(mut cached) = st.cached.take() {
                        let sup = merge_pending(&mut cached, pending);
                        (sup, cached)
                    } else {
                        (None, pending)
                    };
                    let (released, queued) = apply_pending_to_state(&mut st, combined);
                    (superseded, released, queued)
                };
                if let Some(buf) = superseded {
                    if buf.is_alive() {
                        buf.release();
                    }
                }
                if let Some(buf) = old_buf {
                    if buf.is_alive() {
                        buf.release();
                    }
                }
                if queued_frame {
                    state.note_frame_callback(resource);
                }
                apply_committed_subsurfaces(state, resource, 0);
                state.on_surface_commit(resource);
                crate::protocols::drm_ext::wait_acquire(state, resource);
            }
            wl_surface::Request::Destroy => {
                state.capture_closing_burn_for_surface(resource);
                let parent = {
                    let mut st = data.inner.lock().unwrap();
                    st.buffer = None;
                    st.pending.buffer = None;
                    st.cached = None;
                    st.pending_subsurface_order.clear();
                    st.pending_subsurface_pos = None;
                    st.subsurface_sync = false;
                    st.subsurface_parent.take().and_then(|w| w.upgrade().ok())
                };
                if let Some(p) = parent {
                    if let Some(pd) = SurfaceData::of(&p) {
                        remove_subsurface_child(&mut pd.inner.lock().unwrap(), resource);
                    }
                }
                crate::xwayland::on_destroy(state, resource);
                state.on_pointer_surface_destroyed(resource);
                state.on_layer_surface_removed(resource);
                state.mark_all_outputs_dirty();
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &WlSurface,
        data: &SurfaceData,
    ) {
        // Client disconnect does not send `wl_surface.destroy`. Drop the
        // buffer here so its shm pool is unmapped with the client. A layer
        // role is also taken off the output.
        state.capture_closing_burn_for_surface(resource);
        let is_layer = {
            let mut st = data.inner.lock().unwrap();
            st.buffer = None;
            st.pending.buffer = None;
            st.cached = None;
            st.pending_subsurface_order.clear();
            st.pending_subsurface_pos = None;
            st.subsurface_sync = false;
            st.subsurfaces.clear();
            st.subsurfaces_below_count = 0;
            matches!(st.role, SurfaceRole::LayerSurface)
        };
        state.on_pointer_surface_destroyed(resource);
        if is_layer {
            state.on_layer_surface_removed(resource);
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
                st.subsurface_parent = Some(parent.downgrade());
                st.subsurface_sync = true;
                st.pending_subsurface_pos = None;
                st.cached = None;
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
        state: &mut Self,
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
                    sd.inner.lock().unwrap().pending_subsurface_pos = Some(Point::new(x, y));
                }
            }
            wl_subsurface::Request::PlaceAbove {
                sibling,
            } => {
                if let Some(parent) = SurfaceData::of(surface)
                    .and_then(|d| d.inner.lock().unwrap().subsurface_parent.clone())
                    .and_then(|w| w.upgrade().ok())
                {
                    if let Some(pd) = SurfaceData::of(&parent) {
                        pd.inner.lock().unwrap().pending_subsurface_order.push(
                            SubsurfaceOrderOp::Above {
                                child: surface.downgrade(),
                                sibling: sibling.downgrade(),
                            },
                        );
                    }
                }
            }
            wl_subsurface::Request::PlaceBelow {
                sibling,
            } => {
                if let Some(parent) = SurfaceData::of(surface)
                    .and_then(|d| d.inner.lock().unwrap().subsurface_parent.clone())
                    .and_then(|w| w.upgrade().ok())
                {
                    if let Some(pd) = SurfaceData::of(&parent) {
                        pd.inner.lock().unwrap().pending_subsurface_order.push(
                            SubsurfaceOrderOp::Below {
                                child: surface.downgrade(),
                                sibling: sibling.downgrade(),
                            },
                        );
                    }
                }
            }
            wl_subsurface::Request::SetSync => {
                if let Some(sd) = SurfaceData::of(surface) {
                    sd.inner.lock().unwrap().subsurface_sync = true;
                }
            }
            wl_subsurface::Request::SetDesync => {
                let was_sync = is_effectively_synchronized(surface);
                if let Some(sd) = SurfaceData::of(surface) {
                    sd.inner.lock().unwrap().subsurface_sync = false;
                }
                if was_sync && !is_effectively_synchronized(surface) {
                    flush_desynced_subtree(state, surface, 0);
                }
            }
            wl_subsurface::Request::Destroy => {
                let parent = SurfaceData::of(surface).and_then(|d| {
                    let mut st = d.inner.lock().unwrap();
                    st.subsurface_sync = false;
                    st.pending_subsurface_pos = None;
                    st.cached = None;
                    st.subsurface_parent.take().and_then(|w| w.upgrade().ok())
                });
                if let Some(parent) = parent {
                    if let Some(pd) = SurfaceData::of(&parent) {
                        remove_subsurface_child(&mut pd.inner.lock().unwrap(), surface);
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
                if x < 0.0 || y < 0.0 || width <= 0.0 || height <= 0.0 {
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
            let scaled = (scale.max(0.1) * 120.0).round().max(1.0) as u32;
            if let Some(sd) = SurfaceData::of(&surface) {
                let mut st = sd.inner.lock().unwrap();
                st.fractional_scales.push(fs.downgrade());
                st.last_preferred_scale = Some(scaled);
            }
            fs.preferred_scale(scaled);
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
                sd.inner
                    .lock()
                    .unwrap()
                    .fractional_scales
                    .retain(|r| r != resource && r.is_alive());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use wayland_client::protocol::{
        wl_compositor::WlCompositor as CCompositor, wl_registry, wl_surface::WlSurface as CSurface,
    };
    use wayland_client::{Connection, Dispatch as ClientDispatch, Proxy, QueueHandle};
    use wayland_protocols::wp::fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1 as CScaleMgr,
        wp_fractional_scale_v1::{self as c_fs, WpFractionalScaleV1 as CScale},
    };
    use wayland_server::Display;

    use crate::state::GefachClientState;

    #[derive(Default)]
    struct ScaleClient {
        comp: Option<CCompositor>,
        scale_mgr: Option<CScaleMgr>,
        scales: Vec<u32>,
    }

    impl ClientDispatch<wl_registry::WlRegistry, ()> for ScaleClient {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                match interface.as_str() {
                    "wl_compositor" if state.comp.is_none() => {
                        state.comp = Some(reg.bind(name, version.min(4), qh, ()));
                    }
                    "wp_fractional_scale_manager_v1" if state.scale_mgr.is_none() => {
                        state.scale_mgr = Some(reg.bind(name, 1, qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    impl ClientDispatch<CCompositor, ()> for ScaleClient {
        fn event(
            _: &mut Self,
            _: &CCompositor,
            _: <CCompositor as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl ClientDispatch<CSurface, ()> for ScaleClient {
        fn event(
            _: &mut Self,
            _: &CSurface,
            _: <CSurface as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl ClientDispatch<CScaleMgr, ()> for ScaleClient {
        fn event(
            _: &mut Self,
            _: &CScaleMgr,
            _: <CScaleMgr as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl ClientDispatch<CScale, ()> for ScaleClient {
        fn event(
            state: &mut Self,
            _: &CScale,
            event: c_fs::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let c_fs::Event::PreferredScale {
                scale,
            } = event
            {
                state.scales.push(scale);
            }
        }
    }

    #[test]
    fn preferred_scale_deduplicates_unchanged_and_sends_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut display: Display<GefachState> = Display::new().unwrap();
        let mut dh = display.handle();
        let mut state = GefachState::new(
            dh.clone(),
            "scale-dedup".into(),
            None,
            Some(tmp.path().to_path_buf()),
            false,
        );
        let (server, client) = UnixStream::pair().unwrap();
        let srv_client = dh.insert_client(server, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let mut eq = conn.new_event_queue::<ScaleClient>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut cli = ScaleClient::default();

        let pump = |display: &mut Display<GefachState>,
                    state: &mut GefachState,
                    conn: &Connection,
                    eq: &mut wayland_client::EventQueue<ScaleClient>,
                    cli: &mut ScaleClient| {
            for _ in 0..3 {
                let _ = conn.flush();
                display.dispatch_clients(state).unwrap();
                let _ = display.flush_clients();
                eq.dispatch_pending(cli).unwrap();
                if let Some(g) = eq.prepare_read() {
                    let _ = g.read();
                }
                eq.dispatch_pending(cli).unwrap();
            }
        };

        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        let c_surf = cli.comp.as_ref().unwrap().create_surface(&qh, ());
        let c_scale = cli.scale_mgr.as_ref().unwrap().get_fractional_scale(&c_surf, &qh, ());
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.scales, vec![120]);

        let srv_surf: WlSurface =
            srv_client.object_from_protocol_id(&dh, c_surf.id().protocol_id()).unwrap();
        SurfaceData::set_preferred_scale(&srv_surf, 1.0);
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.scales, vec![120]);

        SurfaceData::set_preferred_scale(&srv_surf, 1.5);
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.scales, vec![120, 180]);

        SurfaceData::set_preferred_scale(&srv_surf, 1.5);
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.scales, vec![120, 180]);

        drop((c_scale, c_surf, cli, qh, eq, conn, srv_surf, srv_client, dh, state, display));
    }
}
