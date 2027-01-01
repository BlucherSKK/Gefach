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
//! Window Maker-style dockapps loaded as version-matched `cdylib` modules on an `mpsc` pool.

pub mod config;
pub mod layout;
pub mod runtime;

use std::time::{Duration, Instant};

use gefach_dockapp_abi::{
    DOCKAPP_POINTER_CLICK, DOCKAPP_POINTER_MOVE_GLOBAL, DOCKAPP_POINTER_SCROLL, DockappPointerEvent,
};
use tracing::warn;

use crate::config::rcxml::RcXml;
use crate::theme::Theme;
use crate::theme::font::FontRenderer;
use crate::types::{Logical, PixelBuffer, Point, Rectangle, Size};

pub use config::{
    DEFAULT_DOCKAPP_SIZE, DockAnchor, DockBehavior, DockEdge, DockPosition, DockappEntryConfig,
    DockappsConfig, MAX_DOCKAPP_SIZE, MIN_DOCKAPP_SIZE, normalize_dockapp_name,
};
pub use layout::{
    dock_rect_for, dock_snap_edge, follow_stacked_outer, nearest_dock_position,
    relocate_outer_for_usable_change, reserve_dock_usable_area, shift_rect_into_usable,
    tile_rect_at,
};
use runtime::{DockappInstance, DockappWorkerPool};

#[derive(Debug, Clone, Copy)]
pub struct DockDragState {
    pub start_cursor: Point<f64, Logical>,
    pub start_dock_loc: Point<i32, Logical>,
    pub candidate_output: usize,
    pub candidate_pos: DockPosition,
    pub target_rect: Rectangle<i32, Logical>,
}

#[derive(Debug, Clone, Copy)]
pub struct PendingDockPress {
    pub tile_idx: usize,
    pub local: Point<f64, Logical>,
    pub press_pos: Point<f64, Logical>,
    pub button: u32,
}

pub struct DockappManager {
    pub config: DockappsConfig,
    pub output_index: usize,
    pub position: DockPosition,
    pub dock_rect: Rectangle<i32, Logical>,
    pub tile_rects: Vec<Rectangle<i32, Logical>>,
    instances: Vec<DockappInstance>,
    pool: Option<DockappWorkerPool>,
    next_instance_id: u64,
    epoch: Instant,
}

/// Core language replaces any per-dockapp `lang` so every tile uses one locale.
fn params_with_lang(params: &[(String, String)], lang: &str) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(params.len() + 1);
    for (key, value) in params {
        if key.eq_ignore_ascii_case("lang") || key.eq_ignore_ascii_case("language") {
            continue;
        }
        out.push((key.clone(), value.clone()));
    }
    out.push(("lang".to_string(), lang.to_string()));
    out
}

impl Default for DockappManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DockappManager {
    fn drop(&mut self) {
        self.clear();
    }
}

impl DockappManager {
    pub fn new() -> Self {
        Self {
            config: DockappsConfig::default(),
            output_index: 0,
            position: DockPosition::default(),
            dock_rect: Rectangle::new(Point::new(0, 0), Size::new(0, 0)),
            tile_rects: Vec::new(),
            instances: Vec::new(),
            pool: None,
            next_instance_id: 1,
            epoch: Instant::now(),
        }
    }

    pub fn clear(&mut self) {
        // Destroy module instances first so they stop submitting tasks,
        // then join worker threads before LoadedLibrary::drop calls dlclose().
        for inst in &mut self.instances {
            inst.shutdown_instance();
        }
        if let Some(mut pool) = self.pool.take() {
            pool.shutdown();
        }
        self.instances.clear();
        self.tile_rects.clear();
        self.dock_rect = Rectangle::new(Point::new(0, 0), Size::new(0, 0));
    }

    pub fn load_from_config(&mut self, rc: &RcXml, theme: &Theme, default_font: &FontRenderer) {
        self.clear();
        self.config = rc.dockapps.clone();
        self.position = rc.dockapps.position;
        if !rc.dockapps.enabled || rc.dockapps.items.is_empty() {
            return;
        }
        let dock_font = resolve_dock_font(rc, theme, default_font);
        let default_font_size =
            rc.font_dockapp.as_ref().map(|f| f.size).unwrap_or(rc.font_active_window.size);
        let pool = DockappWorkerPool::new();
        let Some(tx) = pool.sender() else {
            return;
        };
        let lang = gefach_dockapp_abi::i18n::resolve_lang(rc.language.as_deref());
        let mut loaded = Vec::new();
        for entry in &rc.dockapps.items {
            let norm = normalize_dockapp_name(&entry.name);
            let id = self.next_instance_id;
            self.next_instance_id += 1;
            let params = params_with_lang(&entry.params, lang);
            match DockappInstance::load(
                id,
                &norm,
                &params,
                tx.clone(),
                theme,
                &dock_font,
                rc.icon_theme_name.as_deref(),
                default_font_size,
                rc.dockapps.size,
            ) {
                Some(inst) => loaded.push(inst),
                None => warn!("Skipping dockapp '{}' (not found or incompatible)", entry.name),
            }
        }
        drop(tx);
        if loaded.is_empty() {
            let mut pool = pool;
            pool.shutdown();
            return;
        }
        self.instances = loaded;
        self.pool = Some(pool);
    }

