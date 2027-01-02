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
//! Direct `xdg_shell`, `xdg_decoration`, `org_kde_kwin_server_decoration`,
//! `xdg_activation_v1`, and `ext_foreign_toplevel_list_v1` implementation.

use std::sync::{Arc, Mutex};

use wayland_protocols::ext::foreign_toplevel_list::v1::server::{
    ext_foreign_toplevel_handle_v1::{self, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self, ExtForeignToplevelListV1},
};
use wayland_protocols::xdg::activation::v1::server::{
    xdg_activation_token_v1::{self, XdgActivationTokenV1},
    xdg_activation_v1::{self, XdgActivationV1},
};
use wayland_protocols::xdg::decoration::zv1::server::{
    zxdg_decoration_manager_v1::{self, ZxdgDecorationManagerV1},
    zxdg_toplevel_decoration_v1::{self, Mode as XdgDecoMode, ZxdgToplevelDecorationV1},
};
use wayland_protocols::xdg::shell::server::{
    xdg_popup::{self, XdgPopup},
    xdg_positioner::{self, Anchor, Gravity, XdgPositioner},
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, State as XdgState, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_misc::server_decoration::server::{
    org_kde_kwin_server_decoration::{self, Mode as KdeMode, OrgKdeKwinServerDecoration},
    org_kde_kwin_server_decoration_manager::{self, OrgKdeKwinServerDecorationManager},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum, Weak,
};

use crate::config::DecorationMode;
use crate::state::GefachState;
use crate::types::{Logical, Point, Rectangle, Size, next_serial};
use crate::wayland::compositor::{
    SurfaceData, SurfaceRole, send_surface_frame_callbacks, surface_hit_test,
};
use crate::wayland::output::OutputHandle;

#[derive(Debug, Clone)]
pub struct PositionerState {
    pub size: (i32, i32),
    pub anchor_rect: (i32, i32, i32, i32),
    pub offset: (i32, i32),
    pub anchor: Anchor,
    pub gravity: Gravity,
    /// Bitmask of `xdg_positioner.constraint_adjustment`. `0` leaves the popup where gravity put it.
    pub constraint_adjustment: u32,
}

impl Default for PositionerState {
    fn default() -> Self {
        Self {
            size: (0, 0),
            anchor_rect: (0, 0, 0, 0),
            offset: (0, 0),
            anchor: Anchor::None,
            gravity: Gravity::None,
            constraint_adjustment: 0,
        }
    }
}

impl PositionerState {
    /// Unconstrained popup rectangle in parent window-geometry coordinates.
    pub fn get_geometry(&self) -> Rectangle<i32, Logical> {
        self.positioned(self.anchor, self.gravity)
    }

    /// Keep the popup inside `bounds` (same coordinate space as [`Self::get_geometry`]).
    ///
    /// Adjustments run in protocol order: flip, then slide, then resize. A flip that is
    /// still outside on that axis is discarded. `bounds` is one output's work area, so a
    /// menu beside the seam opens back onto that monitor instead of continuing onto the next.
    pub fn geometry_constrained(&self, bounds: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        let mut anchor = self.anchor;
        let mut gravity = self.gravity;
        let mut rect = self.positioned(anchor, gravity);
        let adj = self.constraint_adjustment;
        if adj == 0 || bounds.size.w <= 0 || bounds.size.h <= 0 {
            return rect;
        }

        if adj & FLIP_X != 0 && !fits_x(bounds, rect) {
            let flipped = self.positioned(flip_anchor_x(anchor), flip_gravity_x(gravity));
            if fits_x(bounds, flipped) {
                anchor = flip_anchor_x(anchor);
                gravity = flip_gravity_x(gravity);
                rect = flipped;
            }
        }
        if adj & FLIP_Y != 0 && !fits_y(bounds, rect) {
            let flipped = self.positioned(flip_anchor_y(anchor), flip_gravity_y(gravity));
            if fits_y(bounds, flipped) {
                rect = flipped;
            }
        }

        if adj & SLIDE_X != 0 {
            rect.loc.x = slide_axis(rect.loc.x, rect.size.w, bounds.loc.x, bounds.right());
        }
        if adj & SLIDE_Y != 0 {
            rect.loc.y = slide_axis(rect.loc.y, rect.size.h, bounds.loc.y, bounds.bottom());
        }
        if adj & RESIZE_X != 0 {
            let (x, w) = resize_axis(rect.loc.x, rect.size.w, bounds.loc.x, bounds.right());
            rect.loc.x = x;
            rect.size.w = w;
        }
        if adj & RESIZE_Y != 0 {
            let (y, h) = resize_axis(rect.loc.y, rect.size.h, bounds.loc.y, bounds.bottom());
            rect.loc.y = y;
            rect.size.h = h;
        }
        rect
    }

    fn anchor_point(&self, anchor: Anchor) -> (i32, i32) {
        let (rx, ry, rw, rh) = self.anchor_rect;
        let ax = match anchor {
            Anchor::Left | Anchor::TopLeft | Anchor::BottomLeft => rx,
            Anchor::Right | Anchor::TopRight | Anchor::BottomRight => rx + rw,
            _ => rx + rw / 2,
        };
        let ay = match anchor {
            Anchor::Top | Anchor::TopLeft | Anchor::TopRight => ry,
            Anchor::Bottom | Anchor::BottomLeft | Anchor::BottomRight => ry + rh,
            _ => ry + rh / 2,
        };
        (ax, ay)
    }

    fn positioned(&self, anchor: Anchor, gravity: Gravity) -> Rectangle<i32, Logical> {
        let w = self.size.0.max(1);
        let h = self.size.1.max(1);
        let (ax, ay) = self.anchor_point(anchor);
        let px = match gravity {
            Gravity::Left | Gravity::TopLeft | Gravity::BottomLeft => ax - w,
            Gravity::Right | Gravity::TopRight | Gravity::BottomRight => ax,
            _ => ax - w / 2,
        };
        let py = match gravity {
            Gravity::Top | Gravity::TopLeft | Gravity::TopRight => ay - h,
            Gravity::Bottom | Gravity::BottomLeft | Gravity::BottomRight => ay,
            _ => ay - h / 2,
        };
        Rectangle::new(Point::new(px + self.offset.0, py + self.offset.1), Size::new(w, h))
    }
}

const SLIDE_X: u32 = 1;
const SLIDE_Y: u32 = 2;
const FLIP_X: u32 = 4;
const FLIP_Y: u32 = 8;
const RESIZE_X: u32 = 16;
const RESIZE_Y: u32 = 32;

fn flip_anchor_x(anchor: Anchor) -> Anchor {
    match anchor {
        Anchor::Left => Anchor::Right,
        Anchor::Right => Anchor::Left,
        Anchor::TopLeft => Anchor::TopRight,
        Anchor::TopRight => Anchor::TopLeft,
        Anchor::BottomLeft => Anchor::BottomRight,
        Anchor::BottomRight => Anchor::BottomLeft,
        other => other,
    }
}

fn flip_anchor_y(anchor: Anchor) -> Anchor {
    match anchor {
        Anchor::Top => Anchor::Bottom,
        Anchor::Bottom => Anchor::Top,
        Anchor::TopLeft => Anchor::BottomLeft,
        Anchor::TopRight => Anchor::BottomRight,
        Anchor::BottomLeft => Anchor::TopLeft,
        Anchor::BottomRight => Anchor::TopRight,
        other => other,
    }
}

fn flip_gravity_x(gravity: Gravity) -> Gravity {
    match gravity {
        Gravity::Left => Gravity::Right,
        Gravity::Right => Gravity::Left,
        Gravity::TopLeft => Gravity::TopRight,
        Gravity::TopRight => Gravity::TopLeft,
        Gravity::BottomLeft => Gravity::BottomRight,
        Gravity::BottomRight => Gravity::BottomLeft,
        other => other,
    }
}

fn flip_gravity_y(gravity: Gravity) -> Gravity {
    match gravity {
        Gravity::Top => Gravity::Bottom,
        Gravity::Bottom => Gravity::Top,
        Gravity::TopLeft => Gravity::BottomLeft,
        Gravity::TopRight => Gravity::BottomRight,
        Gravity::BottomLeft => Gravity::TopLeft,
        Gravity::BottomRight => Gravity::TopRight,
        other => other,
    }
}

fn fits_x(bounds: Rectangle<i32, Logical>, rect: Rectangle<i32, Logical>) -> bool {
    rect.loc.x >= bounds.loc.x && rect.loc.x + rect.size.w <= bounds.right()
}

fn fits_y(bounds: Rectangle<i32, Logical>, rect: Rectangle<i32, Logical>) -> bool {
    rect.loc.y >= bounds.loc.y && rect.loc.y + rect.size.h <= bounds.bottom()
}

fn slide_axis(pos: i32, size: i32, start: i32, end: i32) -> i32 {
    let span = end.saturating_sub(start);
    if size >= span {
        return start;
    }
    pos.clamp(start, end - size)
}

fn resize_axis(pos: i32, size: i32, start: i32, end: i32) -> (i32, i32) {
    if end <= start {
        return (pos, size.max(1));
    }
    if pos >= end || pos.saturating_add(size) <= start {
        return (start, (end - start).max(1));
    }
    let x = pos.max(start);
    let right = pos.saturating_add(size).min(end).max(x.saturating_add(1));
    (x, right - x)
}

trait RectEdges {
    fn right(&self) -> i32;
    fn bottom(&self) -> i32;
}

impl RectEdges for Rectangle<i32, Logical> {
    fn right(&self) -> i32 {
        self.loc.x.saturating_add(self.size.w)
    }

    fn bottom(&self) -> i32 {
        self.loc.y.saturating_add(self.size.h)
    }
}

#[derive(Debug, Clone, Default)]
pub struct XdgSurfaceData {
    pub wl_surface: Option<WlSurface>,
    pub geometry: Option<Rectangle<i32, Logical>>,
    pub pending_geometry: Option<Rectangle<i32, Logical>>,
    pub xdg_surface: Option<Weak<XdgSurface>>,
}

#[derive(Debug, Default)]
pub struct ToplevelInner {
    pub wl_surface: Option<WlSurface>,
    pub xdg_surface: Option<Weak<XdgSurface>>,
    pub xdg_toplevel: Option<Weak<XdgToplevel>>,
    pub decoration: Option<Weak<ZxdgToplevelDecorationV1>>,
    pub title: String,
    pub title_serial: u64,
    pub app_id: String,
    pub pending_size: Option<(i32, i32)>,
    /// Set when `pending_size` has been sent and the client has not answered
    /// with `set_window_geometry` yet. `MoveToCenter` uses this size until then.
    pub pending_size_unapplied: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub activated: bool,
    pub resizing: bool,
    pub decoration_mode: Option<XdgDecoMode>,
    pub geometry: Option<Rectangle<i32, Logical>>,
    pub pending_geometry: Option<Rectangle<i32, Logical>>,
    pub parent: Option<WlSurface>,
}

#[derive(Debug, Clone, Default)]
pub struct ToplevelHandle {
    pub inner: Arc<Mutex<ToplevelInner>>,
}

impl ToplevelHandle {
    pub fn try_wl_surface(&self) -> Option<WlSurface> {
        self.inner.lock().unwrap().wl_surface.clone()
    }

    pub fn parent_surface(&self) -> Option<WlSurface> {
        self.inner.lock().unwrap().parent.clone()
    }

    pub fn wl_surface(&self) -> WlSurface {
        self.try_wl_surface().expect("toplevel wl_surface")
    }

    pub fn is_alive(&self) -> bool {
        self.inner.lock().unwrap().wl_surface.as_ref().is_none_or(Resource::is_alive)
    }

    pub fn title(&self) -> String {
        self.inner.lock().unwrap().title.clone()
    }

    pub fn title_serial(&self) -> u64 {
        self.inner.lock().unwrap().title_serial
    }

    pub fn app_id(&self) -> String {
        self.inner.lock().unwrap().app_id.clone()
    }

    pub fn geometry(&self) -> Rectangle<i32, Logical> {
        let st = self.inner.lock().unwrap();
        if let Some(g) = st.geometry {
            if g.size.w > 0 && g.size.h > 0 {
                return g;
            }
        }
        let sz = st.wl_surface.as_ref().map(SurfaceData::logical_size).unwrap_or_default();
        Rectangle::from_size(sz)
    }

    pub fn set_pending_size(&self, size: Option<(i32, i32)>) {
        let mut st = self.inner.lock().unwrap();
        st.pending_size_unapplied = size.is_some_and(|(w, h)| w > 0 && h > 0);
        st.pending_size = size;
    }

    /// Size from the last configure the client has not applied yet.
    /// `0` means the client picks, so that is not a size to center on.
    pub fn pending_unapplied_size(&self) -> Option<(i32, i32)> {
        let st = self.inner.lock().unwrap();
        if !st.pending_size_unapplied {
            return None;
        }
        st.pending_size.filter(|(w, h)| *w > 0 && *h > 0)
    }

    pub fn mark_pending_size_applied(&self) {
        self.inner.lock().unwrap().pending_size_unapplied = false;
    }

    /// Apply any double-buffered `xdg_surface.set_window_geometry` on `wl_surface.commit`.
    pub fn commit_pending_geometry(&self) -> bool {
        let mut st = self.inner.lock().unwrap();
        let Some(rect) = st.pending_geometry.take() else {
            return false;
        };
        st.geometry = Some(rect);
        // The client picked a size. It may not be the one we configured
        // (mpv keeps the video aspect), so a following center can correct.
        st.pending_size_unapplied = false;
        true
    }

    pub fn set_activated(&self, activated: bool) {
        self.inner.lock().unwrap().activated = activated;
    }

    pub fn set_maximized(&self, maximized: bool) {
        self.inner.lock().unwrap().maximized = maximized;
    }

    pub fn set_fullscreen(&self, fullscreen: bool) {
        self.inner.lock().unwrap().fullscreen = fullscreen;
    }

    pub fn set_resizing(&self, resizing: bool) {
        self.inner.lock().unwrap().resizing = resizing;
    }

    pub fn send_configure(&self) {
        let st = self.inner.lock().unwrap();
        let (w, h) = st.pending_size.unwrap_or((0, 0));
        let mut states: Vec<u8> = Vec::new();
        let mut push_state = |s: XdgState| {
            states.extend_from_slice(&(s as u32).to_ne_bytes());
        };
        if st.maximized {
            push_state(XdgState::Maximized);
        }
        if st.fullscreen {
            push_state(XdgState::Fullscreen);
        }
        if st.resizing {
            push_state(XdgState::Resizing);
        }
        if st.activated {
            push_state(XdgState::Activated);
        }
        if let Some(deco) = st.decoration.as_ref().and_then(|w| w.upgrade().ok()) {
            if let Some(mode) = st.decoration_mode {
                deco.configure(mode);
            }
        }
        if let Some(tl) = st.xdg_toplevel.as_ref().and_then(|w| w.upgrade().ok()) {
            tl.configure(w, h, states);
        }
        if let Some(xs) = st.xdg_surface.as_ref().and_then(|w| w.upgrade().ok()) {
            xs.configure(next_serial());
        }
    }

    pub fn send_close(&self) {
        if let Some(tl) =
            self.inner.lock().unwrap().xdg_toplevel.as_ref().and_then(|w| w.upgrade().ok())
        {
            tl.close();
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
        let wl = self.try_wl_surface()?;
        surface_hit_test(&wl, pt)
    }

    pub fn same_surface(&self, wl: &WlSurface) -> bool {
        self.inner.lock().unwrap().wl_surface.as_ref() == Some(wl)
    }
}

#[derive(Debug, Clone)]
pub struct PopupHandle {
    pub wl_surface: WlSurface,
    pub parent: Option<WlSurface>,
    pub xdg_surface: XdgSurface,
    pub xdg_popup: XdgPopup,
    pub geometry: Rectangle<i32, Logical>,
    pub grabbed: bool,
}

impl PopupHandle {
    pub fn window_geometry(&self) -> Option<Rectangle<i32, Logical>> {
        self.xdg_surface.data::<Arc<Mutex<XdgSurfaceData>>>()?.lock().unwrap().geometry
    }

    pub fn commit_pending_geometry(&self) {
        if let Some(data) = self.xdg_surface.data::<Arc<Mutex<XdgSurfaceData>>>() {
            let mut st = data.lock().unwrap();
            if let Some(rect) = st.pending_geometry.take() {
                st.geometry = Some(rect);
            }
        }
    }

    pub fn send_configure(&self) {
        if self.xdg_popup.is_alive() {
            self.xdg_popup.configure(
                self.geometry.loc.x,
                self.geometry.loc.y,
                self.geometry.size.w.max(1),
                self.geometry.size.h.max(1),
            );
        }
        if self.xdg_surface.is_alive() {
            self.xdg_surface.configure(next_serial());
        }
    }
}

pub struct ForeignToplevel {
    pub view_id: u64,
    pub identifier: String,
    pub handles: Vec<ExtForeignToplevelHandleV1>,
    sent_title: String,
    sent_app_id: String,
}

pub struct XdgShellState {
    _wm_base_global: GlobalId,
    _xdg_deco_global: GlobalId,
    _kde_deco_global: GlobalId,
    _activation_global: GlobalId,
    _foreign_toplevel_global: GlobalId,
    pub popups: Vec<PopupHandle>,
    pub foreign_lists: Vec<ExtForeignToplevelListV1>,
    pub foreign: Vec<ForeignToplevel>,
}

impl XdgShellState {
    pub fn new(display: &DisplayHandle, server_side_deco: bool) -> Self {
        let _ = server_side_deco;
        Self {
            _wm_base_global: display.create_global::<GefachState, XdgWmBase, ()>(5, ()),
            _xdg_deco_global: display
                .create_global::<GefachState, ZxdgDecorationManagerV1, ()>(1, ()),
            _kde_deco_global: display
                .create_global::<GefachState, OrgKdeKwinServerDecorationManager, ()>(1, ()),
            _activation_global: display.create_global::<GefachState, XdgActivationV1, ()>(1, ()),
            _foreign_toplevel_global: display
                .create_global::<GefachState, ExtForeignToplevelListV1, ()>(1, ()),
            popups: Vec::new(),
            foreign_lists: Vec::new(),
            foreign: Vec::new(),
        }
    }

    pub fn popups_for_parent(&self, parent: &WlSurface) -> Vec<PopupHandle> {
        self.popups
            .iter()
            .filter(|p| p.parent.as_ref() == Some(parent) && p.wl_surface.is_alive())
            .cloned()
            .collect()
    }
}

impl GlobalDispatch<XdgWmBase, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<XdgWmBase>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgWmBase, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &XdgWmBase,
        request: xdg_wm_base::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_wm_base::Request::CreatePositioner {
                id,
            } => {
                data_init.init(id, Arc::new(Mutex::new(PositionerState::default())));
            }
            xdg_wm_base::Request::GetXdgSurface {
                id,
                surface,
            } => {
                let sd = Arc::new(Mutex::new(XdgSurfaceData {
                    wl_surface: Some(surface),
                    geometry: None,
                    pending_geometry: None,
                    xdg_surface: None,
                }));
                let xs = data_init.init(id, sd.clone());
                sd.lock().unwrap().xdg_surface = Some(xs.downgrade());
            }
            xdg_wm_base::Request::Pong {
                ..
            }
            | xdg_wm_base::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<XdgPositioner, Arc<Mutex<PositionerState>>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &XdgPositioner,
        request: xdg_positioner::Request,
        data: &Arc<Mutex<PositionerState>>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let mut p = data.lock().unwrap();
        match request {
            xdg_positioner::Request::SetSize {
                width,
                height,
            } => p.size = (width, height),
            xdg_positioner::Request::SetAnchorRect {
                x,
                y,
                width,
                height,
            } => p.anchor_rect = (x, y, width, height),
            xdg_positioner::Request::SetOffset {
                x,
                y,
            } => p.offset = (x, y),
            xdg_positioner::Request::SetAnchor {
                anchor,
            } => {
                if let WEnum::Value(a) = anchor {
                    p.anchor = a;
                }
            }
            xdg_positioner::Request::SetGravity {
                gravity,
            } => {
                if let WEnum::Value(g) = gravity {
                    p.gravity = g;
                }
            }
            xdg_positioner::Request::SetConstraintAdjustment {
                constraint_adjustment,
            } => {
                p.constraint_adjustment = constraint_adjustment.into();
            }
            _ => {}
        }
    }
}

