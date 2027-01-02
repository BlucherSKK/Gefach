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
    DEFAULT_DOCKAPP_SIZE, DockAnchor, DockBehavior, DockEdge, DockPanelConfig, DockPosition,
    DockappEntryConfig, DockappsConfig, MAX_DOCKAPP_SIZE, MIN_DOCKAPP_SIZE, normalize_dockapp_name,
};
pub use layout::{
    OutputDockInsets, dock_anchor_point, dock_rect_for, dock_snap_edge, follow_stacked_outer,
    nearest_dock_position, nearest_free_dock_position, relocate_outer_for_usable_change,
    relocate_outer_for_usable_change_edges, reserve_dock_insets, reserve_dock_usable_area,
    shift_rect_into_usable, tile_rect_at,
};
use runtime::{DockappInstance, DockappWorkerPool};

#[derive(Debug, Clone, Copy)]
pub struct DockDragState {
    pub dock_idx: usize,
    pub start_cursor: Point<f64, Logical>,
    pub start_dock_loc: Point<i32, Logical>,
    pub candidate_output: usize,
    pub candidate_pos: DockPosition,
    pub target_rect: Rectangle<i32, Logical>,
    pub has_candidate: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct PendingDockPress {
    pub dock_idx: usize,
    pub tile_idx: usize,
    pub local: Point<f64, Logical>,
    pub press_pos: Point<f64, Logical>,
    pub button: u32,
}

pub struct DockPanel {
    /// 1-based dock index from configuration (for warning logs).
    pub config_index: usize,
    pub config: DockPanelConfig,
    pub output_index: usize,
    pub position: DockPosition,
    pub dock_rect: Rectangle<i32, Logical>,
    pub tile_rects: Vec<Rectangle<i32, Logical>>,
    pub suppressed: bool,
    pub config_conflict: bool,
    warned_overlap_with: Option<usize>,
    instances: Vec<DockappInstance>,
}

impl DockPanel {
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    pub fn is_visible(&self) -> bool {
        !self.suppressed
            && !self.config_conflict
            && !self.instances.is_empty()
            && self.dock_rect.size.w > 0
            && self.dock_rect.size.h > 0
    }

