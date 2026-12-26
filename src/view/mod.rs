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
//! Window (`View`) state wrapping Smithay's `desktop::Window` with gefach semantics.

pub mod placement;
pub mod snap;
pub mod ssd;

use smithay::desktop::Window;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;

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

pub struct View {
    pub id: u64,
    pub window: Window,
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
    pub hovered_button: Option<TitlebarButton>,
    pub skip_taskbar: bool,
    pub fixed_position: bool,
    pub placed: bool,

    // Cached rendered SSD
    pub cached_ssd: Option<CachedSsd>,
    ssd_dirty: bool,
    last_ssd_key:
        Option<(Size<i32, Logical>, String, bool, bool, bool, Option<TitlebarButton>, bool)>,
}

impl View {
    pub fn new(id: u64, window: Window, workspace: usize, ssd_enabled: bool) -> Self {
        Self {
            id,
            window,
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
            hovered_button: None,
            skip_taskbar: false,
            fixed_position: false,
            placed: false,
            cached_ssd: None,
            ssd_dirty: true,
            last_ssd_key: None,
        }
    }

    pub fn title(&self) -> String {
        let Some(toplevel) = self.window.toplevel() else {
            return String::new();
        };
        with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .and_then(|g| g.title.clone())
                .unwrap_or_default()
        })
    }

    pub fn app_id(&self) -> String {
        let Some(toplevel) = self.window.toplevel() else {
            return String::new();
        };
        with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .and_then(|g| g.app_id.clone())
                .unwrap_or_default()
        })
    }

    pub fn is_visible_on_workspace(&self, ws: usize, show_desktop: bool) -> bool {
        if self.minimized || show_desktop {
            return false;
        }
        self.omnipresent || self.workspace == ws
    }

    /// Logical client geometry (content area matching xdg geometry).
    pub fn client_geometry(&self) -> Rectangle<i32, Logical> {
        let geom = self.window.geometry();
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

    pub fn outer_geometry(&self, theme: &Theme, rc: &RcXml) -> Rectangle<i32, Logical> {
        let mut client = self.client_geometry();
        if self.shaded {
            client.size.h = 0;
        }
        self.ssd_metrics(theme, rc).outer_rect(client)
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
            return None;
        }
        let client_size = self.client_geometry().size;
        let title = self.title();
        let key = (
            client_size,
            title.clone(),
            active,
            self.maximized.is_both(),
            self.shaded,
            self.hovered_button,
            true,
        );
        if !self.ssd_dirty && self.last_ssd_key.as_ref() == Some(&key) && self.cached_ssd.is_some()
        {
            return self.cached_ssd.as_ref();
        }
        let rendered = render_ssd(
            client_size,
            &title,
            active,
            self.maximized.is_both(),
            self.shaded,
            self.hovered_button,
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

    /// Push xdg_toplevel state flags (maximized, fullscreen, tiled, activated) and send configure.
    pub fn send_configure(&self, activated: bool, size: Option<Size<i32, Logical>>) {
        let Some(toplevel) = self.window.toplevel() else {
            return;
        };
        toplevel.with_pending_state(|state| {
            if let Some(sz) = size {
                state.size = Some(Size::from((sz.w.max(1), sz.h.max(1))));
            }
            if activated {
                state.states.set(xdg_toplevel::State::Activated);
            } else {
                state.states.unset(xdg_toplevel::State::Activated);
            }
            if self.maximized.is_both() {
                state.states.set(xdg_toplevel::State::Maximized);
            } else {
                state.states.unset(xdg_toplevel::State::Maximized);
            }
            if self.fullscreen {
                state.states.set(xdg_toplevel::State::Fullscreen);
            } else {
                state.states.unset(xdg_toplevel::State::Fullscreen);
            }
            // Tiled edges
            state.states.unset(xdg_toplevel::State::TiledLeft);
            state.states.unset(xdg_toplevel::State::TiledRight);
            state.states.unset(xdg_toplevel::State::TiledTop);
            state.states.unset(xdg_toplevel::State::TiledBottom);
            if let Some(edge) = self.tiled {
                match edge {
                    SnapEdge::Left => {
                        state.states.set(xdg_toplevel::State::TiledLeft);
                        state.states.set(xdg_toplevel::State::TiledTop);
                        state.states.set(xdg_toplevel::State::TiledBottom);
                    }
                    SnapEdge::Right => {
                        state.states.set(xdg_toplevel::State::TiledRight);
                        state.states.set(xdg_toplevel::State::TiledTop);
                        state.states.set(xdg_toplevel::State::TiledBottom);
                    }
                    SnapEdge::Top => {
                        state.states.set(xdg_toplevel::State::TiledTop);
                        state.states.set(xdg_toplevel::State::TiledLeft);
                        state.states.set(xdg_toplevel::State::TiledRight);
                    }
                    SnapEdge::Bottom => {
                        state.states.set(xdg_toplevel::State::TiledBottom);
                        state.states.set(xdg_toplevel::State::TiledLeft);
                        state.states.set(xdg_toplevel::State::TiledRight);
                    }
                    SnapEdge::TopLeft => {
                        state.states.set(xdg_toplevel::State::TiledLeft);
                        state.states.set(xdg_toplevel::State::TiledTop);
                    }
                    SnapEdge::TopRight => {
                        state.states.set(xdg_toplevel::State::TiledRight);
                        state.states.set(xdg_toplevel::State::TiledTop);
                    }
                    SnapEdge::BottomLeft => {
                        state.states.set(xdg_toplevel::State::TiledLeft);
                        state.states.set(xdg_toplevel::State::TiledBottom);
                    }
                    SnapEdge::BottomRight => {
                        state.states.set(xdg_toplevel::State::TiledRight);
                        state.states.set(xdg_toplevel::State::TiledBottom);
                    }
                    SnapEdge::Maximize => {
                        state.states.set(xdg_toplevel::State::Maximized);
                    }
                }
            }
        });
        toplevel.send_configure();
    }

    pub fn save_natural_geometry(&mut self) {
        if self.natural_geometry.is_none() {
            self.natural_geometry = Some(self.client_geometry());
        }
    }
}