impl GefachState {
    /// Popup rectangle in the parent window-geometry space, flipped or slid so it stays
    /// on the output that contains the anchor (the button), not the monitor past the seam.
    fn constrain_positioner(
        &self,
        positioner: &PositionerState,
        parent: Option<&WlSurface>,
    ) -> Rectangle<i32, Logical> {
        let Some(parent) = parent else {
            return positioner.get_geometry();
        };
        let Some(origin) = self.window_geometry_origin(parent) else {
            return positioner.get_geometry();
        };
        let (ax, ay) = positioner.anchor_point(positioner.anchor);
        let global = Point::from((origin.x as f64 + ax as f64, origin.y as f64 + ay as f64));
        let Some(idx) = self.output_index_at_point(global) else {
            return positioner.get_geometry();
        };
        let work = self.outputs[idx].usable_area;
        let work = if work.size.w > 0 && work.size.h > 0 {
            work
        } else {
            self.outputs[idx].logical_geometry()
        };
        let local =
            Rectangle::new(Point::new(work.loc.x - origin.x, work.loc.y - origin.y), work.size);
        positioner.geometry_constrained(local)
    }

    /// Global top-left of a surface's window geometry. Popup coordinates are relative to this.
    fn window_geometry_origin(&self, surface: &WlSurface) -> Option<Point<i32, Logical>> {
        if let Some(view) = self.views.iter().find(|v| v.toplevel.same_surface(surface)) {
            return Some(view.location);
        }
        let popup = self
            .xdg_shell_state
            .popups
            .iter()
            .find(|p| p.wl_surface == *surface && p.wl_surface.is_alive())?;
        self.popup_window_origin(popup).map(|(_, origin)| origin)
    }
}

