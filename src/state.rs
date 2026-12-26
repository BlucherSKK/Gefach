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
//! Central compositor state (`GefachState`) and action execution logic.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use smithay::desktop::{LayerSurface, PopupManager, Window, layer_map_for_output};
use smithay::input::keyboard::{KeyboardHandle, Layout, XkbConfig};
use smithay::input::pointer::{CursorIcon, PointerHandle};
use smithay::input::{Seat, SeatState};
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge as XdgResizeEdge;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::reexports::wayland_server::backend::ClientData;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::compositor::{CompositorClientState, CompositorState};
use smithay::wayland::cursor_shape::CursorShapeManagerState;
use smithay::wayland::dmabuf::DmabufState;
use smithay::wayland::foreign_toplevel_list::ForeignToplevelListState;
use smithay::wayland::fractional_scale::FractionalScaleManagerState;
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::pointer_constraints::PointerConstraintsState;
use smithay::wayland::relative_pointer::RelativePointerManagerState;
use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::selection::ext_data_control::DataControlState as ExtDataControlState;
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::selection::wlr_data_control::DataControlState as WlrDataControlState;
use smithay::wayland::session_lock::{LockSurface, SessionLockManagerState};
use smithay::wayland::shell::kde::decoration::KdeDecorationState;
use smithay::wayland::shell::wlr_layer::{Layer, WlrLayerShellState};
use smithay::wayland::shell::xdg::XdgShellState;
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::shm::ShmState;
use smithay::wayland::single_pixel_buffer::SinglePixelBufferState;
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::xdg_activation::XdgActivationState;
use tracing::{debug, info};
use wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeDecoMode;

use crate::actions::Action;
use crate::config::keybind::Modifiers;
use crate::config::rcxml::{KeyboardLayoutConfig, PlacementPolicy, RcXml};
use crate::config::session::{apply_environment, spawn_async};
use crate::config::{ensure_user_config_initialized, find_config_file};
use crate::cycle::{CycleEntry, CycleState};
use crate::input::cursor::CursorManager;
use crate::ipc::{LayoutIpcServer, LayoutSnapshot};
use crate::menu::{MenuConfig, OpenMenu};
use crate::output::OutputState;
use crate::output::layout::{clamp_pointer_to_outputs, layout_bounding_box, output_index_at};
use crate::output::wlr_output_mgmt::{
    OutputManagementState, PendingHeadConfig, notify_output_managers,
};
use crate::protocols::screencopy::ScreencopyState;
use crate::theme::Theme;
use crate::theme::font::FontRenderer;
use crate::view::placement::place_window;
use crate::view::snap::{
    SnapEdge, apply_screen_edge_resistance, detect_snap_edge, outer_to_client_rect,
    region_outer_geometry, snap_outer_geometry,
};
use crate::view::ssd::{ResizeEdge, SsdPart, hit_test_ssd};
use crate::view::{MaximizeState, StackingLayer, View};
use crate::workspace::WorkspaceManager;

#[derive(Default)]
pub struct GefachClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for GefachClientState {
    fn initialized(&self, _client_id: smithay::reexports::wayland_server::backend::ClientId) {}
    fn disconnected(
        &self,
        _client_id: smithay::reexports::wayland_server::backend::ClientId,
        _reason: smithay::reexports::wayland_server::backend::DisconnectReason,
    ) {
    }
}

#[derive(Debug, Clone)]
pub struct InteractiveMove {
    pub view_id: u64,
    pub start_cursor: Point<f64, Logical>,
    pub start_location: Point<i32, Logical>,
    pub pending_snap: Option<SnapEdge>,
}

#[derive(Debug, Clone)]
pub struct InteractiveResize {
    pub view_id: u64,
    pub edges: ResizeEdge,
    pub start_cursor: Point<f64, Logical>,
    pub start_client: Rectangle<i32, Logical>,
}

#[derive(Debug, Clone)]
pub struct PendingButtonPress {
    pub button: crate::config::mousebind::MouseButton,
    pub modifiers: crate::config::keybind::Modifiers,
    pub context: crate::config::mousebind::MouseContext,
    pub view_id: Option<u64>,
    pub press_pos: Point<f64, Logical>,
    pub press_time: Instant,
    pub drag_started: bool,
}

pub struct GefachState {
    pub display_handle: DisplayHandle,
    pub running: bool,
    pub socket_name: String,

    // CLI options
    pub config_file: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub merge_config: bool,
    pub primary_client_pid: Option<u32>,

    // Config, theme, fonts
    pub rc: RcXml,
    pub theme: Theme,
    pub menu_config: MenuConfig,
    pub font: FontRenderer,

    // Desktop state
    pub outputs: Vec<OutputState>,
    pub views: Vec<View>,
    pub next_view_id: u64,
    pub active_view_id: Option<u64>,
    pub workspaces: WorkspaceManager,
    pub open_menu: Option<OpenMenu>,
    pub cycle: Option<CycleState>,
    pub keybinds_inhibited: bool,
    pub cascade_counter: usize,

    // Keyboard layout & modifier-chord tracking
    pub active_layout_index: usize,
    pub mod_chord_peak: Modifiers,
    pub mod_chord_dirty: bool,
    pub layout_ipc: Option<LayoutIpcServer>,

    // Interactive grabs & pointer state
    pub cursor_pos: Point<f64, Logical>,
    pub cursor_icon: CursorIcon,
    pub cursor_hidden: bool,
    pub cursor_last_activity: Instant,
    pub cursor_manager: CursorManager,
    pub interactive_move: Option<InteractiveMove>,
    pub interactive_resize: Option<InteractiveResize>,
    pub snap_preview: Option<Rectangle<i32, Logical>>,
    pub pending_press: Option<PendingButtonPress>,
    pub last_click: Option<(
        crate::config::mousebind::MouseButton,
        crate::config::mousebind::MouseContext,
        Instant,
        Point<f64, Logical>,
    )>,
    pub last_hover_view: Option<u64>,

    // Session lock
    pub session_locked: bool,
    pub lock_surfaces: HashMap<String, LockSurface>,

    // Backend callbacks (set by DRM backend to trigger VT switch or mode change)
    pub pending_vt_switch: Option<i32>,
    pub pending_reconfigure: bool,
    pub pending_output_reconfig: bool,

    // Pending initial configures / popups
    pub popups: PopupManager,

    // Wayland protocol states
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub kde_decoration_state: KdeDecorationState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<GefachState>,
    pub seat: Seat<GefachState>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub wlr_data_control_state: WlrDataControlState,
    pub ext_data_control_state: ExtDataControlState,
    pub viewporter_state: ViewporterState,
    pub fractional_scale_state: FractionalScaleManagerState,
    pub single_pixel_buffer_state: SinglePixelBufferState,
    pub xdg_activation_state: XdgActivationState,
    pub foreign_toplevel_list_state: ForeignToplevelListState,
    pub session_lock_state: SessionLockManagerState,
    pub relative_pointer_state: RelativePointerManagerState,
    pub pointer_constraints_state: PointerConstraintsState,
    pub cursor_shape_state: CursorShapeManagerState,
    pub dmabuf_state: Option<DmabufState>,
    pub output_mgmt: OutputManagementState,
    pub screencopy: ScreencopyState,

    // Pending decorations mode requests before view registration
    pub pending_kde_deco_modes: HashMap<String, KdeDecoMode>,
    pub clock_start: Instant,
}