    pub fn tile_buffers(&self) -> impl Iterator<Item = (&PixelBuffer, Rectangle<i32, Logical>)> {
        self.instances
            .iter()
            .zip(self.tile_rects.iter())
            .filter_map(|(inst, &rect)| inst.cached_buffer.as_ref().map(|buf| (buf, rect)))
    }
}

pub struct DockappManager {
    pub config: DockappsConfig,
    pub panels: Vec<DockPanel>,
    pool: Option<DockappWorkerPool>,
    next_instance_id: u64,
    epoch: Instant,
    initial_layout_done: bool,
    pzdc_active: bool,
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
            panels: Vec::new(),
            pool: None,
            next_instance_id: 1,
            epoch: Instant::now(),
            initial_layout_done: false,
            pzdc_active: false,
        }
    }

    pub fn clear(&mut self) {
        // Destroy all module instances first so they stop submitting tasks,
        // then join worker threads before LoadedLibrary::drop calls dlclose().
        for panel in &mut self.panels {
            for inst in &mut panel.instances {
                inst.shutdown_instance();
            }
        }
        if let Some(mut pool) = self.pool.take() {
            pool.shutdown();
        }
        self.panels.clear();
        self.initial_layout_done = false;
        self.pzdc_active = false;
    }

    pub fn load_from_config(&mut self, rc: &RcXml, theme: &Theme, default_font: &FontRenderer) {
        self.clear();
        self.config = rc.dockapps.clone();
        let panel_configs = rc.dockapps.resolved_docks();
        if panel_configs.is_empty() {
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
        let mut panels = Vec::new();
        for (idx, panel_cfg) in panel_configs.into_iter().enumerate() {
            let mut loaded = Vec::new();
            for entry in &panel_cfg.items {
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
                    panel_cfg.size,
                ) {
                    Some(inst) => loaded.push(inst),
                    None => warn!("Skipping dockapp '{}' (not found or incompatible)", entry.name),
                }
            }
            if !loaded.is_empty() {
                panels.push(DockPanel {
                    config_index: idx + 1,
                    position: panel_cfg.position,
                    config: panel_cfg,
                    output_index: 0,
                    dock_rect: Rectangle::new(Point::new(0, 0), Size::new(0, 0)),
                    tile_rects: Vec::new(),
                    suppressed: false,
                    config_conflict: false,
                    warned_overlap_with: None,
                    instances: loaded,
                });
            }
        }
        drop(tx);
        if panels.is_empty() {
            let mut pool = pool;
            pool.shutdown();
            return;
        }
        self.panels = panels;
        self.pool = Some(pool);
    }

    pub fn update_theme(&mut self, rc: &RcXml, theme: &Theme, default_font: &FontRenderer) {
        if self.panels.is_empty() {
            return;
        }
        let dock_font = resolve_dock_font(rc, theme, default_font);
        let default_font_size =
            rc.font_dockapp.as_ref().map(|f| f.size).unwrap_or(rc.font_active_window.size);
        for panel in &mut self.panels {
            let tile_size = panel.config.size;
            for inst in &mut panel.instances {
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
    }

    pub fn len(&self) -> usize {
        self.panels.iter().filter(|p| !p.config_conflict).map(|p| p.instances.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.panels.iter().all(|p| p.config_conflict || p.instances.is_empty())
    }

    pub fn is_visible(&self) -> bool {
        self.panels.iter().any(DockPanel::is_visible)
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
        if outputs.is_empty() {
            for panel in &mut self.panels {
                panel.dock_rect = Rectangle::new(Point::new(0, 0), Size::new(0, 0));
                panel.tile_rects.clear();
            }
            return;
        }
        let mut occupied: Vec<(usize, DockPosition, usize)> = Vec::new();
        for idx in 0..self.panels.len() {
            if self.panels[idx].config_conflict || self.panels[idx].instances.is_empty() {
                self.panels[idx].dock_rect = Rectangle::new(Point::new(0, 0), Size::new(0, 0));
                self.panels[idx].tile_rects.clear();
                continue;
            }
            let chosen = if self.initial_layout_done
                && !self.panels[idx].suppressed
                && self.panels[idx].output_index < outputs.len()
                && outputs[self.panels[idx].output_index].1
            {
                self.panels[idx].output_index
            } else {
                select_output_index(outputs, self.panels[idx].config.output.as_deref())
            };
            let pos = self.panels[idx].position;
            if let Some((_, _, first_idx)) =
                occupied.iter().copied().find(|(oi, p, _)| *oi == chosen && *p == pos)
            {
                let first_num = self.panels[first_idx].config_index;
                let second_num = self.panels[idx].config_index;
                let should_warn = self.panels[idx].warned_overlap_with != Some(first_idx);
                self.panels[idx].dock_rect = Rectangle::new(Point::new(0, 0), Size::new(0, 0));
                self.panels[idx].tile_rects.clear();
                self.panels[idx].suppressed = true;
                self.panels[idx].warned_overlap_with = Some(first_idx);
                if !self.initial_layout_done {
                    self.panels[idx].config_conflict = true;
                    for inst in &mut self.panels[idx].instances {
                        inst.shutdown_instance();
                    }
                    self.panels[idx].instances.clear();
                }
                if should_warn {
                    warn!(
                        "Dock #{first_num} overlaps dock #{second_num} at '{}' on '{}': choose another position (dock #{second_num} hidden)",
                        pos.as_str(),
                        outputs[chosen].0,
                    );
                }
                continue;
            }
            let base_area = outputs[chosen].3;
            let panel = &mut self.panels[idx];
            panel.suppressed = false;
            panel.warned_overlap_with = None;
            panel.output_index = chosen;
            panel.dock_rect = dock_rect_for(
                base_area,
                panel.position,
                panel.instances.len(),
                panel.config.size,
                panel.config.gap,
            );
            panel.tile_rects = (0..panel.instances.len())
                .map(|i| {
                    tile_rect_at(
                        panel.dock_rect,
                        panel.position.edge,
                        i,
                        panel.config.size,
                        panel.config.gap,
                    )
                })
                .collect();
            occupied.push((chosen, panel.position, idx));
        }
        self.initial_layout_done = true;
    }

    /// Select outputs by config (used during initial setup or reconfigure).
    pub fn reset_output_from_config(
        &mut self,
        outputs: &[(String, bool, bool, Rectangle<i32, Logical>)],
    ) {
        for panel in &mut self.panels {
            panel.output_index = select_output_index(outputs, panel.config.output.as_deref());
            panel.suppressed = false;
            panel.warned_overlap_with = None;
        }
        self.initial_layout_done = false;
        self.recompute_layout(outputs);
    }

    pub fn reserved_insets_for_output(&self, output_idx: usize) -> OutputDockInsets {
        let mut insets = OutputDockInsets::default();
        for panel in &self.panels {
            if !panel.is_visible()
                || panel.output_index != output_idx
                || !panel.config.behavior.reserves()
            {
                continue;
            }
            let res = panel.config.resistance.max(0);
            let total = panel.config.size.max(0).saturating_add(res);
            match panel.position.edge {
                DockEdge::Top => {
                    insets.top = insets.top.max(total);
                    insets.resist_top = insets.resist_top.max(res);
                }
                DockEdge::Bottom => {
                    insets.bottom = insets.bottom.max(total);
                    insets.resist_bottom = insets.resist_bottom.max(res);
                }
                DockEdge::Left => {
                    insets.left = insets.left.max(total);
                    insets.resist_left = insets.resist_left.max(res);
                }
                DockEdge::Right => {
                    insets.right = insets.right.max(total);
                    insets.resist_right = insets.resist_right.max(res);
                }
            }
        }
        insets
    }

    pub fn is_position_occupied_by_other(
        &self,
        output_idx: usize,
        pos: DockPosition,
        exclude_dock_idx: usize,
    ) -> bool {
        self.panels.iter().enumerate().any(|(idx, panel)| {
            idx != exclude_dock_idx
                && panel.is_visible()
                && panel.output_index == output_idx
                && panel.position == pos
        })
    }

    pub fn tile_buffers(&self) -> impl Iterator<Item = (&PixelBuffer, Rectangle<i32, Logical>)> {
        self.panels.iter().filter(|p| p.is_visible()).flat_map(DockPanel::tile_buffers)
    }

    pub fn panel_tile_buffers(
        &self,
        dock_idx: usize,
    ) -> impl Iterator<Item = (&PixelBuffer, Rectangle<i32, Logical>)> {
        self.panels.get(dock_idx).into_iter().flat_map(DockPanel::tile_buffers)
    }

    pub fn hit_test_panel(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(usize, usize, Point<f64, Logical>)> {
        for (dock_idx, panel) in self.panels.iter().enumerate() {
            if !panel.is_visible() {
                continue;
            }
            for (tile_idx, rect) in panel.tile_rects.iter().enumerate() {
                if rect.contains_f64(pos) {
                    return Some((
                        dock_idx,
                        tile_idx,
                        Point::new(pos.x - rect.loc.x as f64, pos.y - rect.loc.y as f64),
                    ));
                }
            }
        }
        None
    }

    pub fn hit_test(&self, pos: Point<f64, Logical>) -> Option<(usize, Point<f64, Logical>)> {
        self.hit_test_panel(pos).map(|(_, tile_idx, local)| (tile_idx, local))
    }

    /// Advance every visible dockapp. Returns the output indices whose panels
    /// changed, so the compositor can repaint only those outputs.
    pub fn tick(&mut self, now: Instant, theme: &Theme) -> Vec<usize> {
        if self.panels.is_empty() || self.pzdc_active {
            return Vec::new();
        }
        let mut dirty_outputs = Vec::new();
        let mut mark_output = |idx: usize| {
            if !dirty_outputs.contains(&idx) {
                dirty_outputs.push(idx);
            }
        };
        if let Some(ref pool) = self.pool {
            while let Ok(res) = pool.result_rx.try_recv() {
                'search: for panel in &mut self.panels {
                    if let Some(inst) = panel.instances.iter_mut().find(|i| i.id == res.instance_id)
                    {
                        if inst.on_task_result(res.task_id, &res.data) {
                            mark_output(panel.output_index);
                        }
                        break 'search;
                    }
                }
            }
        }
        let now_ms = now.saturating_duration_since(self.epoch).as_millis() as u64;
        for panel in &mut self.panels {
            if panel.suppressed || panel.config_conflict {
                continue;
            }
            let tile_size = panel.config.size;
            let mut panel_changed = false;
            for inst in &mut panel.instances {
                if inst.tick(now, now_ms) {
                    panel_changed = true;
                }
                if inst.is_dirty() {
                    inst.render_tile(theme, tile_size);
                    panel_changed = true;
                }
            }
            if panel_changed {
                mark_output(panel.output_index);
            }
        }
        dirty_outputs
    }

    pub fn next_tick_wait(&self, now: Instant) -> Option<Duration> {
        if self.pzdc_active {
            return None;
        }
        let mut best: Option<Duration> = None;
        for panel in &self.panels {
            if panel.suppressed || panel.config_conflict {
                continue;
            }
            for inst in &panel.instances {
                if let Some(interval) = inst.tick_interval() {
                    let rem =
                        interval.saturating_sub(now.saturating_duration_since(inst.last_tick));
                    best = Some(best.map_or(rem, |cur| cur.min(rem)));
                }
            }
        }
        best
    }

    pub fn on_pointer_move_global_rects(
        &mut self,
        pos: Point<f64, Logical>,
        theme: &Theme,
    ) -> Vec<Rectangle<i32, Logical>> {
        if self.pzdc_active {
            return Vec::new();
        }
        let mut dirty = Vec::new();
        for panel in &mut self.panels {
            if !panel.is_visible() {
                continue;
            }
            let mut panel_changed = false;
            let tile_size = panel.config.size as f32;
            for (inst, rect) in panel.instances.iter_mut().zip(panel.tile_rects.iter()) {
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
                    inst.render_tile(theme, panel.config.size);
                    panel_changed = true;
                }
            }
            if panel_changed {
                dirty.push(panel.dock_rect);
            }
        }
        dirty
    }

    pub fn on_pointer_move_global(&mut self, pos: Point<f64, Logical>, theme: &Theme) -> bool {
        !self.on_pointer_move_global_rects(pos, theme).is_empty()
    }

    pub fn on_pointer_click_panel(
        &mut self,
        dock_idx: usize,
        tile_idx: usize,
        local: Point<f64, Logical>,
        global: Point<f64, Logical>,
        button: u32,
        theme: &Theme,
    ) -> bool {
        if self.pzdc_active {
            return false;
        }
        let Some(panel) = self.panels.get_mut(dock_idx) else {
            return false;
        };
        let (Some(inst), Some(&rect)) =
            (panel.instances.get_mut(tile_idx), panel.tile_rects.get(tile_idx))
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
            tile_size: panel.config.size as f32,
            scroll_y: 0.0,
        };
        if inst.on_pointer(ev) {
            inst.render_tile(theme, panel.config.size);
            true
        } else {
            false
        }
    }

    pub fn on_pointer_click(
        &mut self,
        tile_idx: usize,
        local: Point<f64, Logical>,
        global: Point<f64, Logical>,
        button: u32,
        theme: &Theme,
    ) -> bool {
        self.on_pointer_click_panel(0, tile_idx, local, global, button, theme)
    }

    pub fn on_pointer_scroll_panel(
        &mut self,
        dock_idx: usize,
        tile_idx: usize,
        local: Point<f64, Logical>,
        global: Point<f64, Logical>,
        scroll_y: f32,
        theme: &Theme,
    ) -> bool {
        if self.pzdc_active {
            return false;
        }
        let Some(panel) = self.panels.get_mut(dock_idx) else {
            return false;
        };
        let (Some(inst), Some(&rect)) =
            (panel.instances.get_mut(tile_idx), panel.tile_rects.get(tile_idx))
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
            tile_size: panel.config.size as f32,
            scroll_y,
        };
        if inst.on_pointer(ev) {
            inst.render_tile(theme, panel.config.size);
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
        self.on_pointer_scroll_panel(0, tile_idx, local, global, scroll_y, theme)
    }

    pub fn set_panel_placement(&mut self, dock_idx: usize, output_index: usize, pos: DockPosition) {
        if let Some(panel) = self.panels.get_mut(dock_idx) {
            panel.output_index = output_index;
            panel.position = pos;
        }
    }

    pub fn set_runtime_placement(&mut self, output_index: usize, pos: DockPosition) {
        self.set_panel_placement(0, output_index, pos);
    }

    /// Enter/leave PZDCguard: pass the host texture to every dockapp, redraw
    /// each tile once and freeze normal ticks/pointer input while active.
    pub fn set_pzdc_guard(
        &mut self,
        active: bool,
        theme: &Theme,
        texture: Option<(&[u8], u32, u32)>,
    ) -> bool {
        let changed = self.pzdc_active != active;
        self.pzdc_active = active;
        let texture = if active {
            texture
        } else {
            None
        };
        for panel in &mut self.panels {
            for inst in &mut panel.instances {
                inst.set_pzdc_mode(active, texture);
                inst.render_tile(theme, panel.config.size);
            }
        }
        changed && !self.panels.is_empty()
    }

    pub fn is_pzdc_active(&self) -> bool {
        self.pzdc_active
    }

    #[cfg(test)]
    pub(crate) fn add_test_panel(
        &mut self,
        dock_rect: Rectangle<i32, Logical>,
        tile_rects: Vec<Rectangle<i32, Logical>>,
        behavior: DockBehavior,
    ) {
        let instances = tile_rects
            .iter()
            .enumerate()
            .map(|(i, _)| runtime::test_support::test_instance(i as u64 + 1, "test"))
            .collect();
        self.panels.push(DockPanel {
            config_index: 1,
            config: DockPanelConfig {
                behavior,
                size: dock_rect.size.w.min(dock_rect.size.h).max(1),
                ..Default::default()
            },
            output_index: 0,
            position: DockPosition::default(),
            dock_rect,
            tile_rects,
            suppressed: false,
            config_conflict: false,
            warned_overlap_with: None,
            instances,
        });
    }
}