impl Dispatch<XdgSurface, Arc<Mutex<XdgSurfaceData>>> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &XdgSurface,
        request: xdg_surface::Request,
        data: &Arc<Mutex<XdgSurfaceData>>,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_surface::Request::GetToplevel {
                id,
            } => {
                let (wl, geometry, pending_geometry) = {
                    let guard = data.lock().unwrap();
                    (guard.wl_surface.clone(), guard.geometry, guard.pending_geometry)
                };
                if let Some(ref s) = wl {
                    if let Some(sd) = SurfaceData::of(s) {
                        sd.inner.lock().unwrap().role = SurfaceRole::XdgToplevel;
                    }
                }
                let ssd_enabled = state.rc.decoration.draw_ssd();
                let handle = ToplevelHandle {
                    inner: Arc::new(Mutex::new(ToplevelInner {
                        wl_surface: wl,
                        xdg_surface: Some(resource.downgrade()),
                        xdg_toplevel: None,
                        decoration: None,
                        title: String::new(),
                        title_serial: 0,
                        app_id: String::new(),
                        pending_size: None,
                        pending_size_unapplied: false,
                        maximized: false,
                        fullscreen: false,
                        activated: false,
                        resizing: false,
                        decoration_mode: Some(protocol_deco_mode(state.rc.decoration)),
                        geometry,
                        pending_geometry,
                        parent: None,
                    })),
                };
                let tl = data_init.init(id, handle.clone());
                handle.inner.lock().unwrap().xdg_toplevel = Some(tl.downgrade());
                handle.send_configure();
                state.register_new_view(handle, ssd_enabled);
            }
            xdg_surface::Request::GetPopup {
                id,
                parent,
                positioner,
            } => {
                let wl = data.lock().unwrap().wl_surface.clone().expect("popup surface");
                if let Some(sd) = SurfaceData::of(&wl) {
                    sd.inner.lock().unwrap().role = SurfaceRole::XdgPopup;
                }
                let parent_wl = parent
                    .and_then(|ps| ps.data::<Arc<Mutex<XdgSurfaceData>>>().cloned())
                    .and_then(|pd| pd.lock().unwrap().wl_surface.clone());
                let geo = positioner
                    .data::<Arc<Mutex<PositionerState>>>()
                    .map(|p| state.constrain_positioner(&p.lock().unwrap(), parent_wl.as_ref()))
                    .unwrap_or_else(|| Rectangle::new(Point::new(0, 0), Size::new(100, 100)));
                let xp = data_init.init(id, wl.clone());
                let ph = PopupHandle {
                    wl_surface: wl,
                    parent: parent_wl,
                    xdg_surface: resource.clone(),
                    xdg_popup: xp,
                    geometry: geo,
                    grabbed: false,
                };
                ph.send_configure();
                state.xdg_shell_state.popups.push(ph);
            }
            xdg_surface::Request::SetWindowGeometry {
                x,
                y,
                width,
                height,
            } => {
                let rect = Rectangle::new(Point::new(x, y), Size::new(width.max(0), height.max(0)));
                let wl = {
                    let mut guard = data.lock().unwrap();
                    guard.pending_geometry = Some(rect);
                    guard.wl_surface.clone()
                };
                if let Some(wl) = wl {
                    if let Some(idx) = state.view_index_by_surface(&wl) {
                        state.views[idx].toplevel.inner.lock().unwrap().pending_geometry =
                            Some(rect);
                    }
                }
            }
            xdg_surface::Request::AckConfigure {
                ..
            }
            | xdg_surface::Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(
        _state: &mut Self,
        _client: wayland_server::backend::ClientId,
        _resource: &XdgSurface,
        data: &Arc<Mutex<XdgSurfaceData>>,
    ) {
        let mut guard = data.lock().unwrap();
        guard.xdg_surface = None;
        guard.wl_surface = None;
    }
}