    pub fn update_theme(&mut self, rc: &RcXml, theme: &Theme, default_font: &FontRenderer) {
        if self.instances.is_empty() {
            return;
        }
        let dock_font = resolve_dock_font(rc, theme, default_font);
        let default_font_size =
            rc.font_dockapp.as_ref().map(|f| f.size).unwrap_or(rc.font_active_window.size);
        let tile_size = self.config.size;
        for inst in &mut self.instances {
            inst.update_style(
                theme,
                &dock_font,
                rc.icon_theme_name.as_deref(),
                default_font_size,
                tile_size,
            );
            inst.render_tile(theme, tile_size);
        }
    }

    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    pub fn is_visible(&self) -> bool {
        !self.instances.is_empty() && self.dock_rect.size.w > 0 && self.dock_rect.size.h > 0
    }

    pub fn recompute_layout(
        &mut self,
        outputs: &[(
            String,
            bool, /* enabled */
            bool, /* primary */
            Rectangle<i32, Logical>,
        )],
    ) {
        if self.instances.is_empty() || outputs.is_empty() {
            self.dock_rect = Rectangle::new(Point::new(0, 0), Size::new(0, 0));
            self.tile_rects.clear();
            return;
        }
        let chosen = if self.output_index < outputs.len() && outputs[self.output_index].1 {
            self.output_index
        } else if let Some(ref target) = self.config.output {
            outputs
                .iter()
                .position(|(name, en, _, _)| *en && name.eq_ignore_ascii_case(target))
                .or_else(|| outputs.iter().position(|(_, en, pri, _)| *en && *pri))
                .or_else(|| outputs.iter().position(|(_, en, _, _)| *en))
                .unwrap_or(0)
        } else {
            outputs
                .iter()
                .position(|(_, en, pri, _)| *en && *pri)
                .or_else(|| outputs.iter().position(|(_, en, _, _)| *en))
                .unwrap_or(0)
        };
        self.output_index = chosen;
        let base_area = outputs[chosen].3;
        self.dock_rect = dock_rect_for(
            base_area,
            self.position,
            self.instances.len(),
            self.config.size,
            self.config.gap,
        );
        self.tile_rects = (0..self.instances.len())
            .map(|i| {
                tile_rect_at(
                    self.dock_rect,
                    self.position.edge,
                    i,
                    self.config.size,
                    self.config.gap,
                )
            })
            .collect();
    }

    /// Select a specific output by config (used during initial setup or reconfigure).
    pub fn reset_output_from_config(
        &mut self,
        outputs: &[(String, bool, bool, Rectangle<i32, Logical>)],
    ) {
        let chosen = if let Some(ref target) = self.config.output {
            outputs
                .iter()
                .position(|(name, en, _, _)| *en && name.eq_ignore_ascii_case(target))
                .or_else(|| outputs.iter().position(|(_, en, pri, _)| *en && *pri))
                .or_else(|| outputs.iter().position(|(_, en, _, _)| *en))
                .unwrap_or(0)
        } else {
            outputs
                .iter()
                .position(|(_, en, pri, _)| *en && *pri)
                .or_else(|| outputs.iter().position(|(_, en, _, _)| *en))
                .unwrap_or(0)
        };
        self.output_index = chosen;
        self.recompute_layout(outputs);
    }

    pub fn reserved_edge_for_output(&self, output_idx: usize) -> Option<(DockEdge, i32, i32)> {
        if !self.is_visible() || self.output_index != output_idx || !self.config.behavior.reserves()
        {
            return None;
        }
        Some((self.position.edge, self.config.size, self.config.resistance.max(0)))
    }

    pub fn tile_buffers(&self) -> impl Iterator<Item = (&PixelBuffer, Rectangle<i32, Logical>)> {
        self.instances
            .iter()
            .zip(self.tile_rects.iter())
            .filter_map(|(inst, &rect)| inst.cached_buffer.as_ref().map(|buf| (buf, rect)))
    }

    pub fn hit_test(&self, pos: Point<f64, Logical>) -> Option<(usize, Point<f64, Logical>)> {
        if !self.is_visible() {
            return None;
        }
        for (idx, rect) in self.tile_rects.iter().enumerate() {
            if rect.contains_f64(pos) {
                return Some((
                    idx,
                    Point::new(pos.x - rect.loc.x as f64, pos.y - rect.loc.y as f64),
                ));
            }
        }
        None
    }