fn select_output_index(
    outputs: &[(String, bool, bool, Rectangle<i32, Logical>)],
    target: Option<&str>,
) -> usize {
    if let Some(target) = target {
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

#[cfg(test)]
mod pzdc_tests {
    use super::*;
    use crate::types::{Point, Rectangle, Size};

    #[test]
    fn pzdc_guard_redraws_all_tiles_and_freezes_dockapp_input() {
        let mut mgr = DockappManager::new();
        let tile = Rectangle::new(Point::new(10, 20), Size::new(32, 32));
        let tile2 = Rectangle::new(Point::new(50, 20), Size::new(32, 32));
        mgr.add_test_panel(tile, vec![tile, tile2], DockBehavior::Above);
        let theme = Theme::default();
        let texture = [0u8; 4 * 4 * 4];
        assert!(mgr.set_pzdc_guard(true, &theme, Some((&texture, 4, 4))));
        assert!(mgr.is_pzdc_active());
        assert!(mgr.panels[0].instances[0].cached_buffer.is_some());
        assert!(mgr.panels[0].instances[1].cached_buffer.is_some());
        assert!(mgr.tick(Instant::now(), &theme).is_empty());
        assert!(mgr.next_tick_wait(Instant::now()).is_none());
        assert!(mgr.on_pointer_move_global_rects(Point::new(10.0, 20.0), &theme).is_empty());
        assert!(!mgr.on_pointer_click_panel(
            0,
            0,
            Point::new(0.0, 0.0),
            Point::new(10.0, 20.0),
            1,
            &theme,
        ));
        assert!(!mgr.on_pointer_scroll_panel(
            0,
            0,
            Point::new(0.0, 0.0),
            Point::new(10.0, 20.0),
            1.0,
            &theme,
        ));
        assert!(mgr.set_pzdc_guard(false, &theme, None));
        assert!(!mgr.is_pzdc_active());
        assert!(!mgr.set_pzdc_guard(false, &theme, None), "already normal");
    }
}