impl Dispatch<XdgToplevel, ToplevelHandle> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &XdgToplevel,
        request: xdg_toplevel::Request,
        data: &ToplevelHandle,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let wl = data.wl_surface();
        match request {
            xdg_toplevel::Request::SetTitle {
                title,
            } => {
                let changed = {
                    let mut inner = data.inner.lock().unwrap();
                    if inner.title != title {
                        inner.title = title;
                        inner.title_serial = inner.title_serial.wrapping_add(1);
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    if let Some(idx) = state.view_index_by_surface(&wl) {
                        state.views[idx].mark_ssd_dirty();
                        let id = state.views[idx].id;
                        sync_foreign_toplevel(state, id);
                    }
                    state.mark_desktop_dirty();
                }
            }
            xdg_toplevel::Request::SetAppId {
                app_id,
            } => {
                let changed = {
                    let mut inner = data.inner.lock().unwrap();
                    if inner.app_id != app_id {
                        inner.app_id = app_id;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    if let Some(idx) = state.view_index_by_surface(&wl) {
                        let id = state.views[idx].id;
                        sync_foreign_toplevel(state, id);
                    }
                    state.desktop_state_dirty = true;
                }
            }
            xdg_toplevel::Request::Move {
                ..
            } => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.start_move(id);
                }
            }
            xdg_toplevel::Request::Resize {
                edges,
                ..
            } => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    if let WEnum::Value(e) = edges {
                        state.start_resize(id, GefachState::resize_edge_from_xdg(e));
                    }
                }
            }
            xdg_toplevel::Request::SetMaximized => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.set_view_maximized(id, true, true);
                }
            }
            xdg_toplevel::Request::UnsetMaximized => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.set_view_maximized(id, false, false);
                }
            }
            xdg_toplevel::Request::SetFullscreen {
                ..
            } => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.set_view_fullscreen(id, true);
                }
            }
            xdg_toplevel::Request::UnsetFullscreen => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.set_view_fullscreen(id, false);
                }
            }
            xdg_toplevel::Request::SetParent {
                parent,
            } => {
                data.inner.lock().unwrap().parent = parent
                    .and_then(|p| p.data::<ToplevelHandle>().and_then(|h| h.try_wl_surface()));
            }
            xdg_toplevel::Request::SetMinimized => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.execute_action(&crate::actions::Action::Iconify, Some(id));
                }
            }
            xdg_toplevel::Request::ShowWindowMenu {
                ..
            } => {
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    let id = state.views[idx].id;
                    state.open_menu_by_id("client-menu", true, Some(id));
                }
            }
            xdg_toplevel::Request::Destroy => drop_toplevel(state, data),
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        _resource: &XdgToplevel,
        data: &ToplevelHandle,
    ) {
        drop_toplevel(state, data);
    }
}