    pub fn tick(&mut self, now: Instant, theme: &Theme) -> bool {
        if self.instances.is_empty() {
            return false;
        }
        let mut any_changed = false;
        if let Some(ref pool) = self.pool {
            while let Ok(res) = pool.result_rx.try_recv() {
                if let Some(inst) = self.instances.iter_mut().find(|i| i.id == res.instance_id) {
                    if inst.on_task_result(res.task_id, &res.data) {
                        any_changed = true;
                    }
                }
            }
        }
        let now_ms = now.saturating_duration_since(self.epoch).as_millis() as u64;
        for inst in &mut self.instances {
            if inst.tick(now, now_ms) {
                any_changed = true;
            }
            if inst.is_dirty() {
                inst.render_tile(theme, self.config.size);
                any_changed = true;
            }
        }
        any_changed
    }

    pub fn next_tick_wait(&self, now: Instant) -> Option<Duration> {
        let mut best: Option<Duration> = None;
        for inst in &self.instances {
            if let Some(interval) = inst.tick_interval() {
                let rem = interval.saturating_sub(now.saturating_duration_since(inst.last_tick));
                best = Some(best.map_or(rem, |cur| cur.min(rem)));
            }
        }
        best
    }

    pub fn on_pointer_move_global(&mut self, pos: Point<f64, Logical>, theme: &Theme) -> bool {
        if !self.is_visible() {
            return false;
        }
        let mut any_changed = false;
        let tile_size = self.config.size as f32;
        for (inst, rect) in self.instances.iter_mut().zip(self.tile_rects.iter()) {
            let ev = DockappPointerEvent {
                kind: DOCKAPP_POINTER_MOVE_GLOBAL,
                button: 0,
                local_x: (pos.x - rect.loc.x as f64) as f32,
                local_y: (pos.y - rect.loc.y as f64) as f32,
                global_x: pos.x as f32,
                global_y: pos.y as f32,
                tile_x: rect.loc.x as f32,
                tile_y: rect.loc.y as f32,
                tile_size,
                scroll_y: 0.0,
            };
            if inst.on_pointer(ev) {
                inst.render_tile(theme, self.config.size);
                any_changed = true;
            }
        }
        any_changed
    }

    pub fn on_pointer_click(
        &mut self,
        tile_idx: usize,
        local: Point<f64, Logical>,
        global: Point<f64, Logical>,
        button: u32,
        theme: &Theme,
    ) -> bool {
        let (Some(inst), Some(&rect)) =
            (self.instances.get_mut(tile_idx), self.tile_rects.get(tile_idx))
        else {
            return false;
        };
        let ev = DockappPointerEvent {
            kind: DOCKAPP_POINTER_CLICK,
            button,
            local_x: local.x as f32,
            local_y: local.y as f32,
            global_x: global.x as f32,
            global_y: global.y as f32,
            tile_x: rect.loc.x as f32,
            tile_y: rect.loc.y as f32,
            tile_size: self.config.size as f32,
            scroll_y: 0.0,
        };
        if inst.on_pointer(ev) {
            inst.render_tile(theme, self.config.size);
            true
        } else {
            false
        }
    }

    pub fn on_pointer_scroll(
        &mut self,
        tile_idx: usize,
        local: Point<f64, Logical>,
        global: Point<f64, Logical>,
        scroll_y: f32,
        theme: &Theme,
    ) -> bool {
        let (Some(inst), Some(&rect)) =
            (self.instances.get_mut(tile_idx), self.tile_rects.get(tile_idx))
        else {
            return false;
        };
        let ev = DockappPointerEvent {
            kind: DOCKAPP_POINTER_SCROLL,
            button: 0,
            local_x: local.x as f32,
            local_y: local.y as f32,
            global_x: global.x as f32,
            global_y: global.y as f32,
            tile_x: rect.loc.x as f32,
            tile_y: rect.loc.y as f32,
            tile_size: self.config.size as f32,
            scroll_y,
        };
        if inst.on_pointer(ev) {
            inst.render_tile(theme, self.config.size);
            true
        } else {
            false
        }
    }

    pub fn set_runtime_placement(&mut self, output_index: usize, pos: DockPosition) {
        self.output_index = output_index;
        self.position = pos;
    }
}

fn resolve_dock_font(rc: &RcXml, theme: &Theme, default_font: &FontRenderer) -> FontRenderer {
    let preferred = theme
        .dockapp
        .font_name
        .as_deref()
        .or_else(|| rc.font_dockapp.as_ref().map(|f| f.family.as_str()));
    if let Some(fam) = preferred {
        if !fam.is_empty() && !fam.eq_ignore_ascii_case(&rc.font_active_window.family) {
            return FontRenderer::load(Some(fam));
        }
    }
    default_font.clone()
}
