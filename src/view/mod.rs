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
//! Window (`View`) state wrapping `ToplevelHandle` with gefach semantics.

pub mod placement;
pub mod snap;
pub mod ssd;

use crate::types::{Logical, Point, Rectangle, Size};
use crate::wayland::xdg_shell::ToplevelHandle;

use crate::config::rcxml::{RcXml, TitlebarButton};
use crate::theme::Theme;
use crate::theme::font::FontRenderer;
use snap::SnapEdge;
use ssd::{CachedSsd, SsdMetrics, render_ssd};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackingLayer {
    Bottom,
    Normal,
    Top,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaximizeState {
    pub horizontal: bool,
    pub vertical: bool,
}

impl MaximizeState {
    pub fn is_any(self) -> bool {
        self.horizontal || self.vertical
    }

    pub fn is_both(self) -> bool {
        self.horizontal && self.vertical
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SsdCacheKey {
    width: i32,
    client_height: i32,
    title_serial: u64,
    active: bool,
    maximized: bool,
    shaded: bool,
    hovered_button: Option<TitlebarButton>,
    border_width: i32,
    titlebar_height: i32,
    border_tag: u64,
}

pub struct View {
    pub id: u64,
    pub toplevel: ToplevelHandle,
    pub location: Point<i32, Logical>,
    pub workspace: usize,
    pub omnipresent: bool,
    pub minimized: bool,
    pub shaded: bool,
    pub maximized: MaximizeState,
    pub fullscreen: bool,
    pub stacking: StackingLayer,
    pub ssd_enabled: bool,
    pub natural_geometry: Option<Rectangle<i32, Logical>>,
    pub tiled: Option<SnapEdge>,
    /// Outer frame bounds imposed by maximize, tile, region snap, or fullscreen.
    /// Until the client commits a buffer matching this size, rendering and SSD
    /// stay clipped inside these bounds so the window cannot spill off-screen.
    pub constrained_outer: Option<Rectangle<i32, Logical>>,
    /// Bounding box dirtied on the previous surface commit, so shrinking a view
    /// also clears any overhanging pixels left on neighboring outputs.
    pub last_damage_bounds: Option<Rectangle<i32, Logical>>,
    pub hovered_button: Option<TitlebarButton>,
    pub skip_taskbar: bool,
    pub fixed_position: bool,
    /// Dock resistance just placed this window. Ignore an X11 configure that
    /// would put it back until the user moves or resizes it.
    pub hold_client_position: bool,
    pub placed: bool,
    /// The window is attached to an `xdg_toplevel_drag_v1` and must not receive the drop.
    pub dnd_passthrough: bool,
    /// `xdg_dialog_v1` marked this toplevel modal to its parent.
    pub modal: bool,
    /// Icon supplied by `xdg_toplevel_icon_v1`: theme name, or RGBA pixels.
    pub client_icon_name: Option<String>,
    pub client_icon_rgba: Option<(u32, u32, Vec<u8>)>,
    /// X11 window id when this view was created for an `Xwayland` client.
    pub x11_window: Option<u32>,
    /// True once the window has had its first visible mapped frame/placement.
    pub burn_opened: bool,
    /// Snapshot captured when the surface detached its buffer or started closing.
    pub pending_close_burn: Option<crate::render::burn::BurnWindowSnapshot>,

    // Cached rendered SSD
    pub cached_ssd: Option<CachedSsd>,
    ssd_dirty: bool,
    last_ssd_key: Option<SsdCacheKey>,
}

impl View {
    pub fn new(id: u64, toplevel: ToplevelHandle, workspace: usize, ssd_enabled: bool) -> Self {
        Self {
            id,
            toplevel,
            location: Point::from((0, 0)),
            workspace,
            omnipresent: false,
            minimized: false,
            shaded: false,
            maximized: MaximizeState::default(),
            fullscreen: false,
            stacking: StackingLayer::Normal,
            ssd_enabled,
            natural_geometry: None,
            tiled: None,
            constrained_outer: None,
            last_damage_bounds: None,
            hovered_button: None,
            skip_taskbar: false,
            fixed_position: false,
            hold_client_position: false,
            placed: false,
            dnd_passthrough: false,
            modal: false,
            client_icon_name: None,
            client_icon_rgba: None,
            x11_window: None,
            burn_opened: false,
            pending_close_burn: None,
            cached_ssd: None,
            ssd_dirty: true,
            last_ssd_key: None,
        }
    }

    pub fn title(&self) -> String {
        self.toplevel.title()
    }

    pub fn app_id(&self) -> String {
        self.toplevel.app_id()
    }

    pub fn is_on_workspace(&self, ws: usize) -> bool {
        self.omnipresent || self.workspace == ws
    }

    pub fn is_visible_on_workspace(&self, ws: usize) -> bool {
        !self.minimized && self.is_on_workspace(ws)
    }

    pub fn is_alive(&self) -> bool {
        self.toplevel.is_alive()
    }

    pub fn display_label(&self) -> String {
        let app = self.app_id();
        let title = self.title();
        let base = if !app.is_empty() && !title.is_empty() && !app.eq_ignore_ascii_case(&title) {
            format!("{app} - {title}")
        } else if !title.is_empty() {
            title
        } else if !app.is_empty() {
            app
        } else {
            "Window".to_string()
        };
        if self.minimized {
            format!("{base} [minimized]")
        } else {
            base
        }
    }

    /// Logical client geometry (content area matching xdg geometry).
    pub fn client_geometry(&self) -> Rectangle<i32, Logical> {
        let geom = self.toplevel.geometry();
        let size = if geom.size.w > 0 && geom.size.h > 0 {
            geom.size
        } else {
            Size::from((640, 400))
        };
        Rectangle::new(self.location, size)
    }

    pub fn ssd_metrics(&self, theme: &Theme, rc: &RcXml) -> SsdMetrics {
        let effective_ssd = self.ssd_enabled && !self.fullscreen;
        let show_titlebar =
            effective_ssd && !(self.maximized.is_both() && rc.hide_maximized_titlebar);
        SsdMetrics::compute(effective_ssd, show_titlebar, theme, rc)
    }

    /// Client-content size clamped to [`Self::constrained_outer`] when present.
    pub fn display_client_size(&self, theme: &Theme, rc: &RcXml) -> Size<i32, Logical> {
        let size = self.client_geometry().size;
        let Some(bounds) = self.constrained_outer else {
            return size;
        };
        let max_client =
            crate::view::snap::outer_to_client_rect(bounds, self.ssd_metrics(theme, rc)).size;
        Size::from((size.w.min(max_client.w.max(1)), size.h.min(max_client.h.max(1))))
    }

    /// Client-content geometry clamped to [`Self::constrained_outer`] when present.
    pub fn display_client_geometry(&self, theme: &Theme, rc: &RcXml) -> Rectangle<i32, Logical> {
        Rectangle::new(self.location, self.display_client_size(theme, rc))
    }

    pub fn outer_geometry(&self, theme: &Theme, rc: &RcXml) -> Rectangle<i32, Logical> {
        let mut client = self.display_client_geometry(theme, rc);
        if self.shaded {
            client.size.h = 0;
        }
        self.ssd_metrics(theme, rc).outer_rect(client)
    }

    /// SSD frame from the client's real geometry, ignoring [`Self::constrained_outer`].
    /// Dock resistance uses this so a client that has not applied the last configure
    /// is still measured at the size it is actually drawing.
    pub fn frame_geometry(&self, theme: &Theme, rc: &RcXml) -> Rectangle<i32, Logical> {
        let mut client = self.client_geometry();
        if self.shaded {
            client.size.h = 0;
        }
        self.ssd_metrics(theme, rc).outer_rect(client)
    }

    /// Bounding box covering both the SSD outer frame and the committed client surface
    /// (including child subsurfaces and CSD shadow margins). When constrained, surface
    /// rects are intersected with `constrained_outer` so unrelated monitors are not dirtied.
    pub fn damage_bounds(&self, theme: &Theme, rc: &RcXml) -> Rectangle<i32, Logical> {
        let outer = self.outer_geometry(theme, rc);
        if self.shaded {
            return outer;
        }
        let Some(surface) = self.toplevel.try_wl_surface() else {
            return outer;
        };
        let win_geo = self.toplevel.geometry();
        let origin = Point::new(self.location.x - win_geo.loc.x, self.location.y - win_geo.loc.y);
        let mut bounds = outer;
        union_surface_tree_damage(&surface, origin, self.constrained_outer, &mut bounds, 0);
        bounds
    }

    pub fn mark_ssd_dirty(&mut self) {
        self.ssd_dirty = true;
    }

    pub fn ensure_ssd_cache(
        &mut self,
        active: bool,
        theme: &Theme,
        rc: &RcXml,
        font: &FontRenderer,
    ) -> Option<&CachedSsd> {
        let metrics = self.ssd_metrics(theme, rc);
        if metrics.border_width == 0 && metrics.titlebar_height == 0 {
            self.cached_ssd = None;
            self.last_ssd_key = None;
            return None;
        }
        let client_size = self.display_client_size(theme, rc);
        let wt = if active {
            &theme.active
        } else {
            &theme.inactive
        };
        let key = SsdCacheKey {
            width: client_size.w,
            client_height: if wt.border.needs_pixel_sides() && !self.shaded {
                client_size.h
            } else {
                0
            },
            title_serial: self.toplevel.title_serial(),
            active,
            maximized: self.maximized.is_both(),
            shaded: self.shaded,
            hovered_button: self.hovered_button,
            border_width: metrics.border_width,
            titlebar_height: metrics.titlebar_height,
            border_tag: wt.border.cache_tag(),
        };
        if !self.ssd_dirty && self.last_ssd_key == Some(key) && self.cached_ssd.is_some() {
            return self.cached_ssd.as_ref();
        }
        let title = self.title();
        let rendered = render_ssd(
            client_size,
            &title,
            active,
            key.maximized,
            key.shaded,
            key.hovered_button,
            metrics,
            theme,
            rc,
            font,
        );
        self.cached_ssd = Some(rendered);
        self.last_ssd_key = Some(key);
        self.ssd_dirty = false;
        self.cached_ssd.as_ref()
    }

    /// Push xdg_toplevel state flags (maximized, fullscreen, activated) and send configure.
    pub fn send_configure(&self, activated: bool, size: Option<Size<i32, Logical>>) {
        if let Some(sz) = size {
            self.toplevel.set_pending_size(Some((sz.w.max(1), sz.h.max(1))));
        }
        self.toplevel.set_activated(activated);
        self.toplevel.set_maximized(self.maximized.is_both());
        self.toplevel.set_fullscreen(self.fullscreen);
        self.toplevel.send_configure();
    }

    pub fn save_natural_geometry(&mut self) {
        if self.natural_geometry.is_none() {
            self.natural_geometry = Some(self.client_geometry());
        }
    }
}

fn union_surface_tree_damage(
    surface: &wayland_server::protocol::wl_surface::WlSurface,
    origin: Point<i32, Logical>,
    constrained_outer: Option<Rectangle<i32, Logical>>,
    bounds: &mut Rectangle<i32, Logical>,
    depth: u8,
) {
    if depth >= 32 {
        return;
    }
    let Some(sd) = crate::wayland::compositor::SurfaceData::of(surface) else {
        return;
    };
    let (surf_size, children) = {
        let st = sd.inner.lock().unwrap();
        let sz = st.logical_size();
        let subs: Vec<(wayland_server::protocol::wl_surface::WlSurface, Point<i32, Logical>)> = st
            .subsurfaces
            .iter()
            .filter_map(|s| {
                let csd = crate::wayland::compositor::SurfaceData::of(s)?;
                let pos = csd.inner.lock().unwrap().subsurface_pos;
                Some((s.clone(), pos))
            })
            .collect();
        (sz, subs)
    };
    if surf_size.w > 0 && surf_size.h > 0 {
        let surf_rect = Rectangle::new(origin, surf_size);
        let visible = match constrained_outer {
            Some(c) => surf_rect.intersection(c),
            None => Some(surf_rect),
        };
        if let Some(v) = visible {
            let min_x = bounds.loc.x.min(v.loc.x);
            let min_y = bounds.loc.y.min(v.loc.y);
            let max_x =
                bounds.loc.x.saturating_add(bounds.size.w).max(v.loc.x.saturating_add(v.size.w));
            let max_y =
                bounds.loc.y.saturating_add(bounds.size.h).max(v.loc.y.saturating_add(v.size.h));
            *bounds =
                Rectangle::new(Point::new(min_x, min_y), Size::new(max_x - min_x, max_y - min_y));
        }
    }
    for (sub, offset) in children {
        union_surface_tree_damage(
            &sub,
            Point::new(origin.x + offset.x, origin.y + offset.y),
            constrained_outer,
            bounds,
            depth + 1,
        );
    }
}