fn drop_toplevel(state: &mut GefachState, data: &ToplevelHandle) {
    let wl = data.try_wl_surface();
    let idx = wl.as_ref().and_then(|surface| state.view_index_by_surface(surface));
    if let Some(idx) = idx {
        state.start_burn_close_for_view(idx);
    }
    {
        let mut inner = data.inner.lock().unwrap();
        inner.xdg_toplevel = None;
        inner.xdg_surface = None;
        inner.decoration = None;
        inner.wl_surface = None;
    }
    let Some(idx) = idx else {
        return;
    };
    let id = state.views[idx].id;
    state.views.remove(idx);
    state.workspaces.remove_show_desktop_view(id);
    if state.cycle.as_ref().is_some_and(|c| c.entries.iter().any(|e| e.view_id == id)) {
        state.dismiss_switcher(true);
    }
    if state.active_view_id == Some(id) {
        let ws = state.workspaces.current;
        let next = state.views.iter().rev().find(|v| v.is_visible_on_workspace(ws)).map(|v| v.id);
        state.active_view_id = None;
        state.focus_view(next);
    }
    state.mark_desktop_dirty();
}

impl Dispatch<XdgPopup, WlSurface> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &XdgPopup,
        request: xdg_popup::Request,
        wl: &WlSurface,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_popup::Request::Grab {
                ..
            } => {
                if let Some(p) =
                    state.xdg_shell_state.popups.iter_mut().find(|p| p.wl_surface == *wl)
                {
                    p.grabbed = true;
                }
            }
            xdg_popup::Request::Reposition {
                positioner,
                token,
            } => {
                let parent = state
                    .xdg_shell_state
                    .popups
                    .iter()
                    .find(|p| p.wl_surface == *wl)
                    .and_then(|p| p.parent.clone());
                let geometry = positioner
                    .data::<Arc<Mutex<PositionerState>>>()
                    .map(|pd| state.constrain_positioner(&pd.lock().unwrap(), parent.as_ref()));
                if let Some(p) =
                    state.xdg_shell_state.popups.iter_mut().find(|p| p.wl_surface == *wl)
                {
                    if let Some(geometry) = geometry {
                        p.geometry = geometry;
                    }
                    p.xdg_popup.repositioned(token);
                    p.send_configure();
                }
            }
            xdg_popup::Request::Destroy => drop_popup(state, wl),
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        _resource: &XdgPopup,
        wl: &WlSurface,
    ) {
        drop_popup(state, wl);
    }
}