impl GefachState {
    pub fn new(
        display_handle: DisplayHandle,
        socket_name: String,
        config_file: Option<PathBuf>,
        config_dir: Option<PathBuf>,
        merge_config: bool,
    ) -> Self {
        if config_file.is_none() {
            ensure_user_config_initialized(config_dir.as_deref());
        }
        let rc_path = config_file
            .clone()
            .or_else(|| find_config_file("rc.xml", config_dir.as_deref(), merge_config));
        let rc = rc_path.as_deref().map(RcXml::load_from_path).unwrap_or_default();
        apply_environment(&rc.environment);

        let theme = Theme::load(rc.theme_name.as_deref(), config_dir.as_deref(), merge_config);
        let menu_path = find_config_file("menu.xml", config_dir.as_deref(), merge_config);
        let menu_config = MenuConfig::load_from_path(menu_path.as_deref());
        let font = FontRenderer::load(Some(&rc.font_active_window.family));
        let workspaces = WorkspaceManager::new(&rc);

        let compositor_state = CompositorState::new::<Self>(&display_handle);
        let xdg_shell_state = XdgShellState::new::<Self>(&display_handle);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&display_handle);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&display_handle);
        let kde_default = if rc.server_side_deco {
            KdeDecoMode::Server
        } else {
            KdeDecoMode::Client
        };
        let kde_decoration_state = KdeDecorationState::new::<Self>(&display_handle, kde_default);
        let shm_state = ShmState::new::<Self>(&display_handle, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&display_handle);
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&display_handle, "seat0");

        let layout_str = build_xkb_layout_string(&rc.keyboard_layouts);
        let xkb = XkbConfig {
            layout: &layout_str,
            ..Default::default()
        };
        let _ = seat.add_keyboard(xkb, rc.repeat_delay.max(50), rc.repeat_rate.max(1));
        seat.add_pointer();

        let data_device_state = DataDeviceState::new::<Self>(&display_handle);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&display_handle);
        let wlr_data_control_state = WlrDataControlState::new::<Self, _>(
            &display_handle,
            Some(&primary_selection_state),
            |_| true,
        );
        let ext_data_control_state = ExtDataControlState::new::<Self, _>(
            &display_handle,
            Some(&primary_selection_state),
            |_| true,
        );
        let viewporter_state = ViewporterState::new::<Self>(&display_handle);
        let fractional_scale_state = FractionalScaleManagerState::new::<Self>(&display_handle);
        let single_pixel_buffer_state = SinglePixelBufferState::new::<Self>(&display_handle);
        let xdg_activation_state = XdgActivationState::new::<Self>(&display_handle);
        let foreign_toplevel_list_state = ForeignToplevelListState::new::<Self>(&display_handle);
        let session_lock_state = SessionLockManagerState::new::<Self, _>(&display_handle, |_| true);
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(&display_handle);
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(&display_handle);
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&display_handle);
        let output_mgmt = OutputManagementState::new(&display_handle);
        let screencopy = ScreencopyState::new(&display_handle);

        Self {
            display_handle,
            running: true,
            socket_name,
            config_file,
            config_dir,
            merge_config,
            primary_client_pid: None,
            rc,
            theme,
            menu_config,
            font,
            outputs: Vec::new(),
            views: Vec::new(),
            next_view_id: 1,
            active_view_id: None,
            workspaces,
            open_menu: None,
            cycle: None,
            keybinds_inhibited: false,
            cascade_counter: 0,
            active_layout_index: 0,
            mod_chord_peak: Modifiers::empty(),
            mod_chord_dirty: false,
            layout_ipc: None,
            cursor_pos: Point::from((640.0, 360.0)),
            cursor_icon: CursorIcon::Default,
            cursor_hidden: false,
            cursor_last_activity: Instant::now(),
            cursor_manager: CursorManager::new(),
            interactive_move: None,
            interactive_resize: None,
            snap_preview: None,
            pending_press: None,
            last_click: None,
            last_hover_view: None,
            session_locked: false,
            lock_surfaces: HashMap::new(),
            pending_vt_switch: None,
            pending_reconfigure: false,
            pending_output_reconfig: false,
            popups: PopupManager::default(),
            compositor_state,
            xdg_shell_state,
            layer_shell_state,
            xdg_decoration_state,
            kde_decoration_state,
            shm_state,
            output_manager_state,
            seat_state,
            seat,
            data_device_state,
            primary_selection_state,
            wlr_data_control_state,
            ext_data_control_state,
            viewporter_state,
            fractional_scale_state,
            single_pixel_buffer_state,
            xdg_activation_state,
            foreign_toplevel_list_state,
            session_lock_state,
            relative_pointer_state,
            pointer_constraints_state,
            cursor_shape_state,
            dmabuf_state: None,
            output_mgmt,
            screencopy,
            pending_kde_deco_modes: HashMap::new(),
            clock_start: Instant::now(),
        }
    }

    pub fn keyboard(&self) -> Option<KeyboardHandle<Self>> {
        self.seat.get_keyboard()
    }

    pub fn pointer(&self) -> Option<PointerHandle<Self>> {
        self.seat.get_pointer()
    }

    pub fn now_msec(&self) -> u32 {
        self.clock_start.elapsed().as_millis() as u32
    }

    pub fn enabled_output_rects(&self) -> Vec<Rectangle<i32, Logical>> {
        self.outputs.iter().filter(|o| o.enabled).map(|o| o.logical_geometry()).collect()
    }

    pub fn total_layout_bounds(&self) -> Rectangle<i32, Logical> {
        layout_bounding_box(&self.enabled_output_rects())
    }

    pub fn output_index_at_point(&self, pt: Point<f64, Logical>) -> Option<usize> {
        let enabled_indices: Vec<usize> =
            self.outputs.iter().enumerate().filter(|(_, o)| o.enabled).map(|(i, _)| i).collect();
        let rects: Vec<Rectangle<i32, Logical>> =
            enabled_indices.iter().map(|&i| self.outputs[i].logical_geometry()).collect();
        let rel = output_index_at(pt, &rects)?;
        enabled_indices.get(rel).copied()
    }

    pub fn primary_output_index(&self) -> Option<usize> {
        self.outputs
            .iter()
            .position(|o| o.enabled && o.primary)
            .or_else(|| self.outputs.iter().position(|o| o.enabled))
    }

    pub fn active_output_index(&self) -> Option<usize> {
        if let Some(vid) = self.active_view_id {
            if let Some(v) = self.views.iter().find(|v| v.id == vid) {
                let g = v.client_geometry();
                let center = Point::<f64, Logical>::from((
                    g.loc.x as f64 + g.size.w as f64 * 0.5,
                    g.loc.y as f64 + g.size.h as f64 * 0.5,
                ));
                if let Some(idx) = self.output_index_at_point(center) {
                    return Some(idx);
                }
            }
        }
        self.output_index_at_point(self.cursor_pos).or_else(|| self.primary_output_index())
    }

    pub fn usable_area_at(&self, pt: Point<f64, Logical>) -> Rectangle<i32, Logical> {
        if let Some(idx) = self.output_index_at_point(pt) {
            self.outputs[idx].usable_area
        } else {
            Rectangle::new(Point::from((0, 0)), Size::from((1280, 720)))
        }
    }

    pub fn clamp_cursor(&mut self, proposed: Point<f64, Logical>) -> Point<f64, Logical> {
        let rects = self.enabled_output_rects();
        let clamped = clamp_pointer_to_outputs(proposed, &rects);
        self.cursor_pos = clamped;
        self.cursor_last_activity = Instant::now();
        self.cursor_hidden = false;
        clamped
    }

    /// Recompute layout bounds & usable area for all outputs, and notify `zwlr_output_manager_v1`.
    pub fn refresh_outputs_and_notify(&mut self) {
        let rc = self.rc.clone();
        for out in &mut self.outputs {
            out.apply_state_to_smithay();
            let mut layer_map = layer_map_for_output(&out.output);
            layer_map.arrange();
            let non_excl = layer_map.non_exclusive_zone();
            drop(layer_map);

            let mut usable = if non_excl.size.w > 0 && non_excl.size.h > 0 {
                Rectangle::new(
                    Point::from((out.position.x + non_excl.loc.x, out.position.y + non_excl.loc.y)),
                    non_excl.size,
                )
            } else {
                out.logical_geometry()
            };
            for m in &rc.margins {
                let applies = match &m.output {
                    None => true,
                    Some(target) => target.eq_ignore_ascii_case(&out.name),
                };
                if applies {
                    usable.loc.x += m.left;
                    usable.loc.y += m.top;
                    usable.size.w = (usable.size.w - m.left - m.right).max(1);
                    usable.size.h = (usable.size.h - m.top - m.bottom).max(1);
                }
            }
            out.usable_area = usable;
        }
        let cur = self.cursor_pos;
        let _ = self.clamp_cursor(cur);
        notify_output_managers(self);
    }

    /// Apply a `zwlr_output_configuration_v1` request from `wlr-randr` or similar tools.
    pub fn apply_output_configuration(&mut self, configs: Vec<PendingHeadConfig>) -> bool {
        let mut any_changed = false;
        for cfg in configs {
            let Some(out) = self.outputs.iter_mut().find(|o| o.name == cfg.output_name) else {
                return false;
            };
            out.enabled = cfg.enabled;
            if cfg.enabled {
                if let Some(m) = cfg.mode {
                    out.current_mode = Some(m);
                    out.pending_mode_change = Some(m);
                }
                if let Some((x, y)) = cfg.position {
                    out.position = Point::from((x, y));
                }
                if let Some(tr) = cfg.transform {
                    out.transform = tr;
                }
                if let Some(sc) = cfg.scale {
                    out.scale = sc;
                }
            }
            any_changed = true;
        }
        if any_changed {
            self.pending_output_reconfig = true;
            self.refresh_outputs_and_notify();
        }
        true
    }

    /// Reload `rc.xml` (including `<environment>`), `menu.xml`, `themerc` and redraw all SSDs.
    pub fn reconfigure(&mut self) {
        info!("Reconfiguring gefach...");
        let rc_path = self
            .config_file
            .clone()
            .or_else(|| find_config_file("rc.xml", self.config_dir.as_deref(), self.merge_config));
        self.rc = rc_path.as_deref().map(RcXml::load_from_path).unwrap_or_default();
        apply_environment(&self.rc.environment);
        self.theme = Theme::load(
            self.rc.theme_name.as_deref(),
            self.config_dir.as_deref(),
            self.merge_config,
        );
        let menu_path = find_config_file("menu.xml", self.config_dir.as_deref(), self.merge_config);
        self.menu_config = MenuConfig::load_from_path(menu_path.as_deref());
        self.font = FontRenderer::load(Some(&self.rc.font_active_window.family));
        self.cursor_manager.reload();
        self.workspaces.reconfigure(&self.rc);
        self.open_menu = None;
        self.cycle = None;
        // Re-apply keyboard layouts & repeat info from rc.xml
        let layout_str = build_xkb_layout_string(&self.rc.keyboard_layouts);
        let repeat_rate = self.rc.repeat_rate.max(1);
        let repeat_delay = self.rc.repeat_delay.max(50);
        if let Some(kb) = self.keyboard() {
            let xkb = XkbConfig {
                layout: &layout_str,
                ..Default::default()
            };
            let _ = kb.set_xkb_config(self, xkb);
            kb.change_repeat_info(repeat_rate, repeat_delay);
        }
        let max_idx = self.rc.keyboard_layouts.len().max(1);
        let clamped_idx = self.active_layout_index % max_idx;
        self.set_layout_index(clamped_idx);
        for v in &mut self.views {
            v.mark_ssd_dirty();
        }
        // Re-apply declarative output configs if present.
        let out_cfgs = self.rc.outputs.clone();
        for ocfg in out_cfgs {
            if let Some(out) =
                self.outputs.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&ocfg.name))
            {
                out.enabled = ocfg.enabled;
                if let Some((x, y)) = ocfg.pos {
                    out.position = Point::from((x, y));
                }
                out.transform = ocfg.transform.to_smithay();
                out.scale = ocfg.scale;
                out.primary = ocfg.primary;
                if let Some((w, h, r)) = ocfg.mode {
                    let modes_tuple: Vec<(i32, i32, i32, bool)> = out
                        .available_modes
                        .iter()
                        .map(|m| (m.width, m.height, m.refresh_mhz, m.preferred))
                        .collect();
                    if let Some(mi) =
                        crate::output::layout::select_best_mode_index(&modes_tuple, w, h, r)
                    {
                        let chosen = out.available_modes[mi];
                        out.current_mode = Some(chosen);
                        out.pending_mode_change = Some(chosen);
                    }
                }
            }
        }
        self.pending_output_reconfig = true;
        self.refresh_outputs_and_notify();
    }

    pub fn view_index_by_id(&self, id: u64) -> Option<usize> {
        self.views.iter().position(|v| v.id == id)
    }

    pub fn view_index_by_surface(&self, surface: &WlSurface) -> Option<usize> {
        self.views
            .iter()
            .position(|v| v.window.toplevel().map(|t| t.wl_surface() == surface).unwrap_or(false))
    }

    pub fn register_new_view(&mut self, window: Window, ssd_enabled: bool) -> u64 {
        let id = self.next_view_id;
        self.next_view_id += 1;
        let ws = self.workspaces.current;
        let mut view = View::new(id, window, ws, ssd_enabled);
        let app_id = view.app_id();
        let title = view.title();
        let mut matched_actions = Vec::new();
        for rule in &mut self.rc.window_rules {
            if rule.matches(&app_id, &title) {
                rule.matched = true;
                if let Some(sd) = rule.server_decoration {
                    view.ssd_enabled = sd;
                }
                if let Some(st) = rule.skip_taskbar {
                    view.skip_taskbar = st;
                }
                if let Some(fp) = rule.fixed_position {
                    view.fixed_position = fp;
                }
                matched_actions.extend(rule.actions.clone());
            }
        }
        self.views.push(view);
        self.place_view_if_needed(id);
        self.focus_view(Some(id));
        for action in matched_actions {
            self.execute_action(&action, Some(id));
        }
        id
    }

    pub fn place_view_if_needed(&mut self, id: u64) {
        let Some(idx) = self.view_index_by_id(id) else {
            return;
        };
        if self.views[idx].placed {
            return;
        }
        let geom = self.views[idx].window.geometry();
        if geom.size.w <= 0 || geom.size.h <= 0 {
            return;
        }
        let target_out_idx =
            self.output_index_at_point(self.cursor_pos).or_else(|| self.primary_output_index());
        let usable = target_out_idx
            .map(|i| self.outputs[i].usable_area)
            .unwrap_or_else(|| Rectangle::new(Point::from((0, 0)), Size::from((1280, 720))));
        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
        let ws = self.workspaces.current;
        let existing_outer: Vec<Rectangle<i32, Logical>> = self
            .views
            .iter()
            .filter(|v| v.id != id && v.placed && v.is_visible_on_workspace(ws, false))
            .map(|v| v.outer_geometry(&self.theme, &self.rc))
            .collect();
        let pos = place_window(
            self.rc.placement_policy,
            geom.size,
            metrics,
            usable,
            self.cursor_pos,
            &existing_outer,
            self.cascade_counter,
            &self.rc,
        );
        self.cascade_counter = self.cascade_counter.wrapping_add(1);
        self.views[idx].location = pos;
        self.views[idx].placed = true;
        self.views[idx].mark_ssd_dirty();
    }

    pub fn focus_view(&mut self, target_id: Option<u64>) {
        if self.active_view_id == target_id {
            return;
        }
        let prev = self.active_view_id;
        self.active_view_id = target_id;

        if let Some(pid) = prev {
            if let Some(idx) = self.view_index_by_id(pid) {
                self.views[idx].mark_ssd_dirty();
                self.views[idx].send_configure(false, None);
            }
        }

        let focus_surface = target_id.and_then(|tid| {
            let idx = self.view_index_by_id(tid)?;
            self.views[idx].minimized = false;
            self.views[idx].mark_ssd_dirty();
            self.views[idx].send_configure(true, None);
            self.views[idx].window.toplevel().map(|t| t.wl_surface().clone())
        });

        if let Some(kb) = self.keyboard() {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            kb.set_focus(self, focus_surface, serial);
        }
    }

    pub fn raise_view(&mut self, id: u64) {
        if let Some(idx) = self.view_index_by_id(id) {
            let v = self.views.remove(idx);
            self.views.push(v);
        }
    }

    pub fn lower_view(&mut self, id: u64) {
        if let Some(idx) = self.view_index_by_id(id) {
            let v = self.views.remove(idx);
            self.views.insert(0, v);
        }
    }

    /// Hit-test a logical point across views (front-to-back respecting stacking layers).
    pub fn view_under(&self, pt: Point<f64, Logical>) -> Option<(u64, SsdPart)> {
        let ws = self.workspaces.current;
        let show_desktop = self.workspaces.show_desktop;
        for layer in [StackingLayer::Top, StackingLayer::Normal, StackingLayer::Bottom] {
            for view in self.views.iter().rev() {
                if view.stacking != layer || !view.is_visible_on_workspace(ws, show_desktop) {
                    continue;
                }
                let metrics = view.ssd_metrics(&self.theme, &self.rc);
                let client = view.client_geometry();
                if let Some(part) =
                    hit_test_ssd(pt, client, view.shaded, metrics, &self.theme, &self.rc)
                {
                    return Some((view.id, part));
                }
            }
        }
        None
    }

    pub fn has_top_layer_under(&self, pt: Point<f64, Logical>) -> bool {
        let rects = self.enabled_output_rects();
        let Some(oi) = output_index_at(pt, &rects) else {
            return false;
        };
        let out_state = &self.outputs[oi];
        let out_loc = out_state.position;
        let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
        let layer_map = layer_map_for_output(&out_state.output);
        for layer in [Layer::Overlay, Layer::Top] {
            if let Some(ls) = layer_map.layer_under(layer, local_pt) {
                if let Some(geo) = layer_map.layer_geometry(ls) {
                    let surf_pt =
                        Point::from((local_pt.x - geo.loc.x as f64, local_pt.y - geo.loc.y as f64));
                    if ls.surface_under(surf_pt, smithay::desktop::WindowSurfaceType::ALL).is_some()
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn surface_under(
        &self,
        pt: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let rects = self.enabled_output_rects();
        let out_idx = output_index_at(pt, &rects);
        if let Some(oi) = out_idx {
            let out_state = &self.outputs[oi];
            let out_loc = out_state.position;
            let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
            let layer_map = layer_map_for_output(&out_state.output);
            for layer in [Layer::Overlay, Layer::Top] {
                if let Some(ls) = layer_map.layer_under(layer, local_pt) {
                    if let Some(geo) = layer_map.layer_geometry(ls) {
                        let surf_pt = Point::from((
                            local_pt.x - geo.loc.x as f64,
                            local_pt.y - geo.loc.y as f64,
                        ));
                        if let Some((surf, offset)) =
                            ls.surface_under(surf_pt, smithay::desktop::WindowSurfaceType::ALL)
                        {
                            return Some((
                                surf,
                                Point::from((
                                    out_loc.x as f64 + geo.loc.x as f64 + offset.x as f64,
                                    out_loc.y as f64 + geo.loc.y as f64 + offset.y as f64,
                                )),
                            ));
                        }
                    }
                }
            }
        }

        if let Some((vid, SsdPart::Client)) = self.view_under(pt) {
            if let Some(v) = self.views.iter().find(|v| v.id == vid) {
                let win_geo = v.window.geometry();
                let surf_origin = Point::<f64, Logical>::from((
                    (v.location.x - win_geo.loc.x) as f64,
                    (v.location.y - win_geo.loc.y) as f64,
                ));
                let rel = Point::from((pt.x - surf_origin.x, pt.y - surf_origin.y));
                if let Some((surf, offset)) =
                    v.window.surface_under(rel, smithay::desktop::WindowSurfaceType::ALL)
                {
                    return Some((
                        surf,
                        Point::from((
                            surf_origin.x + offset.x as f64,
                            surf_origin.y + offset.y as f64,
                        )),
                    ));
                }
            }
        }

        if let Some(oi) = out_idx {
            let out_state = &self.outputs[oi];
            let out_loc = out_state.position;
            let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
            let layer_map = layer_map_for_output(&out_state.output);
            for layer in [Layer::Bottom, Layer::Background] {
                if let Some(ls) = layer_map.layer_under(layer, local_pt) {
                    if let Some(geo) = layer_map.layer_geometry(ls) {
                        let surf_pt = Point::from((
                            local_pt.x - geo.loc.x as f64,
                            local_pt.y - geo.loc.y as f64,
                        ));
                        if let Some((surf, offset)) =
                            ls.surface_under(surf_pt, smithay::desktop::WindowSurfaceType::ALL)
                        {
                            return Some((
                                surf,
                                Point::from((
                                    out_loc.x as f64 + geo.loc.x as f64 + offset.x as f64,
                                    out_loc.y as f64 + geo.loc.y as f64 + offset.y as f64,
                                )),
                            ));
                        }
                    }
                }
            }
        }

        None
    }

    pub fn update_interactive_grab(&mut self, cursor: Point<f64, Logical>) {
        if let Some(mut mv) = self.interactive_move.take() {
            let dx = (cursor.x - mv.start_cursor.x).round() as i32;
            let dy = (cursor.y - mv.start_cursor.y).round() as i32;
            let usable = self.usable_area_at(cursor);
            if let Some(idx) = self.view_index_by_id(mv.view_id) {
                let is_max = self.views[idx].maximized.is_any();
                let dist = dx.abs().max(dy.abs());
                if is_max && dist > self.rc.unmaximize_threshold {
                    // Unmaximize centered under cursor
                    let saved = self.views[idx].natural_geometry;
                    self.views[idx].maximized = MaximizeState::default();
                    self.views[idx].tiled = None;
                    if let Some(nat) = saved {
                        self.views[idx].send_configure(true, Some(nat.size));
                        mv.start_location = Point::from((
                            cursor.x.round() as i32 - nat.size.w / 2,
                            cursor.y.round() as i32,
                        ));
                    }
                    self.views[idx].mark_ssd_dirty();
                } else if !is_max {
                    let proposed_client =
                        Point::from((mv.start_location.x + dx, mv.start_location.y + dy));
                    let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
                    let size = self.views[idx].client_geometry().size;
                    let proposed_outer = metrics.outer_rect(Rectangle::new(proposed_client, size));
                    let resisted_outer = apply_screen_edge_resistance(
                        proposed_outer,
                        usable,
                        self.rc.screen_edge_strength,
                    );
                    self.views[idx].location = Point::from((
                        resisted_outer.x + metrics.border_width,
                        resisted_outer.y + metrics.border_width + metrics.titlebar_height,
                    ));
                }

                let snap_edge = if self.rc.snap_overlay_enabled {
                    detect_snap_edge(cursor, usable, &self.rc)
                } else {
                    None
                };
                mv.pending_snap = snap_edge;
                self.snap_preview = snap_edge.map(|e| snap_outer_geometry(e, usable, self.rc.gap));
                self.cursor_icon = CursorIcon::Grabbing;
            }
            self.interactive_move = Some(mv);
            return;
        }

        if let Some(rz) = self.interactive_resize.clone() {
            if let Some(idx) = self.view_index_by_id(rz.view_id) {
                let dx = (cursor.x - rz.start_cursor.x).round() as i32;
                let dy = (cursor.y - rz.start_cursor.y).round() as i32;
                let min_w = 120;
                let min_h = 80;
                let mut x = rz.start_client.loc.x;
                let mut y = rz.start_client.loc.y;
                let mut w = rz.start_client.size.w;
                let mut h = rz.start_client.size.h;

                if rz.edges.has_left() {
                    let nw = (w - dx).max(min_w);
                    x += w - nw;
                    w = nw;
                } else if rz.edges.has_right() {
                    w = (w + dx).max(min_w);
                }
                if rz.edges.has_top() {
                    let nh = (h - dy).max(min_h);
                    y += h - nh;
                    h = nh;
                } else if rz.edges.has_bottom() {
                    h = (h + dy).max(min_h);
                }

                self.views[idx].location = Point::from((x, y));
                self.views[idx].send_configure(true, Some(Size::from((w, h))));
                self.views[idx].mark_ssd_dirty();
            }
            return;
        }

        // Update hover icon & SSD hovered button
        self.update_hover_feedback(cursor);
    }

    pub fn update_hover_feedback(&mut self, cursor: Point<f64, Logical>) {
        if let Some(ref mut menu) = self.open_menu {
            menu.update_hover(cursor, &self.theme, &self.font, self.rc.font_menu_item.size + 1.0);
            self.cursor_icon = CursorIcon::Default;
            return;
        }

        let under = self.view_under(cursor);
        let mut new_icon = CursorIcon::Default;
        let mut new_hover_view = None;
        let mut new_hover_btn = None;

        if let Some((vid, part)) = under {
            new_hover_view = Some(vid);
            match part {
                SsdPart::Button(btn) => {
                    new_hover_btn = Some(btn);
                    new_icon = CursorIcon::Pointer;
                }
                SsdPart::Border(edge) => {
                    new_icon = match edge {
                        ResizeEdge::Left | ResizeEdge::Right => CursorIcon::EwResize,
                        ResizeEdge::Top | ResizeEdge::Bottom => CursorIcon::NsResize,
                        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorIcon::NwseResize,
                        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorIcon::NeswResize,
                        ResizeEdge::None => CursorIcon::Default,
                    };
                }
                SsdPart::Title | SsdPart::Titlebar => {
                    new_icon = CursorIcon::Default;
                }
                SsdPart::Client => {
                    // Focus-follows-mouse if enabled
                    if self.rc.focus_follow_mouse && self.active_view_id != Some(vid) {
                        self.focus_view(Some(vid));
                        if self.rc.raise_on_focus {
                            self.raise_view(vid);
                        }
                    }
                }
            }
        }

        if let Some(prev_vid) = self.last_hover_view {
            if prev_vid != new_hover_view.unwrap_or(0) {
                if let Some(idx) = self.view_index_by_id(prev_vid) {
                    if self.views[idx].hovered_button.take().is_some() {
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
        }
        if let Some(vid) = new_hover_view {
            if let Some(idx) = self.view_index_by_id(vid) {
                if self.views[idx].hovered_button != new_hover_btn {
                    self.views[idx].hovered_button = new_hover_btn;
                    self.views[idx].mark_ssd_dirty();
                }
            }
        }
        self.last_hover_view = new_hover_view;
        self.cursor_icon = new_icon;
    }

    pub fn finish_interactive_grab(&mut self) {
        if let Some(mv) = self.interactive_move.take() {
            if let Some(edge) = mv.pending_snap {
                self.snap_view_to_edge(mv.view_id, edge);
            }
            self.snap_preview = None;
            self.cursor_icon = CursorIcon::Default;
        }
        if self.interactive_resize.take().is_some() {
            self.cursor_icon = CursorIcon::Default;
        }
    }

    pub fn start_move(&mut self, view_id: u64) {
        if let Some(idx) = self.view_index_by_id(view_id) {
            self.interactive_move = Some(InteractiveMove {
                view_id,
                start_cursor: self.cursor_pos,
                start_location: self.views[idx].location,
                pending_snap: None,
            });
            self.cursor_icon = CursorIcon::Grabbing;
        }
    }

    pub fn start_resize(&mut self, view_id: u64, edges: ResizeEdge) {
        if let Some(idx) = self.view_index_by_id(view_id) {
            self.interactive_resize = Some(InteractiveResize {
                view_id,
                edges,
                start_cursor: self.cursor_pos,
                start_client: self.views[idx].client_geometry(),
            });
        }
    }

    pub fn resize_edge_from_xdg(edge: XdgResizeEdge) -> ResizeEdge {
        match edge {
            XdgResizeEdge::Top => ResizeEdge::Top,
            XdgResizeEdge::Bottom => ResizeEdge::Bottom,
            XdgResizeEdge::Left => ResizeEdge::Left,
            XdgResizeEdge::Right => ResizeEdge::Right,
            XdgResizeEdge::TopLeft => ResizeEdge::TopLeft,
            XdgResizeEdge::TopRight => ResizeEdge::TopRight,
            XdgResizeEdge::BottomLeft => ResizeEdge::BottomLeft,
            XdgResizeEdge::BottomRight => ResizeEdge::BottomRight,
            _ => ResizeEdge::BottomRight,
        }
    }

    pub fn snap_view_to_edge(&mut self, view_id: u64, edge: SnapEdge) {
        let Some(idx) = self.view_index_by_id(view_id) else {
            return;
        };
        let usable = self.usable_area_at(self.cursor_pos);
        if edge == SnapEdge::Maximize {
            self.set_view_maximized(view_id, true, true);
            return;
        }
        self.views[idx].save_natural_geometry();
        self.views[idx].maximized = MaximizeState::default();
        self.views[idx].tiled = Some(edge);
        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
        let outer = snap_outer_geometry(edge, usable, self.rc.gap);
        let client = outer_to_client_rect(outer, metrics);
        self.views[idx].location = client.loc;
        self.views[idx].send_configure(Some(view_id) == self.active_view_id, Some(client.size));
        self.views[idx].mark_ssd_dirty();
    }

    pub fn set_view_maximized(&mut self, view_id: u64, horiz: bool, vert: bool) {
        let Some(idx) = self.view_index_by_id(view_id) else {
            return;
        };
        let target_state = MaximizeState {
            horizontal: horiz,
            vertical: vert,
        };
        if !target_state.is_any() {
            // Unmaximize
            self.views[idx].maximized = MaximizeState::default();
            self.views[idx].tiled = None;
            if let Some(nat) = self.views[idx].natural_geometry.take() {
                self.views[idx].location = nat.loc;
                self.views[idx]
                    .send_configure(Some(view_id) == self.active_view_id, Some(nat.size));
            } else {
                self.views[idx].send_configure(Some(view_id) == self.active_view_id, None);
            }
            self.views[idx].mark_ssd_dirty();
            return;
        }

        let center = {
            let g = self.views[idx].client_geometry();
            Point::from((
                g.loc.x as f64 + g.size.w as f64 * 0.5,
                g.loc.y as f64 + g.size.h as f64 * 0.5,
            ))
        };
        let usable = self.usable_area_at(center);
        self.views[idx].save_natural_geometry();
        self.views[idx].maximized = target_state;
        self.views[idx].tiled = None;
        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
        let cur = self.views[idx].client_geometry();
        let target_outer = Rectangle::new(
            Point::from((
                if horiz {
                    usable.loc.x
                } else {
                    cur.loc.x - metrics.border_width
                },
                if vert {
                    usable.loc.y
                } else {
                    cur.loc.y - metrics.border_width - metrics.titlebar_height
                },
            )),
            Size::from((
                if horiz {
                    usable.size.w
                } else {
                    cur.size.w + metrics.border_width * 2
                },
                if vert {
                    usable.size.h
                } else {
                    cur.size.h + metrics.border_width * 2 + metrics.titlebar_height
                },
            )),
        );
        let client = outer_to_client_rect(target_outer, metrics);
        self.views[idx].location = client.loc;
        self.views[idx].send_configure(Some(view_id) == self.active_view_id, Some(client.size));
        self.views[idx].mark_ssd_dirty();
    }

    pub fn set_view_fullscreen(&mut self, view_id: u64, fs: bool) {
        let Some(idx) = self.view_index_by_id(view_id) else {
            return;
        };
        if self.views[idx].fullscreen == fs {
            return;
        }
        if fs {
            let center = {
                let g = self.views[idx].client_geometry();
                Point::from((
                    g.loc.x as f64 + g.size.w as f64 * 0.5,
                    g.loc.y as f64 + g.size.h as f64 * 0.5,
                ))
            };
            let out_geo = self
                .output_index_at_point(center)
                .map(|i| self.outputs[i].logical_geometry())
                .unwrap_or_else(|| Rectangle::new((0, 0).into(), (1280, 720).into()));
            self.views[idx].save_natural_geometry();
            self.views[idx].fullscreen = true;
            self.views[idx].location = out_geo.loc;
            self.views[idx]
                .send_configure(Some(view_id) == self.active_view_id, Some(out_geo.size));
        } else {
            self.views[idx].fullscreen = false;
            if let Some(nat) = self.views[idx].natural_geometry.take() {
                self.views[idx].location = nat.loc;
                self.views[idx]
                    .send_configure(Some(view_id) == self.active_view_id, Some(nat.size));
            } else {
                self.views[idx].send_configure(Some(view_id) == self.active_view_id, None);
            }
        }
        self.views[idx].mark_ssd_dirty();
    }

    pub fn open_menu_by_id(&mut self, menu_id: &str, at_cursor: bool, target_view_id: Option<u64>) {
        let def = if menu_id == "client-list-combined-menu" {
            let items = self
                .views
                .iter()
                .map(|v| crate::menu::MenuItem::Action {
                    label: if v.title().is_empty() {
                        v.app_id()
                    } else {
                        v.title()
                    },
                    actions: vec![Action::Focus],
                })
                .collect();
            crate::menu::MenuDef {
                id: menu_id.to_string(),
                label: None,
                items,
            }
        } else if let Some(d) = self.menu_config.menus.get(menu_id) {
            d.clone()
        } else {
            return;
        };

        let pos = if at_cursor {
            Point::from((self.cursor_pos.x.round() as i32, self.cursor_pos.y.round() as i32))
        } else if let Some(vid) = target_view_id {
            if let Some(v) = self.views.iter().find(|v| v.id == vid) {
                v.location
            } else {
                Point::from((self.cursor_pos.x.round() as i32, self.cursor_pos.y.round() as i32))
            }
        } else {
            Point::from((self.cursor_pos.x.round() as i32, self.cursor_pos.y.round() as i32))
        };

        let bounds = self
            .output_index_at_point(Point::from((pos.x as f64, pos.y as f64)))
            .map(|i| self.outputs[i].logical_geometry())
            .unwrap_or_else(|| Rectangle::new((0, 0).into(), (1280, 720).into()));

        let menu = OpenMenu::open(
            &def,
            pos,
            bounds,
            target_view_id,
            &self.theme,
            &self.font,
            self.rc.font_menu_item.size + 1.0,
        );
        self.open_menu = Some(menu);
    }

    pub fn execute_action(&mut self, action: &Action, target_view: Option<u64>) {
        let vid = target_view.or(self.active_view_id);
        match action {
            Action::None => {}
            Action::Debug => {
                debug!(
                    "gefach state: outputs={} views={} active={:?} ws={}/{} cursor=({:.1},{:.1})",
                    self.outputs.len(),
                    self.views.len(),
                    self.active_view_id,
                    self.workspaces.current + 1,
                    self.workspaces.count(),
                    self.cursor_pos.x,
                    self.cursor_pos.y
                );
            }
            Action::Execute {
                command,
            } => spawn_async(command),
            Action::Exit => {
                info!("Exit action triggered");
                self.running = false;
            }
            Action::Reconfigure => self.pending_reconfigure = true,
            Action::ShowMenu {
                menu,
                at_cursor,
            } => {
                self.open_menu_by_id(menu, *at_cursor, vid);
            }
            Action::Close => {
                if let Some(id) = vid {
                    if let Some(v) = self.views.iter().find(|v| v.id == id) {
                        if let Some(t) = v.window.toplevel() {
                            t.send_close();
                        }
                    }
                }
            }
            Action::Kill => {
                if let Some(id) = vid {
                    if let Some(v) = self.views.iter().find(|v| v.id == id) {
                        if let Some(t) = v.window.toplevel() {
                            t.send_close();
                        }
                    }
                }
            }
            Action::Focus => {
                if let Some(id) = vid {
                    self.focus_view(Some(id));
                }
            }
            Action::Unfocus => self.focus_view(None),
            Action::Raise => {
                if let Some(id) = vid {
                    self.raise_view(id);
                }
            }
            Action::Lower => {
                if let Some(id) = vid {
                    self.lower_view(id);
                }
            }
            Action::Iconify => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].minimized = true;
                        if self.active_view_id == Some(id) {
                            let next = self
                                .views
                                .iter()
                                .rev()
                                .find(|v| {
                                    v.id != id
                                        && v.is_visible_on_workspace(self.workspaces.current, false)
                                })
                                .map(|v| v.id);
                            self.focus_view(next);
                        }
                    }
                }
            }
            Action::Move => {
                if let Some(id) = vid {
                    self.start_move(id);
                }
            }
            Action::Resize => {
                if let Some(id) = vid {
                    let edge = if let Some(v) = self.views.iter().find(|v| v.id == id) {
                        let g = v.client_geometry();
                        let cx = g.loc.x as f64 + g.size.w as f64 * 0.5;
                        let cy = g.loc.y as f64 + g.size.h as f64 * 0.5;
                        match (self.cursor_pos.x < cx, self.cursor_pos.y < cy) {
                            (true, true) => ResizeEdge::TopLeft,
                            (false, true) => ResizeEdge::TopRight,
                            (true, false) => ResizeEdge::BottomLeft,
                            (false, false) => ResizeEdge::BottomRight,
                        }
                    } else {
                        ResizeEdge::BottomRight
                    };
                    self.start_resize(id, edge);
                }
            }
            Action::MoveTo {
                x,
                y,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].location = Point::from((*x, *y));
                    }
                }
            }
            Action::MoveRelative {
                x,
                y,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].location.x += *x;
                        self.views[idx].location.y += *y;
                    }
                }
            }
            Action::ResizeTo {
                width,
                height,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].send_configure(
                            Some(id) == self.active_view_id,
                            Some(Size::from((*width, *height))),
                        );
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::ResizeRelative {
                left,
                right,
                top,
                bottom,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        let g = self.views[idx].client_geometry();
                        self.views[idx].location.x -= *left;
                        self.views[idx].location.y -= *top;
                        let nw = (g.size.w + *left + *right).max(100);
                        let nh = (g.size.h + *top + *bottom).max(60);
                        self.views[idx].send_configure(
                            Some(id) == self.active_view_id,
                            Some(Size::from((nw, nh))),
                        );
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::Maximize {
                horizontal,
                vertical,
            } => {
                if let Some(id) = vid {
                    self.set_view_maximized(id, *horizontal, *vertical);
                }
            }
            Action::UnMaximize {
                horizontal,
                vertical,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        let nh = if *horizontal {
                            false
                        } else {
                            self.views[idx].maximized.horizontal
                        };
                        let nv = if *vertical {
                            false
                        } else {
                            self.views[idx].maximized.vertical
                        };
                        self.set_view_maximized(id, nh, nv);
                    }
                }
            }
            Action::ToggleMaximize {
                horizontal,
                vertical,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        let cur = self.views[idx].maximized;
                        let unmax = (*horizontal && cur.horizontal) || (*vertical && cur.vertical);
                        if unmax {
                            self.set_view_maximized(id, false, false);
                        } else {
                            self.set_view_maximized(id, *horizontal, *vertical);
                        }
                    }
                }
            }
            Action::ToggleFullscreen => {
                if let Some(id) = vid {
                    let fs = self
                        .views
                        .iter()
                        .find(|v| v.id == id)
                        .map(|v| !v.fullscreen)
                        .unwrap_or(false);
                    self.set_view_fullscreen(id, fs);
                }
            }
            Action::SetFullscreen => {
                if let Some(id) = vid {
                    self.set_view_fullscreen(id, true);
                }
            }
            Action::UnsetFullscreen => {
                if let Some(id) = vid {
                    self.set_view_fullscreen(id, false);
                }
            }
            Action::ToggleDecorations => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].ssd_enabled = !self.views[idx].ssd_enabled;
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::SetDecorations {
                decorations,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].ssd_enabled = !decorations.eq_ignore_ascii_case("none");
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::ToggleAlwaysOnTop => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].stacking = if self.views[idx].stacking == StackingLayer::Top
                        {
                            StackingLayer::Normal
                        } else {
                            StackingLayer::Top
                        };
                    }
                }
            }
            Action::ToggleAlwaysOnBottom => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].stacking =
                            if self.views[idx].stacking == StackingLayer::Bottom {
                                StackingLayer::Normal
                            } else {
                                StackingLayer::Bottom
                            };
                    }
                }
            }
            Action::ToggleOmnipresent => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].omnipresent = !self.views[idx].omnipresent;
                    }
                }
            }
            Action::Shade => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].shaded = true;
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::Unshade => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].shaded = false;
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::ToggleShade => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].shaded = !self.views[idx].shaded;
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::SnapToEdge {
                direction,
                combine,
            }
            | Action::ToggleSnapToEdge {
                direction,
                combine,
            } => {
                if let Some(id) = vid {
                    let existing = self.views.iter().find(|v| v.id == id).and_then(|v| v.tiled);
                    let edge = if *combine {
                        if let Some(cur) = existing {
                            Some(cur.combine(direction))
                        } else {
                            SnapEdge::from_direction(direction)
                        }
                    } else {
                        SnapEdge::from_direction(direction)
                    };
                    if let Some(e) = edge {
                        self.snap_view_to_edge(id, e);
                    }
                }
            }
            Action::SnapToRegion {
                region,
            }
            | Action::ToggleSnapToRegion {
                region,
            } => {
                if let Some(id) = vid {
                    if let Some(reg) = self
                        .rc
                        .regions
                        .iter()
                        .find(|r| r.name.eq_ignore_ascii_case(region))
                        .cloned()
                    {
                        let usable = self.usable_area_at(self.cursor_pos);
                        if let Some(idx) = self.view_index_by_id(id) {
                            self.views[idx].save_natural_geometry();
                            let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
                            let outer = region_outer_geometry(&reg, usable);
                            let client = outer_to_client_rect(outer, metrics);
                            self.views[idx].location = client.loc;
                            self.views[idx]
                                .send_configure(Some(id) == self.active_view_id, Some(client.size));
                            self.views[idx].mark_ssd_dirty();
                        }
                    }
                }
            }
            Action::UnSnap => {
                if let Some(id) = vid {
                    self.set_view_maximized(id, false, false);
                }
            }
            Action::GoToDesktop {
                to,
                wrap,
            } => {
                if let Some(target) = self.workspaces.resolve_target(to, *wrap) {
                    if self.workspaces.switch_to(
                        target,
                        self.rc.workspace_popup_time_ms,
                        &self.theme,
                        &self.font,
                        self.rc.font_osd.size + 2.0,
                    ) {
                        let next_focus = self
                            .views
                            .iter()
                            .rev()
                            .find(|v| v.is_visible_on_workspace(target, false))
                            .map(|v| v.id);
                        self.focus_view(next_focus);
                    }
                }
            }
            Action::SendToDesktop {
                to,
                follow,
                wrap,
            } => {
                if let (Some(id), Some(target)) = (vid, self.workspaces.resolve_target(to, *wrap)) {
                    if let Some(idx) = self.view_index_by_id(id) {
                        self.views[idx].workspace = target;
                    }
                    if *follow {
                        self.workspaces.switch_to(
                            target,
                            self.rc.workspace_popup_time_ms,
                            &self.theme,
                            &self.font,
                            self.rc.font_osd.size + 2.0,
                        );
                        self.focus_view(Some(id));
                    }
                }
            }
            Action::ToggleShowDesktop => {
                self.workspaces.show_desktop = !self.workspaces.show_desktop;
                if self.workspaces.show_desktop {
                    self.focus_view(None);
                } else {
                    let ws = self.workspaces.current;
                    let top = self
                        .views
                        .iter()
                        .rev()
                        .find(|v| v.is_visible_on_workspace(ws, false))
                        .map(|v| v.id);
                    self.focus_view(top);
                }
            }
            Action::NextWindow | Action::PreviousWindow => {
                let forward = matches!(action, Action::NextWindow);
                let font_sz = self.rc.font_osd.size + 2.0;
                if let Some(ref mut c) = self.cycle {
                    c.step(forward, &self.theme, &self.font, font_sz);
                } else {
                    let ws = self.workspaces.current;
                    let entries: Vec<CycleEntry> = self
                        .views
                        .iter()
                        .rev()
                        .filter(|v| v.is_visible_on_workspace(ws, false))
                        .map(|v| CycleEntry {
                            view_id: v.id,
                            label: if v.title().is_empty() {
                                v.app_id()
                            } else {
                                format!("{} — {}", v.app_id(), v.title())
                            },
                        })
                        .collect();
                    self.cycle =
                        CycleState::start(entries, forward, &self.theme, &self.font, font_sz);
                }
            }
            Action::NextWindowImmediate | Action::PreviousWindowImmediate => {
                let ws = self.workspaces.current;
                let ids: Vec<u64> = self
                    .views
                    .iter()
                    .rev()
                    .filter(|v| v.is_visible_on_workspace(ws, false))
                    .map(|v| v.id)
                    .collect();
                if ids.len() >= 2 {
                    let target = if matches!(action, Action::NextWindowImmediate) {
                        ids[1]
                    } else {
                        ids[ids.len() - 1]
                    };
                    self.raise_view(target);
                    self.focus_view(Some(target));
                }
            }
            Action::MoveToOutput {
                output,
                direction,
                wrap,
            } => {
                if let Some(id) = vid {
                    let target_out =
                        self.resolve_output_target(output.as_deref(), direction.as_deref(), *wrap);
                    if let Some(oi) = target_out {
                        let usable = self.outputs[oi].usable_area;
                        if let Some(idx) = self.view_index_by_id(id) {
                            let sz = self.views[idx].client_geometry().size;
                            self.views[idx].location = Point::from((
                                usable.loc.x + (usable.size.w - sz.w).max(0) / 2,
                                usable.loc.y + (usable.size.h - sz.h).max(0) / 2,
                            ));
                            self.views[idx].mark_ssd_dirty();
                        }
                    }
                }
            }
            Action::FocusOutput {
                output,
                direction,
                wrap,
            } => {
                if let Some(oi) =
                    self.resolve_output_target(output.as_deref(), direction.as_deref(), *wrap)
                {
                    let geo = self.outputs[oi].logical_geometry();
                    let center = Point::from((
                        geo.loc.x as f64 + geo.size.w as f64 * 0.5,
                        geo.loc.y as f64 + geo.size.h as f64 * 0.5,
                    ));
                    self.clamp_cursor(center);
                }
            }
            Action::FitToOutput => {
                if let Some(id) = vid {
                    let usable = self.usable_area_at(self.cursor_pos);
                    if let Some(idx) = self.view_index_by_id(id) {
                        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
                        let mut client = self.views[idx].client_geometry();
                        let max_w = (usable.size.w - metrics.border_width * 2).max(100);
                        let max_h =
                            (usable.size.h - metrics.border_width * 2 - metrics.titlebar_height)
                                .max(80);
                        client.size.w = client.size.w.min(max_w);
                        client.size.h = client.size.h.min(max_h);
                        client.loc.x = client.loc.x.clamp(
                            usable.loc.x + metrics.border_width,
                            usable.loc.x + usable.size.w - client.size.w - metrics.border_width,
                        );
                        client.loc.y = client.loc.y.clamp(
                            usable.loc.y + metrics.border_width + metrics.titlebar_height,
                            usable.loc.y + usable.size.h - client.size.h - metrics.border_width,
                        );
                        self.views[idx].location = client.loc;
                        self.views[idx]
                            .send_configure(Some(id) == self.active_view_id, Some(client.size));
                        self.views[idx].mark_ssd_dirty();
                    }
                }
            }
            Action::AutoPlace {
                policy,
            } => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        let old = self.rc.placement_policy;
                        if let Some(p) = policy {
                            self.rc.placement_policy = match p.to_ascii_lowercase().as_str() {
                                "center" => PlacementPolicy::Center,
                                "automatic" => PlacementPolicy::Automatic,
                                "cursor" => PlacementPolicy::Cursor,
                                _ => PlacementPolicy::Cascade,
                            };
                        }
                        self.views[idx].placed = false;
                        self.place_view_if_needed(id);
                        self.rc.placement_policy = old;
                    }
                }
            }
            Action::ToggleKeybinds => {
                self.keybinds_inhibited = !self.keybinds_inhibited;
            }
            Action::WarpCursor {
                to: _,
                x,
                y,
            } => {
                self.clamp_cursor(Point::from((*x as f64, *y as f64)));
            }
            Action::HideCursor => {
                self.cursor_hidden = true;
            }
            Action::MoveToEdge {
                direction,
            } => {
                if let Some(id) = vid {
                    let usable = self.usable_area_at(self.cursor_pos);
                    if let Some(idx) = self.view_index_by_id(id) {
                        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
                        let sz = self.views[idx].client_geometry().size;
                        match direction.to_ascii_lowercase().as_str() {
                            "left" => {
                                self.views[idx].location.x = usable.loc.x + metrics.border_width
                            }
                            "right" => {
                                self.views[idx].location.x =
                                    usable.loc.x + usable.size.w - sz.w - metrics.border_width
                            }
                            "up" | "top" => {
                                self.views[idx].location.y =
                                    usable.loc.y + metrics.border_width + metrics.titlebar_height
                            }
                            "down" | "bottom" => {
                                self.views[idx].location.y =
                                    usable.loc.y + usable.size.h - sz.h - metrics.border_width
                            }
                            _ => {}
                        }
                    }
                }
            }
            Action::MoveToCursor => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        let sz = self.views[idx].client_geometry().size;
                        self.views[idx].location = Point::from((
                            self.cursor_pos.x.round() as i32 - sz.w / 2,
                            self.cursor_pos.y.round() as i32 - sz.h / 2,
                        ));
                    }
                }
            }
            Action::GrowToEdge {
                ..
            }
            | Action::ShrinkToEdge {
                ..
            } => {}
            Action::VirtualOutputAdd {
                ..
            }
            | Action::VirtualOutputRemove {
                ..
            } => {}
            Action::NextLayout => self.next_layout(),
            Action::PreviousLayout => self.previous_layout(),
            Action::SetLayout {
                layout,
            } => self.set_layout_by_spec(layout),
            Action::If {
                then_actions,
                ..
            } => {
                for a in then_actions {
                    self.execute_action(a, vid);
                }
            }
            Action::ForEach {
                then_actions,
            } => {
                let ids: Vec<u64> = self.views.iter().map(|v| v.id).collect();
                for id in ids {
                    for a in then_actions {
                        self.execute_action(a, Some(id));
                    }
                }
            }
        }
    }

    fn resolve_output_target(
        &self,
        name: Option<&str>,
        direction: Option<&str>,
        wrap: bool,
    ) -> Option<usize> {
        if let Some(n) = name {
            return self.outputs.iter().position(|o| o.enabled && o.name.eq_ignore_ascii_case(n));
        }
        let enabled: Vec<usize> =
            self.outputs.iter().enumerate().filter(|(_, o)| o.enabled).map(|(i, _)| i).collect();
        if enabled.is_empty() {
            return None;
        }
        let cur = self.active_output_index().unwrap_or(enabled[0]);
        let cur_pos = enabled.iter().position(|&i| i == cur).unwrap_or(0);
        match direction.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("left") | Some("prev") | Some("previous") => {
                if cur_pos == 0 {
                    if wrap {
                        enabled.last().copied()
                    } else {
                        Some(enabled[0])
                    }
                } else {
                    Some(enabled[cur_pos - 1])
                }
            }
            Some("right") | Some("next") | _ => {
                if cur_pos + 1 >= enabled.len() {
                    if wrap {
                        enabled.first().copied()
                    } else {
                        enabled.last().copied()
                    }
                } else {
                    Some(enabled[cur_pos + 1])
                }
            }
        }
    }

    pub fn tick_timers(&mut self) -> bool {
        let mut redraw = self.workspaces.clear_expired_osd();
        if self.rc.hide_cursor
            && !self.cursor_hidden
            && self.cursor_last_activity.elapsed()
                >= Duration::from_millis(self.rc.hide_cursor_delay_ms)
        {
            self.cursor_hidden = true;
            redraw = true;
        }
        redraw
    }

    pub fn find_output_by_wl(
        &self,
        wl_output: &wayland_server::protocol::wl_output::WlOutput,
    ) -> Option<&Output> {
        let name = Output::from_resource(wl_output)?.name();
        self.outputs.iter().find(|o| o.name == name).map(|o| &o.output)
    }

    pub fn add_layer_surface(
        &mut self,
        surface: LayerSurface,
        wl_output: Option<wayland_server::protocol::wl_output::WlOutput>,
    ) {
        let target = wl_output
            .as_ref()
            .and_then(|wo| Output::from_resource(wo))
            .or_else(|| self.primary_output_index().map(|i| self.outputs[i].output.clone()));
        let Some(output) = target else {
            return;
        };
        let mut map = layer_map_for_output(&output);
        let _ = map.map_layer(&surface);
        drop(map);
        self.refresh_outputs_and_notify();
    }

    /// Return the current keyboard layout snapshot for IPC subscribers (e.g. Waybar).
    pub fn layout_snapshot(&self) -> LayoutSnapshot {
        let layouts = if self.rc.keyboard_layouts.is_empty() {
            vec![KeyboardLayoutConfig::from_code("us")]
        } else {
            self.rc.keyboard_layouts.clone()
        };
        let idx = self.active_layout_index % layouts.len();
        let active = &layouts[idx];
        LayoutSnapshot {
            index: idx,
            code: active.code.clone(),
            name: active.name.clone(),
            short: active.short.clone(),
            layouts: layouts.iter().map(|l| l.code.clone()).collect(),
        }
    }

    /// Broadcast the current layout snapshot to all connected Unix socket clients.
    pub fn broadcast_layout(&mut self) {
        let snap = self.layout_snapshot();
        if let Some(ref mut ipc) = self.layout_ipc {
            ipc.broadcast(&snap);
        }
    }

    /// Set the active keyboard layout by index, updating `wl_keyboard` group and notifying IPC.
    pub fn set_layout_index(&mut self, index: usize) {
        let count = self.rc.keyboard_layouts.len().max(1);
        let idx = index % count;
        self.active_layout_index = idx;
        if let Some(kb) = self.keyboard() {
            kb.with_xkb_state(self, |mut ctx| {
                ctx.set_layout(Layout(idx as u32));
            });
        }
        let snap = self.layout_snapshot();
        info!("Keyboard layout switched to [{}] {} ({})", snap.index, snap.code, snap.name);
        if let Some(ref mut ipc) = self.layout_ipc {
            ipc.broadcast(&snap);
        }
    }

    /// Cycle forward to the next configured keyboard layout.
    pub fn next_layout(&mut self) {
        let count = self.rc.keyboard_layouts.len().max(1);
        let next = (self.active_layout_index + 1) % count;
        self.set_layout_index(next);
    }

    /// Cycle backward to the previous configured keyboard layout.
    pub fn previous_layout(&mut self) {
        let count = self.rc.keyboard_layouts.len().max(1);
        let prev = (self.active_layout_index + count - 1) % count;
        self.set_layout_index(prev);
    }

    /// Switch keyboard layout by numeric index (`"0"`, `"1"`) or code/short/name (`"ru"`, `"US"`).
    pub fn set_layout_by_spec(&mut self, spec: &str) {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(idx) = trimmed.parse::<usize>() {
            if idx < self.rc.keyboard_layouts.len() {
                self.set_layout_index(idx);
                return;
            }
        }
        if let Some(pos) = self.rc.keyboard_layouts.iter().position(|l| {
            l.code.eq_ignore_ascii_case(trimmed)
                || l.short.eq_ignore_ascii_case(trimmed)
                || l.name.eq_ignore_ascii_case(trimmed)
        }) {
            self.set_layout_index(pos);
        }
    }
}

fn build_xkb_layout_string(layouts: &[KeyboardLayoutConfig]) -> String {
    if layouts.is_empty() {
        "us".to_string()
    } else {
        layouts.iter().map(|l| l.code.as_str()).collect::<Vec<_>>().join(",")
    }
}