fn drop_popup(state: &mut GefachState, wl: &WlSurface) {
    let before = state.xdg_shell_state.popups.len();
    state.xdg_shell_state.popups.retain(|p| p.wl_surface != *wl);
    if state.xdg_shell_state.popups.len() != before {
        state.mark_all_outputs_dirty();
    }
}

fn protocol_deco_mode(pref: DecorationMode) -> XdgDecoMode {
    if pref == DecorationMode::Client {
        XdgDecoMode::ClientSide
    } else {
        XdgDecoMode::ServerSide
    }
}

/// `(draw SSD, mode told to the client)`.
/// `DecorationMode::None` keeps the client on server-side so it does not draw a titlebar.
fn resolve_deco_request(pref: DecorationMode, requested_client: bool) -> (bool, XdgDecoMode) {
    match pref {
        DecorationMode::None => (false, XdgDecoMode::ServerSide),
        DecorationMode::Client => (false, XdgDecoMode::ClientSide),
        DecorationMode::Server => {
            if requested_client {
                (false, XdgDecoMode::ClientSide)
            } else {
                (true, XdgDecoMode::ServerSide)
            }
        }
    }
}

fn resolve_kde_deco(pref: DecorationMode, requested_server: bool) -> (bool, KdeMode) {
    match pref {
        DecorationMode::None => (false, KdeMode::Server),
        DecorationMode::Client => (false, KdeMode::Client),
        DecorationMode::Server => {
            if requested_server {
                (true, KdeMode::Server)
            } else {
                (false, KdeMode::Client)
            }
        }
    }
}

impl GlobalDispatch<ZxdgDecorationManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZxdgDecorationManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgDecorationManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZxdgDecorationManagerV1,
        request: zxdg_decoration_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_decoration_manager_v1::Request::GetToplevelDecoration {
            id,
            toplevel,
        } = request
        {
            let Some(handle) = toplevel.data::<ToplevelHandle>().cloned() else {
                let _ = data_init.init(id, ToplevelHandle::default());
                return;
            };
            let mode = protocol_deco_mode(state.rc.decoration);
            let deco = data_init.init(id, handle.clone());
            deco.configure(mode);
            {
                let mut inner = handle.inner.lock().unwrap();
                inner.decoration = Some(deco.downgrade());
                inner.decoration_mode = Some(mode);
            }
            handle.send_configure();
        }
    }
}

impl Dispatch<ZxdgToplevelDecorationV1, ToplevelHandle> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZxdgToplevelDecorationV1,
        request: zxdg_toplevel_decoration_v1::Request,
        data: &ToplevelHandle,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_toplevel_decoration_v1::Request::SetMode {
                mode,
            } => {
                if let WEnum::Value(m) = mode {
                    let (use_ssd, resolved) = resolve_deco_request(
                        state.rc.decoration,
                        matches!(m, XdgDecoMode::ClientSide),
                    );
                    data.inner.lock().unwrap().decoration_mode = Some(resolved);
                    resource.configure(resolved);
                    let wl = data.wl_surface();
                    if let Some(idx) = state.view_index_by_surface(&wl) {
                        state.views[idx].ssd_enabled = use_ssd;
                        state.views[idx].mark_ssd_dirty();
                    }
                }
            }
            zxdg_toplevel_decoration_v1::Request::UnsetMode => {
                let (use_ssd, resolved) = resolve_deco_request(state.rc.decoration, false);
                data.inner.lock().unwrap().decoration_mode = Some(resolved);
                resource.configure(resolved);
                let wl = data.wl_surface();
                if let Some(idx) = state.view_index_by_surface(&wl) {
                    state.views[idx].ssd_enabled = use_ssd;
                    state.views[idx].mark_ssd_dirty();
                }
            }
            zxdg_toplevel_decoration_v1::Request::Destroy => {
                data.inner.lock().unwrap().decoration = None;
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<OrgKdeKwinServerDecorationManager, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<OrgKdeKwinServerDecorationManager>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let mgr = data_init.init(resource, ());
        mgr.default_mode(if state.rc.decoration == DecorationMode::Client {
            org_kde_kwin_server_decoration_manager::Mode::Client
        } else {
            org_kde_kwin_server_decoration_manager::Mode::Server
        });
    }
}

impl Dispatch<OrgKdeKwinServerDecorationManager, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &OrgKdeKwinServerDecorationManager,
        request: org_kde_kwin_server_decoration_manager::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let org_kde_kwin_server_decoration_manager::Request::Create {
            id,
            surface,
        } = request
        {
            let deco = data_init.init(id, surface.clone());
            let (use_ssd, kde_mode) = resolve_kde_deco(state.rc.decoration, true);
            deco.mode(kde_mode);
            if let Some(idx) = state.view_index_by_surface(&surface) {
                state.views[idx].ssd_enabled = use_ssd;
                state.views[idx].mark_ssd_dirty();
            }
        }
    }
}

impl Dispatch<OrgKdeKwinServerDecoration, WlSurface> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &OrgKdeKwinServerDecoration,
        request: org_kde_kwin_server_decoration::Request,
        surface: &WlSurface,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let org_kde_kwin_server_decoration::Request::RequestMode {
            mode,
        } = request
        {
            let requested_server = !matches!(mode, WEnum::Value(KdeMode::Client));
            let (use_ssd, kde_mode) = resolve_kde_deco(state.rc.decoration, requested_server);
            resource.mode(kde_mode);
            if let Some(idx) = state.view_index_by_surface(surface) {
                state.views[idx].ssd_enabled = use_ssd;
                state.views[idx].mark_ssd_dirty();
            }
        }
    }
}

impl GlobalDispatch<XdgActivationV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<XdgActivationV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgActivationV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &XdgActivationV1,
        request: xdg_activation_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_activation_v1::Request::GetActivationToken {
                id,
            } => {
                let token = data_init.init(id, ());
                state.activation_pending.insert(token.id(), None);
            }
            xdg_activation_v1::Request::Activate {
                token,
                surface,
            } => {
                // A notification client asks to be raised without a click. Only a
                // token tied to a key or button from the last few seconds may focus.
                let allowed = state.valid_activation.iter().any(|stored| stored == &token);
                state.valid_activation.retain(|stored| stored != &token);
                if !allowed {
                    return;
                }
                let root = state.root_surface(&surface);
                if let Some(idx) = state.view_index_by_surface(&root) {
                    let id = state.views[idx].id;
                    state.dismiss_grabbed_popups();
                    state.activate_view(id);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgActivationTokenV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &XdgActivationTokenV1,
        request: xdg_activation_token_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_activation_token_v1::Request::SetSerial {
                serial,
                ..
            } => {
                state.activation_pending.insert(resource.id(), Some(serial));
            }
            xdg_activation_token_v1::Request::SetSurface {
                surface,
            } => {
                state.activation_pending_surfaces.insert(resource.id(), surface);
            }
            xdg_activation_token_v1::Request::Commit => {
                let serial = state.activation_pending.get(&resource.id()).copied().flatten();
                let src_surface = state.activation_pending_surfaces.remove(&resource.id());
                let name = format!("gefach-tok-{}", next_serial());
                if state.activation_token_allowed(serial, src_surface.as_ref()) {
                    state.valid_activation.push_back(name.clone());
                    while state.valid_activation.len() > 32 {
                        state.valid_activation.pop_front();
                    }
                }
                resource.done(name);
            }
            xdg_activation_token_v1::Request::Destroy => {
                state.activation_pending.remove(&resource.id());
                state.activation_pending_surfaces.remove(&resource.id());
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &XdgActivationTokenV1,
        _data: &(),
    ) {
        state.activation_pending.remove(&resource.id());
        state.activation_pending_surfaces.remove(&resource.id());
    }
}

impl GlobalDispatch<ExtForeignToplevelListV1, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ExtForeignToplevelListV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let list = data_init.init(resource, ());
        state.xdg_shell_state.foreign_lists.retain(Resource::is_alive);
        state.xdg_shell_state.foreign_lists.push(list.clone());
        let ids: Vec<u64> = state.xdg_shell_state.foreign.iter().map(|r| r.view_id).collect();
        for id in ids {
            attach_foreign_handle(state, &list, id);
        }
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtForeignToplevelListV1,
        request: ext_foreign_toplevel_list_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_foreign_toplevel_list_v1::Request::Stop = request {
            resource.finished();
            state.xdg_shell_state.foreign_lists.retain(|r| r != resource && r.is_alive());
        }
    }
}

impl Dispatch<ExtForeignToplevelHandleV1, u64> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtForeignToplevelHandleV1,
        request: ext_foreign_toplevel_handle_v1::Request,
        data: &u64,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_foreign_toplevel_handle_v1::Request::Destroy = request {
            let view_id = *data;
            if let Some(rec) =
                state.xdg_shell_state.foreign.iter_mut().find(|r| r.view_id == view_id)
            {
                rec.handles.retain(|h| h.is_alive() && h != resource);
            }
        }
    }
}

/// Publish `view_id` on every bound `ext_foreign_toplevel_list_v1`.
pub fn announce_foreign_toplevel(state: &mut GefachState, view_id: u64) {
    if !state.views.iter().any(|v| v.id == view_id) {
        return;
    }
    if !state.xdg_shell_state.foreign.iter().any(|r| r.view_id == view_id) {
        state.xdg_shell_state.foreign.push(ForeignToplevel {
            view_id,
            identifier: format!("gf{view_id:x}"),
            handles: Vec::new(),
            sent_title: String::new(),
            sent_app_id: String::new(),
        });
    }
    let lists: Vec<_> = state.xdg_shell_state.foreign_lists.clone();
    for list in lists {
        attach_foreign_handle(state, &list, view_id);
    }
}

pub fn sync_foreign_toplevel(state: &mut GefachState, view_id: u64) {
    let Some(view) = state.views.iter().find(|v| v.id == view_id) else {
        return;
    };
    let title = view.title();
    let app_id = view.app_id();
    let Some(rec) = state.xdg_shell_state.foreign.iter_mut().find(|r| r.view_id == view_id) else {
        return;
    };
    if rec.sent_title == title && rec.sent_app_id == app_id {
        return;
    }
    rec.handles.retain(|h| h.is_alive());
    for handle in &rec.handles {
        if rec.sent_title != title {
            handle.title(title.clone());
        }
        if rec.sent_app_id != app_id {
            handle.app_id(app_id.clone());
        }
        handle.done();
    }
    rec.sent_title = title;
    rec.sent_app_id = app_id;
}

pub fn close_foreign_toplevel(state: &mut GefachState, view_id: u64) {
    let Some(pos) = state.xdg_shell_state.foreign.iter().position(|r| r.view_id == view_id) else {
        return;
    };
    let rec = state.xdg_shell_state.foreign.remove(pos);
    for handle in rec.handles {
        if handle.is_alive() {
            handle.closed();
        }
    }
}

fn attach_foreign_handle(state: &mut GefachState, list: &ExtForeignToplevelListV1, view_id: u64) {
    if !list.is_alive() {
        return;
    }
    let Some(client) = list.client() else {
        return;
    };
    let client_id = client.id();
    let already = state.xdg_shell_state.foreign.iter().any(|r| {
        r.view_id == view_id
            && r.handles
                .iter()
                .any(|h| h.is_alive() && h.client().is_some_and(|c| c.id() == client_id))
    });
    if already {
        return;
    }
    let Some(view) = state.views.iter().find(|v| v.id == view_id) else {
        return;
    };
    let title = view.title();
    let app_id = view.app_id();
    let identifier = state
        .xdg_shell_state
        .foreign
        .iter()
        .find(|r| r.view_id == view_id)
        .map(|r| r.identifier.clone())
        .unwrap_or_else(|| format!("gf{view_id:x}"));
    let Ok(handle) = client.create_resource::<ExtForeignToplevelHandleV1, u64, GefachState>(
        &state.display_handle,
        list.version(),
        view_id,
    ) else {
        return;
    };
    list.toplevel(&handle);
    handle.identifier(identifier);
    handle.title(title.clone());
    handle.app_id(app_id.clone());
    handle.done();
    if let Some(rec) = state.xdg_shell_state.foreign.iter_mut().find(|r| r.view_id == view_id) {
        rec.sent_title = title;
        rec.sent_app_id = app_id;
        rec.handles.push(handle);
    }
}

pub fn _keep_output_import(_: &OutputHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu_at_right_edge() -> PositionerState {
        PositionerState {
            size: (300, 400),
            anchor_rect: (1800, 40, 40, 30),
            offset: (0, 0),
            anchor: Anchor::BottomLeft,
            gravity: Gravity::BottomRight,
            constraint_adjustment: FLIP_X | FLIP_Y | SLIDE_X | SLIDE_Y | RESIZE_X | RESIZE_Y,
        }
    }

    #[test]
    fn extension_menu_beside_the_seam_flips_back_onto_the_monitor() {
        let monitor = Rectangle::new(Point::new(0, 0), Size::new(1920, 1080));
        let pos = menu_at_right_edge();
        let raw = pos.get_geometry();
        assert_eq!(raw.loc, Point::new(1800, 70));
        assert!(raw.loc.x + raw.size.w > monitor.right());

        let placed = pos.geometry_constrained(monitor);
        assert_eq!(placed, Rectangle::new(Point::new(1540, 70), Size::new(300, 400)));
        assert!(placed.right() <= monitor.right());
        assert!(placed.loc.x >= monitor.loc.x);
    }

    #[test]
    fn menu_past_the_bottom_edge_flips_up() {
        let monitor = Rectangle::new(Point::new(0, 0), Size::new(1920, 1080));
        let pos = PositionerState {
            size: (200, 300),
            anchor_rect: (100, 1000, 40, 30),
            offset: (0, 0),
            anchor: Anchor::BottomLeft,
            gravity: Gravity::BottomRight,
            constraint_adjustment: FLIP_Y,
        };
        let placed = pos.geometry_constrained(monitor);
        assert_eq!(placed.loc, Point::new(100, 1000 - 300));
        assert!(placed.bottom() <= monitor.bottom());
    }

    #[test]
    fn slide_keeps_a_menu_inside_when_flip_is_not_requested() {
        // Same button, but the client asked only to slide. The menu still starts at
        // x=1800 and runs to 2100, so slide pulls its right edge back to 1920.
        let monitor = Rectangle::new(Point::new(0, 0), Size::new(1920, 1080));
        let pos = PositionerState {
            size: (300, 80),
            anchor_rect: (1800, 40, 20, 20),
            offset: (0, 0),
            anchor: Anchor::BottomLeft,
            gravity: Gravity::BottomRight,
            constraint_adjustment: SLIDE_X,
        };
        let placed = pos.geometry_constrained(monitor);
        assert_eq!(placed.loc, Point::new(1620, 60));
        assert_eq!(placed.size, Size::new(300, 80));
        assert_eq!(placed.right(), monitor.right());
    }

    #[test]
    fn zero_adjustment_leaves_the_popup_across_the_seam() {
        let mut pos = menu_at_right_edge();
        pos.constraint_adjustment = 0;
        let monitor = Rectangle::new(Point::new(0, 0), Size::new(1920, 1080));
        assert_eq!(pos.geometry_constrained(monitor), pos.get_geometry());
    }
}
