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

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tracing::{debug, info};
use wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge as XdgResizeEdge;
use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::Layer;
use wayland_server::backend::{ClientData, ObjectId};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{DisplayHandle, Resource};

use crate::types::{CursorIcon, Logical, Point, Rectangle, Size, next_serial};
use crate::wayland::compositor::{CompositorState, SurfaceData};
use crate::wayland::data_device::DataDeviceState;
use crate::wayland::dmabuf::DmabufState;
use crate::wayland::layer_shell::{LayerShellState, LayerSurfaceHandle};
use crate::wayland::output::{OutputHandle, OutputManagerState};
use crate::wayland::seat::{PointerConstraint, SeatState};
use crate::wayland::session_lock::{LockSurfaceHandle, SessionLockState};
use crate::wayland::shm::ShmState;
use crate::wayland::xdg_shell::{
    ToplevelHandle, XdgShellState, announce_foreign_toplevel, close_foreign_toplevel,
};

use crate::actions::{Action, MoveToCenterOutputs, parse_move_to_center_outputs};
use crate::config::keybind::Modifiers;
use crate::config::rcxml::{
    KeyboardLayoutConfig, PlacementPolicy, RcXml, WindowSwitcherOrder, WindowSwitcherOutputFilter,
};
use crate::config::session::{apply_environment, spawn_async};
use crate::config::{ensure_user_config_initialized, find_config_file};
use crate::cycle::{CycleEntry, CycleState, SwitcherRestore, classic_icon_px};
use crate::dockapps::{
    DockDragState, DockappManager, PendingDockPress, dock_anchor_point, dock_rect_for,
    dock_snap_edge, follow_stacked_outer, nearest_free_dock_position,
    relocate_outer_for_usable_change_edges, reserve_dock_insets,
};
use crate::icons::AppIconCache;
use crate::input::cursor::CursorManager;
use crate::ipc::{LayoutIpcServer, LayoutSnapshot};
use crate::menu::{MenuConfig, OpenMenu};
use crate::output::OutputState;
use crate::output::layout::layout_bounding_box;
use crate::output::wlr_output_mgmt::{
    OutputManagementState, PendingHeadConfig, notify_output_managers,
};
use crate::protocols::LabwcExt;
use crate::protocols::image_copy_capture::ImageCopyCaptureState;
use crate::protocols::screencopy::ScreencopyState;
use crate::pzdc_guard::{PZDC_NOTIFICATION, PzdcGuardState};
use crate::render::burn::{
    BurnAnimation, BurnDirection, BurnSource, BurnSurfacePart, BurnWindowSnapshot,
};
use crate::theme::Theme;
use crate::theme::font::FontRenderer;
use crate::view::placement::place_window;
use crate::view::snap::{
    EdgeResistance, SnapEdge, SnapPreview, apply_screen_edge_resistance_per_edge, detect_snap_edge,
    outer_to_client_rect, region_outer_geometry, snap_outer_geometry,
};
use crate::view::ssd::{ResizeEdge, SsdPart, hit_test_ssd};
use crate::view::{MaximizeState, StackingLayer, View};
use crate::workspace::WorkspaceManager;

/// Metadata a sandbox engine attaches with `wp_security_context_v1`.
#[derive(Debug, Clone, Default)]
pub struct SandboxMeta {
    pub engine: Option<String>,
    pub app_id: Option<String>,
    pub instance: Option<String>,
}

#[derive(Default)]
pub struct GefachClientState {
    pub security: std::sync::Mutex<Option<SandboxMeta>>,
    xwayland: bool,
}

impl GefachClientState {
    pub fn sandboxed(meta: SandboxMeta) -> Self {
        Self {
            security: std::sync::Mutex::new(Some(meta)),
            xwayland: false,
        }
    }

    /// The Wayland client inserted for the `Xwayland` process.
    pub fn xwayland() -> Self {
        Self {
            security: std::sync::Mutex::new(None),
            xwayland: true,
        }
    }

    pub fn is_sandboxed(&self) -> bool {
        self.security.lock().ok().is_some_and(|g| g.is_some())
    }

    pub fn is_xwayland(&self) -> bool {
        self.xwayland
    }
}

impl ClientData for GefachClientState {
    fn initialized(&self, _client_id: wayland_server::backend::ClientId) {}
    fn disconnected(
        &self,
        _client_id: wayland_server::backend::ClientId,
        _reason: wayland_server::backend::DisconnectReason,
    ) {
    }
}

/// Privileged globals stay hidden from a client that carries a security context.
pub fn client_is_sandboxed(client: &wayland_server::Client) -> bool {
    client.get_data::<GefachClientState>().is_some_and(GefachClientState::is_sandboxed)
}

/// `xwayland_shell_v1` and the keyboard grab are visible only to this client.
pub fn client_is_xwayland(client: &wayland_server::Client) -> bool {
    client.get_data::<GefachClientState>().is_some_and(GefachClientState::is_xwayland)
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
    pub last_configured_size: Size<i32, Logical>,
}

const USER_SERIAL_SECS: u64 = 5;

/// How long a `MoveToCenter` keeps correcting after `ResizeTo`. Clients apply
/// the configure later, and mpv then commits the video aspect instead of the
/// requested box. The window stays put at its top-left, so the visible center
/// drifts up and left until we place it again.
const CENTER_HOLD: Duration = Duration::from_secs(2);

struct CenterHold {
    view_id: u64,
    spec: MoveToCenterOutputs,
    /// Committed size last seen. The next different size is the client's real one.
    seen: (i32, i32),
    until: Instant,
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
    pub icons: AppIconCache,

    // Desktop state
    pub outputs: Vec<OutputState>,
    pub views: Vec<View>,
    pub next_view_id: u64,
    pub active_view_id: Option<u64>,
    pub focused_layer_surface: Option<WlSurface>,
    /// Most recently focused view ids, front is newest. `order="focus"` reads this.
    pub focus_history: Vec<u64>,
    pub workspaces: WorkspaceManager,
    pub open_menu: Option<OpenMenu>,
    pub cycle: Option<CycleState>,
    pub dockapps: DockappManager,
    pub dock_drag: Option<DockDragState>,
    pub pending_dock_press: Option<PendingDockPress>,
    pub burn_animations: Vec<BurnAnimation>,
    pub keybinds_inhibited: bool,
    pub cascade_counter: usize,
    /// PZDCguard degraded mode state.
    pub pzdc_guard: PzdcGuardState,

    // Keyboard layout & modifier-chord tracking
    pub active_layout_index: usize,
    pub mod_chord_peak: Modifiers,
    pub mod_chord_dirty: bool,
    /// Evdev keycodes currently held. Repeats are ignored so XKB modifier
    /// refcounts cannot stick after a single physical release.
    pub keys_down: HashSet<u32>,
    /// Presses swallowed by a keybind. The matching release is swallowed too,
    /// otherwise the focused client sees a key-up for a shortcut it never got.
    pub consumed_keys: HashSet<u32>,
    pub layout_ipc: Option<LayoutIpcServer>,

    // Interactive grabs & pointer state
    pub cursor_pos: Point<f64, Logical>,
    pub cursor_icon: CursorIcon,
    /// The pointer is over client content, so the client's cursor request is drawn.
    pub cursor_from_client: bool,
    pub cursor_hidden: bool,
    pub cursor_last_activity: Instant,
    pub cursor_manager: CursorManager,
    pub interactive_move: Option<InteractiveMove>,
    /// View currently moved by `xdg_toplevel_drag_v1`, if the drag is still positioning it.
    pub toplevel_drag_view: Option<u64>,
    pub interactive_resize: Option<InteractiveResize>,
    pub snap_preview: Option<SnapPreview>,
    pub pending_press: Option<PendingButtonPress>,
    pub last_click: Option<(
        crate::config::mousebind::MouseButton,
        crate::config::mousebind::MouseContext,
        Instant,
        Point<f64, Logical>,
    )>,
    pub last_hover_view: Option<u64>,
    /// Pointer-button and key serials from the last few seconds. An
    /// `xdg_activation_v1` token is honored only when it names one of these.
    pub user_serials: VecDeque<(u32, Instant)>,
    /// Tokens issued for a fresh user serial. `Activate` consumes one.
    pub valid_activation: VecDeque<String>,
    /// In-progress activation tokens, keyed by the token object's protocol id.
    pub activation_pending: HashMap<ObjectId, Option<u32>>,
    /// Source surfaces passed to `xdg_activation_token_v1.set_surface`.
    pub activation_pending_surfaces: HashMap<ObjectId, WlSurface>,

    // Session lock
    pub session_locked: bool,
    pub lock_surfaces: HashMap<String, LockSurfaceHandle>,

    // Backend callbacks (set by DRM backend to trigger VT switch or mode change)
    pub pending_vt_switch: Option<i32>,
    pub pending_reconfigure: bool,
    pub pending_output_reconfig: bool,
    /// When to post the "Reconfigured" D-Bus notification. Set one second after
    /// a reload so mako is not asked to draw in the middle of the reconfigure.
    /// Another reload before it fires postpones the same notice.
    pub reconfigure_notify_at: Option<Instant>,
    /// `MoveToCenter` waiting for the client to commit the size it will show.
    center_holds: Vec<CenterHold>,

    // Event-driven redraw & protocol sync flags
    pub needs_redraw: u64,
    pub desktop_state_dirty: bool,
    pub xwayland_sync_dirty: bool,
    /// ASCII donut on the empty outputs. Cleared when a client buffer is shown.
    pub boot_splash: bool,
    pub(crate) splash_a: f32,
    pub(crate) splash_b: f32,
    splash_clock: Option<Instant>,
    /// Surfaces whose committed `wl_surface.frame` callback has not been done.
    /// Painted surfaces are signaled from the backend; this list also covers
    /// ones the frame culled, so a client is not left waiting with no redraw.
    pending_frame_surfaces: Vec<WlSurface>,

    // Wayland protocol states (custom pure-Rust stack)
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: LayerShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat: SeatState,
    pub pointer_constraints: Vec<PointerConstraint>,
    pub data_device_state: DataDeviceState,
    pub session_lock_state: SessionLockState,
    pub dmabuf_state: Option<DmabufState>,
    pub output_mgmt: OutputManagementState,
    pub screencopy: ScreencopyState,
    pub image_copy: ImageCopyCaptureState,
    pub labwc: LabwcExt,
    pub xwayland: crate::xwayland::XwaylandState,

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

        let mut theme = Theme::load(rc.theme_name.as_deref(), config_dir.as_deref(), merge_config);
        theme.apply_overwrite(&rc.theme_overwrite);
        theme.apply_border_overwrites(&rc.theme_border_overwrites, config_dir.as_deref());
        let menu_path = find_config_file("menu.xml", config_dir.as_deref(), merge_config);
        let menu_config = MenuConfig::load_from_path(menu_path.as_deref());
        let font = FontRenderer::load(Some(&rc.font_active_window.family));
        let mut dockapps = DockappManager::new();
        dockapps.load_from_config(&rc, &theme, &font);
        let workspaces = WorkspaceManager::new(&rc);

        let compositor_state = CompositorState::new(&display_handle);
        let xdg_shell_state = XdgShellState::new(&display_handle, rc.decoration.draw_ssd());
        let layer_shell_state = LayerShellState::new(&display_handle);
        let shm_state = ShmState::new(&display_handle);
        let output_manager_state = OutputManagerState::new_with_xdg_output(&display_handle);
        let layout_str = build_xkb_layout_string(&rc.keyboard_layouts);
        let seat = SeatState::new(
            &display_handle,
            "seat0",
            &layout_str,
            rc.repeat_delay.max(50),
            rc.repeat_rate.max(1),
        );
        let data_device_state = DataDeviceState::new(&display_handle);
        let session_lock_state = SessionLockState::new(&display_handle);
        let output_mgmt = OutputManagementState::new(&display_handle);
        let screencopy = ScreencopyState::new(&display_handle);
        let image_copy = ImageCopyCaptureState::new(&display_handle);
        let labwc = LabwcExt::new(&display_handle);
        let xwayland = crate::xwayland::XwaylandState::new(&display_handle, rc.xwayland);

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
            icons: AppIconCache::default(),
            outputs: Vec::new(),
            views: Vec::new(),
            next_view_id: 1,
            active_view_id: None,
            focused_layer_surface: None,
            focus_history: Vec::new(),
            workspaces,
            open_menu: None,
            cycle: None,
            dockapps,
            dock_drag: None,
            pending_dock_press: None,
            burn_animations: Vec::new(),
            keybinds_inhibited: false,
            cascade_counter: 0,
            pzdc_guard: PzdcGuardState::new(),
            active_layout_index: 0,
            mod_chord_peak: Modifiers::empty(),
            mod_chord_dirty: false,
            keys_down: HashSet::new(),
            consumed_keys: HashSet::new(),
            layout_ipc: None,
            cursor_pos: Point::from((640.0, 360.0)),
            cursor_icon: CursorIcon::Default,
            cursor_from_client: false,
            cursor_hidden: false,
            cursor_last_activity: Instant::now(),
            cursor_manager: CursorManager::new(),
            interactive_move: None,
            toplevel_drag_view: None,
            interactive_resize: None,
            snap_preview: None,
            pending_press: None,
            last_click: None,
            last_hover_view: None,
            user_serials: VecDeque::new(),
            valid_activation: VecDeque::new(),
            activation_pending: HashMap::new(),
            activation_pending_surfaces: HashMap::new(),
            session_locked: false,
            lock_surfaces: HashMap::new(),
            pending_vt_switch: None,
            pending_reconfigure: false,
            pending_output_reconfig: false,
            reconfigure_notify_at: None,
            center_holds: Vec::new(),
            needs_redraw: u64::MAX,
            desktop_state_dirty: true,
            xwayland_sync_dirty: true,
            boot_splash: true,
            splash_a: 0.0,
            splash_b: 0.0,
            splash_clock: None,
            pending_frame_surfaces: Vec::new(),
            compositor_state,
            xdg_shell_state,
            layer_shell_state,
            shm_state,
            output_manager_state,
            seat,
            pointer_constraints: Vec::new(),
            data_device_state,
            session_lock_state,
            dmabuf_state: None,
            output_mgmt,
            screencopy,
            image_copy,
            labwc,
            xwayland,
            clock_start: Instant::now(),
        }
    }

    #[inline]
    pub fn mark_all_outputs_dirty(&mut self) {
        self.needs_redraw = u64::MAX;
    }

    /// Step the donut by the time since the previous call. Speed stays the same
    /// whether the output paints at 60 Hz or the loop wakes late.
    pub fn advance_boot_splash(&mut self) {
        if !self.boot_splash || self.pzdc_guard_active() {
            return;
        }
        let now = Instant::now();
        let dt = match self.splash_clock.replace(now) {
            Some(prev) => now.saturating_duration_since(prev).as_secs_f32(),
            None => 0.016,
        };
        let dt = dt.clamp(0.0, 0.05);
        let tau = std::f32::consts::TAU;
        self.splash_a = (self.splash_a + dt * 1.2) % tau;
        self.splash_b = (self.splash_b + dt * 0.6) % tau;
    }

    #[inline]
    pub fn mark_output_dirty(&mut self, output_index: usize) {
        if output_index < 64 {
            self.needs_redraw |= 1u64 << output_index;
        } else {
            self.needs_redraw = u64::MAX;
        }
    }

    pub fn mark_output_named_dirty(&mut self, name: &str) {
        if let Some(index) = self.outputs.iter().position(|o| o.name == name) {
            self.mark_output_dirty(index);
        } else {
            self.mark_all_outputs_dirty();
        }
    }

    /// Repaint the cursor sprite at `pos` on the outputs it covers.
    pub fn mark_cursor_dirty_at(&mut self, pos: Point<f64, Logical>) {
        let (w, h, hx, hy) = {
            let img = self.cursor_manager.get(self.cursor_icon);
            (img.buffer.width, img.buffer.height, img.hotspot.x, img.hotspot.y)
        };
        let pad = 8;
        self.mark_rect_dirty(Rectangle::new(
            Point::new(pos.x.round() as i32 - hx - pad, pos.y.round() as i32 - hy - pad),
            Size::new(w + pad * 2, h + pad * 2),
        ));
    }

    pub fn mark_rect_dirty(&mut self, rect: Rectangle<i32, Logical>) {
        if self.outputs.is_empty() {
            self.needs_redraw = u64::MAX;
            return;
        }
        let mut mask = self.needs_redraw;
        for (i, o) in self.outputs.iter().enumerate() {
            if !o.enabled {
                continue;
            }
            if o.logical_geometry().intersection(rect).is_some() {
                if i < 64 {
                    mask |= 1u64 << i;
                } else {
                    mask = u64::MAX;
                }
            }
        }
        self.needs_redraw = mask;
    }

    #[inline]
    pub fn output_needs_redraw(&self, output_index: usize) -> bool {
        if output_index < 64 {
            (self.needs_redraw & (1u64 << output_index)) != 0
        } else {
            self.needs_redraw != 0
        }
    }

    #[inline]
    pub fn clear_output_redraw(&mut self, output_index: usize) {
        if output_index < 64 && self.needs_redraw != u64::MAX {
            self.needs_redraw &= !(1u64 << output_index);
        } else if output_index < 64 {
            let n = self.outputs.len().min(64);
            let mask = if n == 64 {
                u64::MAX
            } else {
                (1u64 << n) - 1
            };
            self.needs_redraw = mask & !(1u64 << output_index);
        }
    }

    #[inline]
    pub fn mark_desktop_dirty(&mut self) {
        self.desktop_state_dirty = true;
        self.xwayland_sync_dirty = true;
        self.mark_all_outputs_dirty();
    }

    pub fn pzdc_guard_active(&self) -> bool {
        self.pzdc_guard.is_active()
    }

    fn new_snap_preview(
        &self,
        edge: crate::view::snap::SnapEdge,
        target: Rectangle<i32, Logical>,
    ) -> SnapPreview {
        if self.pzdc_guard_active() {
            SnapPreview::settled(edge, target)
        } else {
            SnapPreview::start(edge, target, Instant::now(), &self.rc)
        }
    }

    /// Enter PZDCguard degraded mode. `forced` keeps it active until debug nopzdc.
    pub fn enter_pzdc_guard(&mut self, reason: &str, forced: bool) -> bool {
        let now = Instant::now();
        if self.pzdc_guard.is_active() {
            if forced {
                self.pzdc_guard.activate(now, self.rc.pzdc_guard_retry_ms, true);
            }
            return false;
        }
        let transitioned = self.pzdc_guard.activate(now, self.rc.pzdc_guard_retry_ms, forced);
        if !transitioned {
            return false;
        }
        info!("PZDCguard activated ({reason}); rendering in degraded mode");
        self.burn_animations.clear();
        if let Some(preview) = self.snap_preview.as_mut() {
            preview.animation_done = true;
        }
        if let Some(cycle) = self.cycle.as_mut() {
            cycle.preview = false;
            cycle.thumbs.clear();
            cycle.style = crate::config::rcxml::WindowSwitcherOsdStyle::Classic;
            cycle.osd_buffer = None;
        }
        let texture = crate::pzdc_guard::baked_texture()
            .map(|tex| (tex.pixels.as_slice(), tex.width, tex.height));
        self.dockapps.set_pzdc_guard(true, &self.theme, texture);
        crate::config::session::notify_session(PZDC_NOTIFICATION);
        self.mark_all_outputs_dirty();
        true
    }

    /// Leave PZDCguard degraded mode.
    pub fn exit_pzdc_guard(&mut self) -> bool {
        let transitioned = self.pzdc_guard.deactivate();
        if !transitioned {
            return false;
        }
        info!("PZDCguard deactivated; restoring normal rendering");
        self.dockapps.set_pzdc_guard(false, &self.theme, None);
        self.mark_all_outputs_dirty();
        true
    }

    /// Debug control: force PZDCguard on (`pzdc`) or leave it (`nopzdc`).
    pub fn force_pzdc_guard(&mut self, active: bool) {
        if active {
            if self.pzdc_guard.is_active() {
                self.pzdc_guard.activate(Instant::now(), self.rc.pzdc_guard_retry_ms, true);
            } else {
                self.enter_pzdc_guard("debug pzdc", true);
            }
        } else if self.pzdc_guard.is_active() {
            self.exit_pzdc_guard();
        } else {
            self.pzdc_guard.deactivate();
        }
        self.mark_all_outputs_dirty();
    }

    pub(crate) fn sync_pzdc_guard_request(&mut self) -> bool {
        let requested = crate::pzdc_guard::take_pzdc_guard_request();
        if requested && self.rc.pzdc_guard_graceful_degradation {
            self.enter_pzdc_guard("allocation failure", false)
        } else {
            false
        }
    }

    fn tick_pzdc_guard(&mut self, now: Instant) -> bool {
        let mut redraw = self.sync_pzdc_guard_request();
        if self.pzdc_guard.retry_due(now) {
            if crate::pzdc_guard::recovery_ready() {
                redraw |= self.exit_pzdc_guard();
            } else {
                self.pzdc_guard.schedule_retry(now, self.rc.pzdc_guard_retry_ms);
            }
        }
        redraw
    }

    pub fn snap_preview_animating_rect(&self) -> Option<Rectangle<i32, Logical>> {
        self.snap_preview.filter(|p| !p.animation_done).map(|p| p.target)
    }

    pub fn next_timer_wait(&self) -> Option<Duration> {
        if crate::pzdc_guard::has_pzdc_guard_request() {
            return Some(Duration::ZERO);
        }
        let now = Instant::now();
        let mut wait: Option<Duration> = None;
        if let Some(d) = self.workspaces.osd_remaining(now) {
            wait = Some(wait.map_or(d, |cur| cur.min(d)));
        }
        if let Some(at) = self.reconfigure_notify_at {
            let rem = at.saturating_duration_since(now);
            wait = Some(wait.map_or(rem, |cur| cur.min(rem)));
        }
        if let Some(d) = crate::protocols::feedback::next_idle_wait(self) {
            wait = Some(wait.map_or(d, |cur| cur.min(d)));
        }
        if self.rc.hide_cursor && !self.cursor_hidden {
            let delay = Duration::from_millis(self.rc.hide_cursor_delay_ms);
            let rem =
                delay.saturating_sub(now.saturating_duration_since(self.cursor_last_activity));
            wait = Some(wait.map_or(rem, |cur| cur.min(rem)));
        }
        if let Some(d) = self.dockapps.next_tick_wait(now) {
            wait = Some(wait.map_or(d, |cur| cur.min(d)));
        }
        if let Some(at) = self.pzdc_guard.next_retry_at() {
            let rem = at.saturating_duration_since(now);
            wait = Some(wait.map_or(rem, |cur| cur.min(rem)));
        }
        wait
    }

    pub fn on_surface_commit(&mut self, surface: &WlSurface) {
        crate::xwayland::on_commit(self, surface);
        self.on_pointer_constraint_surface_commit(surface);
        let scale = self.primary_output_index().map(|i| self.outputs[i].scale).unwrap_or(1.0);
        SurfaceData::set_preferred_scale(surface, scale);

        if let Some(idx) = self.view_index_by_surface(surface) {
            let vid = self.views[idx].id;
            if self.views[idx].toplevel.commit_pending_geometry() {
                self.views[idx].mark_ssd_dirty();
            }
            let unmapped = SurfaceData::of(surface).is_some_and(|data| {
                let size = data.inner.lock().unwrap().logical_size();
                size.w <= 0 || size.h <= 0
            });
            if unmapped {
                self.detach_unmapped_toplevel_drag(surface);
            } else if let Some(idx) = self.view_index_by_id(vid) {
                self.views[idx].pending_close_burn = None;
            }
            self.place_view_if_needed(vid);
            self.note_view_size_changed(vid);
            if !unmapped {
                self.maybe_start_burn_open(vid);
            }
            if let Some(idx) = self.view_index_by_id(vid) {
                let prev = self.views[idx].last_damage_bounds;
                let now = self.views[idx].damage_bounds(&self.theme, &self.rc);
                self.views[idx].last_damage_bounds = Some(now);
                if let Some(old) = prev {
                    self.mark_rect_dirty(old);
                }
                self.mark_rect_dirty(now);
            } else {
                self.mark_all_outputs_dirty();
            }
            return;
        }

        if let Some(popup) = self.xdg_shell_state.popups.iter().find(|p| p.wl_surface == *surface) {
            popup.commit_pending_geometry();
            self.mark_all_outputs_dirty();
            return;
        }

        let mut matched_layer: Option<(LayerSurfaceHandle, Size<i32, Logical>, usize)> = None;
        for (oi, out) in self.outputs.iter_mut().enumerate() {
            let out_sz = out.logical_geometry().size;
            if let Some((ls, geo)) = out.layer_map.find_by_surface(surface) {
                ls.apply_pending();
                out.layer_map.arrange(out_sz);
                let sz =
                    out.layer_map.find_by_surface(surface).map(|(_, g)| g.size).unwrap_or(geo.size);
                matched_layer = Some((ls, sz, oi));
                break;
            }
        }
        if let Some((ls, sz, oi)) = matched_layer {
            // A later set_size (mako grows or shrinks the toast) must be answered
            // with another configure. Mako does not request a new frame until it
            // gets that event, so the previous buffer stays on screen and clicks
            // do not repaint it.
            let w = sz.w.max(0) as u32;
            let h = sz.h.max(0) as u32;
            if !ls.initial_configure_sent() || ls.configured_size() != (w, h) {
                ls.send_configure(w, h);
            }
            self.sync_keyboard_focus();
            self.mark_output_dirty(oi);
            self.refresh_outputs_and_notify();
            return;
        }

        self.mark_all_outputs_dirty();
    }

    /// A commit carried `wl_surface.frame`. Remember the surface until the
    /// next presented refresh signals it.
    pub fn note_frame_callback(&mut self, surface: &WlSurface) {
        self.pending_frame_surfaces.retain(Resource::is_alive);
        if !self.pending_frame_surfaces.iter().any(|queued| queued == surface) {
            self.pending_frame_surfaces.push(surface.clone());
        }
    }

    /// `wl_callback.done` for every committed frame request, including surfaces
    /// this refresh did not paint. Electron will not commit again until the
    /// callback arrives.
    pub fn send_queued_frame_callbacks(&mut self, time_msec: u32) {
        let pending = std::mem::take(&mut self.pending_frame_surfaces);
        for surface in pending {
            if surface.is_alive() {
                crate::wayland::compositor::send_surface_frame_callbacks(&surface, time_msec);
            }
        }
    }

    /// Deliver `wl_callback.done` for layer surfaces that were not in the
    /// presented scene. A culled toast still has to hear the callback, or
    /// mako never commits the frame that removes it.
    pub fn send_layer_frame_callbacks(&self, output_index: usize, time_msec: u32) {
        let Some(out) = self.outputs.get(output_index) else {
            return;
        };
        for ls in out.layer_map.layers() {
            let wl = ls.wl_surface();
            crate::wayland::compositor::send_surface_frame_callbacks(&wl, time_msec);
        }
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
        let mut best_idx: Option<usize> = None;
        let mut best_dist_sq = f64::MAX;
        for (i, o) in self.outputs.iter().enumerate() {
            if !o.enabled {
                continue;
            }
            let r = o.logical_geometry();
            if pt.x >= r.loc.x as f64
                && pt.y >= r.loc.y as f64
                && pt.x < (r.loc.x + r.size.w) as f64
                && pt.y < (r.loc.y + r.size.h) as f64
            {
                return Some(i);
            }
            let min_x = r.loc.x as f64;
            let min_y = r.loc.y as f64;
            let max_x = (r.loc.x + r.size.w - 1).max(r.loc.x) as f64;
            let max_y = (r.loc.y + r.size.h - 1).max(r.loc.y) as f64;
            let cx = pt.x.clamp(min_x, max_x);
            let cy = pt.y.clamp(min_y, max_y);
            let dx = pt.x - cx;
            let dy = pt.y - cy;
            let d2 = dx * dx + dy * dy;
            if d2 < best_dist_sq {
                best_dist_sq = d2;
                best_idx = Some(i);
            }
        }
        best_idx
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

    /// Alt and Super still held when a window-switcher cycle is opened.
    /// Shift is omitted so Shift+Alt+Tab can reverse without committing.
    pub fn switcher_opener_mods(&self) -> Modifiers {
        Modifiers::from_state(&self.seat.keyboard.modifier_state()).normalized()
            & (Modifiers::ALT | Modifiers::SUPER)
    }

    pub fn should_show_switcher_osd_on_output(&self, output_index: usize) -> bool {
        if !self.rc.switcher_osd_show {
            return false;
        }
        match &self.rc.switcher_output_filter {
            WindowSwitcherOutputFilter::All => true,
            WindowSwitcherOutputFilter::Cursor => {
                let target = self
                    .output_index_at_point(self.cursor_pos)
                    .or_else(|| self.primary_output_index());
                target == Some(output_index)
            }
            WindowSwitcherOutputFilter::Focused => self.active_output_index() == Some(output_index),
            WindowSwitcherOutputFilter::Primary => {
                self.primary_output_index() == Some(output_index)
            }
            WindowSwitcherOutputFilter::Named(name) => {
                let target = self
                    .outputs
                    .iter()
                    .position(|o| o.enabled && o.name.eq_ignore_ascii_case(name))
                    .or_else(|| self.primary_output_index());
                target == Some(output_index)
            }
        }
    }

    pub fn usable_area_at(&self, pt: Point<f64, Logical>) -> Rectangle<i32, Logical> {
        if let Some(idx) = self.output_index_at_point(pt) {
            self.outputs[idx].usable_area
        } else {
            Rectangle::new(Point::from((0, 0)), Size::from((1280, 720)))
        }
    }

    pub fn clamp_cursor(&mut self, proposed: Point<f64, Logical>) -> Point<f64, Logical> {
        if self.pointer_is_locked() {
            return self.cursor_pos;
        }
        let mut inside = false;
        let mut has_any = false;
        let mut best = proposed;
        let mut best_dist_sq = f64::MAX;
        for o in &self.outputs {
            if !o.enabled {
                continue;
            }
            has_any = true;
            let r = o.logical_geometry();
            let min_x = r.loc.x as f64;
            let min_y = r.loc.y as f64;
            let max_x = (r.loc.x + r.size.w - 1).max(r.loc.x) as f64;
            let max_y = (r.loc.y + r.size.h - 1).max(r.loc.y) as f64;
            if proposed.x >= min_x
                && proposed.x <= max_x
                && proposed.y >= min_y
                && proposed.y <= max_y
            {
                inside = true;
                best = proposed;
                break;
            }
            let cx = proposed.x.clamp(min_x, max_x);
            let cy = proposed.y.clamp(min_y, max_y);
            let dx = proposed.x - cx;
            let dy = proposed.y - cy;
            let d2 = dx * dx + dy * dy;
            if d2 < best_dist_sq {
                best_dist_sq = d2;
                best = Point::from((cx, cy));
            }
        }
        let clamped = if has_any && !inside {
            best
        } else {
            proposed
        };
        let clamped = self.clamp_pointer_constraints(clamped);
        if self.cursor_pos != clamped || self.cursor_hidden {
            let old = self.cursor_pos;
            self.mark_cursor_dirty_at(old);
            self.mark_cursor_dirty_at(clamped);
        }
        self.cursor_pos = clamped;
        self.cursor_last_activity = Instant::now();
        self.cursor_hidden = false;
        clamped
    }

    /// Recompute layout bounds & usable area for all outputs, and notify `zwlr_output_manager_v1`.
    pub fn refresh_outputs_and_notify(&mut self) {
        let old_usables: Vec<Rectangle<i32, Logical>> =
            self.outputs.iter().map(|out| out.usable_area).collect();
        let mut base_areas: Vec<(String, bool, bool, Rectangle<i32, Logical>)> =
            Vec::with_capacity(self.outputs.len());
        let mut out_geos: Vec<Rectangle<i32, Logical>> = Vec::with_capacity(self.outputs.len());
        {
            let GefachState {
                outputs,
                rc,
                ..
            } = self;
            let margins = &rc.margins;
            for out in outputs.iter_mut() {
                out.apply_state_to_wayland();
                let out_geo = out.logical_geometry();
                let out_sz = out_geo.size;
                out.layer_map.arrange(out_sz);
                let non_excl = out.layer_map.non_exclusive_zone();

                let mut base_usable = if non_excl.size.w > 0 && non_excl.size.h > 0 {
                    Rectangle::new(
                        Point::from((
                            out.position.x + non_excl.loc.x,
                            out.position.y + non_excl.loc.y,
                        )),
                        non_excl.size,
                    )
                } else {
                    out_geo
                };
                for m in margins {
                    let applies = match &m.output {
                        None => true,
                        Some(target) => target.eq_ignore_ascii_case(&out.name),
                    };
                    if applies {
                        base_usable.loc.x += m.left;
                        base_usable.loc.y += m.top;
                        base_usable.size.w = (base_usable.size.w - m.left - m.right).max(1);
                        base_usable.size.h = (base_usable.size.h - m.top - m.bottom).max(1);
                    }
                }
                base_areas.push((out.name.clone(), out.enabled, out.primary, base_usable));
                out_geos.push(out_geo);
            }
        }
        self.dockapps.recompute_layout(&base_areas);
        let mut changed_outputs: Vec<(usize, Rectangle<i32, Logical>, Rectangle<i32, Logical>)> =
            Vec::new();
        for (oi, out) in self.outputs.iter_mut().enumerate() {
            let insets = self.dockapps.reserved_insets_for_output(oi);
            let usable = reserve_dock_insets(base_areas[oi].3, insets);
            if out.usable_area != usable {
                changed_outputs.push((oi, usable, out_geos[oi]));
            }
            out.usable_area = usable;
        }
        let mut donors: Vec<(Rectangle<i32, Logical>, Rectangle<i32, Logical>)> = Vec::new();
        if !changed_outputs.is_empty() {
            let active_id = self.active_view_id;
            for view_idx in 0..self.views.len() {
                let fitted = self.views[view_idx].fullscreen
                    || self.views[view_idx].maximized.is_both()
                    || self.views[view_idx].tiled.is_some();
                let Some(old_bounds) = self.views[view_idx].constrained_outer.or_else(|| {
                    fitted.then(|| self.views[view_idx].frame_geometry(&self.theme, &self.rc))
                }) else {
                    continue;
                };
                let center = Point::from((
                    old_bounds.loc.x as f64 + old_bounds.size.w as f64 * 0.5,
                    old_bounds.loc.y as f64 + old_bounds.size.h as f64 * 0.5,
                ));
                let Some(oi) = self.output_index_at_point(center) else {
                    continue;
                };
                let Some(&(_, new_usable, out_geo)) =
                    changed_outputs.iter().find(|(changed_oi, _, _)| *changed_oi == oi)
                else {
                    continue;
                };
                let view = &mut self.views[view_idx];
                if view.fullscreen {
                    view.constrained_outer = Some(out_geo);
                    if view.location != out_geo.loc {
                        view.location = out_geo.loc;
                        view.send_configure(Some(view.id) == active_id, Some(out_geo.size));
                        view.mark_ssd_dirty();
                    }
                } else if view.maximized.is_both() {
                    let metrics = view.ssd_metrics(&self.theme, &self.rc);
                    let client = outer_to_client_rect(new_usable, metrics);
                    view.constrained_outer = Some(new_usable);
                    if old_bounds != new_usable {
                        view.location = client.loc;
                        view.hold_client_position = true;
                        view.send_configure(Some(view.id) == active_id, Some(client.size));
                        view.mark_ssd_dirty();
                        donors.push((old_bounds, new_usable));
                    }
                } else if let Some(edge) = view.tiled {
                    let metrics = view.ssd_metrics(&self.theme, &self.rc);
                    let outer = snap_outer_geometry(edge, new_usable, self.rc.gap);
                    let client = outer_to_client_rect(outer, metrics);
                    view.constrained_outer = Some(outer);
                    if old_bounds != outer {
                        view.location = client.loc;
                        view.hold_client_position = true;
                        view.send_configure(Some(view.id) == active_id, Some(client.size));
                        view.mark_ssd_dirty();
                        donors.push((old_bounds, outer));
                    }
                } else {
                    view.constrained_outer = None;
                }
            }
        }
        let cur = self.cursor_pos;
        let _ = self.clamp_cursor(cur);
        self.shift_views_for_dock_resistance(&old_usables, &donors);
        self.mark_desktop_dirty();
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
        self.theme.apply_overwrite(&self.rc.theme_overwrite);
        self.theme
            .apply_border_overwrites(&self.rc.theme_border_overwrites, self.config_dir.as_deref());
        let menu_path = find_config_file("menu.xml", self.config_dir.as_deref(), self.merge_config);
        self.menu_config = MenuConfig::load_from_path(menu_path.as_deref());
        self.font = FontRenderer::load(Some(&self.rc.font_active_window.family));
        self.dock_drag = None;
        self.pending_dock_press = None;
        self.dockapps.load_from_config(&self.rc, &self.theme, &self.font);
        if self.pzdc_guard_active() {
            let texture = crate::pzdc_guard::baked_texture()
                .map(|tex| (tex.pixels.as_slice(), tex.width, tex.height));
            self.dockapps.set_pzdc_guard(true, &self.theme, texture);
        }
        self.cursor_manager.reload();
        self.workspaces.reconfigure(&self.rc);
        self.dismiss_menu();
        self.dismiss_switcher(true);
        self.mod_chord_peak = Modifiers::empty();
        self.mod_chord_dirty = false;
        // Re-apply keyboard layouts & repeat info from rc.xml
        let layout_str = build_xkb_layout_string(&self.rc.keyboard_layouts);
        let repeat_rate = self.rc.repeat_rate.max(1);
        let repeat_delay = self.rc.repeat_delay.max(50);
        if self.seat.keyboard.reload_keymap(&layout_str) {
            self.seat.keyboard.replay_held_modifiers(&self.keys_down);
        }
        self.seat.keyboard.set_repeat_info(repeat_rate, repeat_delay);
        let max_idx = self.rc.keyboard_layouts.len().max(1);
        let clamped_idx = self.active_layout_index % max_idx;
        self.set_layout_index(clamped_idx);
        let burn_open_enabled =
            self.rc.burn_my_window_enable_on_open && self.rc.burn_my_window_duration_ms > 0;
        let burn_close_enabled =
            self.rc.burn_my_window_enable_on_close && self.rc.burn_my_window_duration_ms > 0;
        if !burn_open_enabled || !burn_close_enabled {
            self.burn_animations.retain(|anim| match anim.direction {
                BurnDirection::Open => burn_open_enabled,
                BurnDirection::Close => burn_close_enabled,
            });
        }
        if !burn_close_enabled {
            for v in &mut self.views {
                v.pending_close_burn = None;
            }
        }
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
                out.transform = ocfg.transform.to_transform();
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
                        if out.current_mode != Some(chosen) {
                            out.current_mode = Some(chosen);
                            out.pending_mode_change = Some(chosen);
                        }
                    }
                }
            }
        }
        if !self.rc.outputs.is_empty() {
            self.pending_output_reconfig = true;
        }
        self.refresh_outputs_and_notify();
        self.icons.release_session_cache();
        crate::runtime::trim_heap();
        self.reconfigure_notify_at = Some(Instant::now() + Duration::from_secs(1));
    }

    pub fn dismiss_menu(&mut self) {
        if self.open_menu.take().is_some() {
            crate::runtime::trim_heap();
        }
    }

    pub fn view_index_by_id(&self, id: u64) -> Option<usize> {
        self.views.iter().position(|v| v.id == id)
    }

    pub fn view_index_by_surface(&self, surface: &WlSurface) -> Option<usize> {
        self.views.iter().position(|v| v.toplevel.same_surface(surface))
    }

    pub fn register_new_view(&mut self, toplevel: ToplevelHandle, ssd_enabled: bool) -> u64 {
        let id = self.next_view_id;
        self.next_view_id += 1;
        let ws = self.workspaces.current;
        let mut view = View::new(id, toplevel, ws, ssd_enabled);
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
        crate::xwayland::finish_pending_view(self);
        self.place_view_if_needed(id);
        announce_foreign_toplevel(self, id);
        self.focus_view(Some(id));
        for action in matched_actions {
            self.execute_action(&action, Some(id));
        }
        self.maybe_start_burn_open(id);
        self.mark_desktop_dirty();
        id
    }

    pub fn place_view_if_needed(&mut self, id: u64) {
        let Some(idx) = self.view_index_by_id(id) else {
            return;
        };
        if self.views[idx].placed {
            return;
        }
        let surface = self.views[idx].toplevel.try_wl_surface();
        let claimed =
            self.data_device_state.current_toplevel_attachment().is_some_and(|attached| {
                attached
                    .toplevel
                    .data::<ToplevelHandle>()
                    .and_then(|handle| handle.try_wl_surface())
                    == surface
            });
        if claimed {
            self.sync_toplevel_drag_window();
            return;
        }
        let geom = self.views[idx].toplevel.geometry();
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
            .filter(|v| v.id != id && v.placed && v.is_visible_on_workspace(ws))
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

    pub fn has_active_burn_animations(&self) -> bool {
        !self.burn_animations.is_empty()
    }

    pub fn has_live_burn_for_view(&self, view_id: u64, now: Instant) -> bool {
        self.burn_animations.iter().any(|anim| {
            matches!(anim.source, BurnSource::LiveView(id) if id == view_id)
                && !anim.is_finished(now)
        })
    }

    pub fn mark_active_burn_animations_dirty(&mut self) {
        let rects: Vec<Rectangle<i32, Logical>> =
            self.burn_animations.iter().map(BurnAnimation::padded_rect).collect();
        for rect in rects {
            self.mark_rect_dirty(rect);
        }
    }

    pub fn tick_burn_animations(&mut self, now: Instant) -> bool {
        if self.burn_animations.is_empty() {
            return false;
        }
        let mut dirty_rects = Vec::new();
        let mut removed = false;
        let mut keep = Vec::with_capacity(self.burn_animations.len());
        let views = &self.views;
        for anim in self.burn_animations.drain(..) {
            let dead_live = match anim.source {
                BurnSource::LiveView(vid) => {
                    views.iter().find(|v| v.id == vid).is_none_or(|v| v.minimized)
                }
                BurnSource::ClosedSnapshot(_) => false,
            };
            if anim.is_finished(now) || dead_live {
                dirty_rects.push(anim.padded_rect());
                removed = true;
            } else {
                keep.push(anim);
            }
        }
        self.burn_animations = keep;
        for rect in dirty_rects {
            self.mark_rect_dirty(rect);
        }
        removed || !self.burn_animations.is_empty()
    }

    pub fn maybe_start_burn_open(&mut self, view_id: u64) {
        if self.pzdc_guard_active() {
            if let Some(idx) = self.view_index_by_id(view_id) {
                self.views[idx].burn_opened = true;
            }
            return;
        }
        let Some(idx) = self.view_index_by_id(view_id) else {
            return;
        };
        if self.views[idx].burn_opened
            || !self.views[idx].placed
            || self.views[idx].minimized
            || self.toplevel_drag_view == Some(view_id)
        {
            return;
        }
        let has_buffer = self.views[idx].toplevel.try_wl_surface().is_some_and(|surface| {
            let sz = SurfaceData::logical_size(&surface);
            sz.w > 0 && sz.h > 0
        });
        if !has_buffer {
            return;
        }
        self.views[idx].burn_opened = true;
        if !self.rc.burn_my_window_enable_on_open
            || self.rc.burn_my_window_duration_ms == 0
            || !self.views[idx].is_visible_on_workspace(self.workspaces.current)
        {
            return;
        }
        let capture_rect = self.views[idx].damage_bounds(&self.theme, &self.rc);
        if capture_rect.size.w <= 0 || capture_rect.size.h <= 0 {
            return;
        }
        let workspace = self.views[idx].workspace;
        let omnipresent = self.views[idx].omnipresent;
        let stacking = self.views[idx].stacking;
        self.burn_animations
            .retain(|anim| !matches!(anim.source, BurnSource::LiveView(id) if id == view_id));
        let anim = BurnAnimation::open(
            view_id,
            self.rc.burn_my_window_theme,
            self.rc.burn_my_window_duration_ms,
            capture_rect,
            workspace,
            omnipresent,
            stacking,
            Instant::now(),
        )
        .with_origin(crate::render::burn::normalized_origin(capture_rect, self.cursor_pos));
        let dirty = anim.padded_rect();
        self.burn_animations.push(anim);
        self.mark_rect_dirty(dirty);
    }

    pub fn capture_view_burn_snapshot(&mut self, idx: usize) -> Option<BurnWindowSnapshot> {
        if self.pzdc_guard_active()
            || !self.rc.burn_my_window_enable_on_close
            || self.rc.burn_my_window_duration_ms == 0
        {
            return None;
        }
        let current_ws = self.workspaces.current;
        let active_view_id = self.active_view_id;
        let hide_floating = self.rc.disable_floating_render;
        let moving_id = self.interactive_move.as_ref().map(|mv| mv.view_id);
        let drag_id = self.toplevel_drag_view;

        let GefachState {
            views,
            theme,
            rc,
            font,
            ..
        } = self;
        let view = views.get_mut(idx)?;
        if !view.is_visible_on_workspace(current_ws) || (!view.burn_opened && !view.placed) {
            return None;
        }
        let capture_rect = view.damage_bounds(theme, rc);
        if capture_rect.size.w <= 0 || capture_rect.size.h <= 0 {
            return None;
        }
        let is_active = Some(view.id) == active_view_id;
        let view_loc = view.location;
        let shaded = view.shaded;
        let metrics = view.ssd_metrics(theme, rc);
        let client_size = view.display_client_size(theme, rc);
        let cap_loc = capture_rect.loc;

        let ssd_titlebar = view.ensure_ssd_cache(is_active, theme, rc, font).and_then(|ssd| {
            ssd.titlebar.as_ref().map(|(buf, offset, sz)| {
                (
                    buf.clone(),
                    Point::new(
                        view_loc.x + offset.x - cap_loc.x,
                        view_loc.y + offset.y - cap_loc.y,
                    ),
                    *sz,
                )
            })
        });

        let mut ssd_borders = Vec::new();
        let mut ssd_border_pixels = Vec::new();
        if !shaded && metrics.border_width > 0 && client_size.h > 0 {
            if let Some(ssd) = view.cached_ssd.as_ref() {
                if !ssd.side_borders.is_empty() {
                    for (buf, offset, sz) in &ssd.side_borders {
                        ssd_border_pixels.push((
                            buf.clone(),
                            Point::new(
                                view_loc.x + offset.x - cap_loc.x,
                                view_loc.y + offset.y - cap_loc.y,
                            ),
                            *sz,
                        ));
                    }
                }
            }
            if ssd_border_pixels.is_empty() {
                let bw = metrics.border_width;
                let outer_w = (client_size.w + bw * 2).max(1);
                let border_color = if is_active {
                    theme.active.border.primary_color()
                } else {
                    theme.inactive.border.primary_color()
                }
                .to_color32f();
                ssd_borders.push((
                    Rectangle::new(
                        Point::new(view_loc.x - bw - cap_loc.x, view_loc.y - cap_loc.y),
                        Size::new(bw, client_size.h),
                    ),
                    border_color,
                ));
                ssd_borders.push((
                    Rectangle::new(
                        Point::new(view_loc.x + client_size.w - cap_loc.x, view_loc.y - cap_loc.y),
                        Size::new(bw, client_size.h),
                    ),
                    border_color,
                ));
                ssd_borders.push((
                    Rectangle::new(
                        Point::new(
                            view_loc.x - bw - cap_loc.x,
                            view_loc.y + client_size.h - cap_loc.y,
                        ),
                        Size::new(outer_w, bw),
                    ),
                    border_color,
                ));
            }
        }

        let mut surfaces = Vec::new();
        let hide_content =
            crate::render::hides_dragged_content(hide_floating, moving_id, drag_id, view.id);
        if !shaded && !hide_content {
            if let Some(surface) = view.toplevel.try_wl_surface() {
                let win_geo = view.toplevel.geometry();
                let origin = Point::new(
                    view_loc.x - win_geo.loc.x - cap_loc.x,
                    view_loc.y - win_geo.loc.y - cap_loc.y,
                );
                let clip_local = view.constrained_outer.map(|bounds| {
                    let cc = outer_to_client_rect(bounds, metrics);
                    Rectangle::new(Point::new(cc.loc.x - cap_loc.x, cc.loc.y - cap_loc.y), cc.size)
                });
                collect_burn_surface_parts(&surface, origin, clip_local, &mut surfaces, 0);
            }
        }

        if ssd_titlebar.is_none()
            && ssd_borders.is_empty()
            && ssd_border_pixels.is_empty()
            && surfaces.is_empty()
        {
            return None;
        }
        Some(BurnWindowSnapshot {
            outer_rect: capture_rect,
            workspace: view.workspace,
            omnipresent: view.omnipresent,
            stacking: view.stacking,
            ssd_titlebar,
            ssd_borders,
            ssd_border_pixels,
            surfaces,
        })
    }

    pub fn capture_closing_burn_for_surface(&mut self, surface: &WlSurface) {
        if self.pzdc_guard_active()
            || !self.rc.burn_my_window_enable_on_close
            || self.rc.burn_my_window_duration_ms == 0
        {
            return;
        }
        let Some(idx) = self.view_index_by_surface(surface) else {
            return;
        };
        if self.views[idx].pending_close_burn.is_some() {
            return;
        }
        if let Some(snapshot) = self.capture_view_burn_snapshot(idx) {
            self.views[idx].pending_close_burn = Some(snapshot);
        }
    }

    pub fn start_burn_close_for_view(&mut self, idx: usize) {
        let Some(view_id) = self.views.get(idx).map(|v| v.id) else {
            return;
        };
        self.burn_animations
            .retain(|anim| !matches!(anim.source, BurnSource::LiveView(id) if id == view_id));
        let pending = self.views[idx].pending_close_burn.take();
        if self.pzdc_guard_active()
            || !self.rc.burn_my_window_enable_on_close
            || self.rc.burn_my_window_duration_ms == 0
        {
            return;
        }
        let snapshot = pending.or_else(|| self.capture_view_burn_snapshot(idx));
        if let Some(snapshot) = snapshot {
            let origin =
                crate::render::burn::normalized_origin(snapshot.outer_rect, self.cursor_pos);
            let anim = BurnAnimation::close(
                self.rc.burn_my_window_theme,
                self.rc.burn_my_window_duration_ms,
                snapshot,
                Instant::now(),
            )
            .with_origin(origin);
            let dirty = anim.padded_rect();
            self.burn_animations.push(anim);
            self.mark_rect_dirty(dirty);
        }
    }

    pub fn start_burn_close_for_view_id(&mut self, view_id: u64) {
        if let Some(idx) = self.view_index_by_id(view_id) {
            self.start_burn_close_for_view(idx);
        }
    }

    pub fn prune_dead_views(&mut self) -> bool {
        let dead_ids: Vec<u64> =
            self.views.iter().filter(|v| !v.is_alive()).map(|v| v.id).collect();
        if dead_ids.is_empty() {
            return false;
        }
        for &id in &dead_ids {
            self.start_burn_close_for_view_id(id);
            close_foreign_toplevel(self, id);
        }
        self.views.retain(|v| v.is_alive());
        self.focus_history.retain(|id| !dead_ids.contains(id));
        for &id in &dead_ids {
            self.workspaces.remove_show_desktop_view(id);
        }
        if self
            .cycle
            .as_ref()
            .is_some_and(|c| c.entries.iter().any(|e| dead_ids.contains(&e.view_id)))
        {
            self.dismiss_switcher(true);
        }
        if self.active_view_id.is_some_and(|id| dead_ids.contains(&id)) {
            self.active_view_id = None;
            let ws = self.workspaces.current;
            let next =
                self.views.iter().rev().find(|v| v.is_visible_on_workspace(ws)).map(|v| v.id);
            self.focus_view(next);
        }
        self.mark_desktop_dirty();
        true
    }

    /// Remember a serial that was delivered for a real key or pointer button.
    pub fn note_user_serial(&mut self, serial: u32) {
        self.prune_user_serials();
        self.user_serials.push_back((serial, Instant::now()));
    }

    fn prune_user_serials(&mut self) {
        let now = Instant::now();
        self.user_serials.retain(|(_, at)| {
            now.saturating_duration_since(*at) <= Duration::from_secs(USER_SERIAL_SECS)
        });
        while self.user_serials.len() > 64 {
            self.user_serials.pop_front();
        }
    }

    /// `None` and a serial older than a few seconds are not a user gesture.
    pub fn user_serial_is_fresh(&mut self, serial: Option<u32>) -> bool {
        let Some(serial) = serial else {
            return false;
        };
        self.prune_user_serials();
        self.user_serials.iter().any(|(stored, _)| *stored == serial)
    }

    pub fn has_fresh_user_serial(&mut self) -> bool {
        self.prune_user_serials();
        !self.user_serials.is_empty()
    }

    pub fn root_surface(&self, surface: &WlSurface) -> WlSurface {
        let mut cur = surface.clone();
        for _ in 0..32 {
            let parent = SurfaceData::of(&cur).and_then(|sd| {
                sd.inner.lock().unwrap().subsurface_parent.as_ref().and_then(|w| w.upgrade().ok())
            });
            match parent {
                Some(p) => cur = p,
                None => break,
            }
        }
        cur
    }

    pub fn surface_is_currently_focused(&self, surface: &WlSurface) -> bool {
        let root = self.root_surface(surface);
        let focused_view = self
            .active_view_id
            .and_then(|id| self.view_index_by_id(id))
            .is_some_and(|i| self.views[i].toplevel.same_surface(&root));
        focused_view || self.focused_layer_surface.as_ref() == Some(&root)
    }

    pub fn activation_token_allowed(
        &mut self,
        serial: Option<u32>,
        surface: Option<&WlSurface>,
    ) -> bool {
        if self.user_serial_is_fresh(serial) {
            return true;
        }
        surface.is_some_and(|s| self.surface_is_currently_focused(s))
            && self.has_fresh_user_serial()
    }

    pub fn output_has_fullscreen_view(&self, out_idx: usize) -> bool {
        let Some(out) = self.outputs.get(out_idx) else {
            return false;
        };
        let out_geo = out.logical_geometry();
        let ws = self.workspaces.current;
        self.views
            .iter()
            .any(|v| view_is_fullscreen_on_output(v, ws, out_geo, &self.theme, &self.rc))
    }

    pub fn output_has_focused_fullscreen_view(&self, out_idx: usize) -> bool {
        if self.focused_layer_surface.is_some() {
            return false;
        }
        let Some(out) = self.outputs.get(out_idx) else {
            return false;
        };
        let Some(active_id) = self.active_view_id else {
            return false;
        };
        let Some(view) = self.views.iter().find(|v| v.id == active_id) else {
            return false;
        };
        view_is_fullscreen_on_output(
            view,
            self.workspaces.current,
            out.logical_geometry(),
            &self.theme,
            &self.rc,
        )
    }

    pub fn dock_draws_above(&self, dock_idx: usize) -> bool {
        if self.dock_drag.is_some_and(|d| d.dock_idx == dock_idx) {
            return true;
        }
        let Some(panel) = self.dockapps.panels.get(dock_idx) else {
            return false;
        };
        panel.config.behavior.draws_above_with_fullscreen(
            self.output_has_fullscreen_view(panel.output_index),
            self.output_has_focused_fullscreen_view(panel.output_index),
        )
    }

    pub fn exclusive_layer_surface(&self) -> Option<WlSurface> {
        for layer in [Layer::Overlay, Layer::Top] {
            for out in &self.outputs {
                if !out.enabled {
                    continue;
                }
                let layers = out.layer_map.layers_on(layer);
                if let Some((ls, _)) =
                    layers.into_iter().rev().find(|(h, _)| h.has_exclusive_keyboard())
                {
                    return Some(ls.wl_surface());
                }
            }
        }
        None
    }

    fn layer_surface_accepts_on_demand(&self, wl: &WlSurface) -> bool {
        self.outputs
            .iter()
            .find_map(|out| out.layer_map.find_by_surface(wl))
            .is_some_and(|(ls, _)| ls.accepts_keyboard_on_demand())
    }

    fn apply_keyboard_surface(&mut self, focus_surface: Option<WlSurface>) {
        let focus_client = focus_surface.as_ref().and_then(|surface| surface.client());
        self.seat.keyboard.set_focus(focus_surface.clone(), next_serial());
        crate::xwayland::note_keyboard_focus(self);
        let primary = self.rc.primary_selection;
        let dh = self.display_handle.clone();
        self.data_device_state.on_keyboard_focus(&dh, focus_client.as_ref(), primary);
        crate::protocols::input_ext::ime_surface_focus(self, focus_surface);
    }

    pub fn sync_keyboard_focus(&mut self) {
        if self.session_locked {
            let lock_surface = self.lock_surfaces.values().find_map(|handle| {
                let surface = handle.wl_surface().clone();
                surface.is_alive().then_some(surface)
            });
            if self.seat.keyboard.focus_needs_send(lock_surface.as_ref()) {
                self.apply_keyboard_surface(lock_surface);
            }
            return;
        }
        let desired = if let Some(excl) = self.exclusive_layer_surface() {
            self.focused_layer_surface = Some(excl.clone());
            Some(excl)
        } else if self
            .focused_layer_surface
            .as_ref()
            .is_some_and(|wl| self.layer_surface_accepts_on_demand(wl))
        {
            self.focused_layer_surface.clone()
        } else {
            self.focused_layer_surface = None;
            self.active_view_id.and_then(|tid| self.keyboard_target_for_view(tid))
        };
        if self.seat.keyboard.focus_needs_send(desired.as_ref()) {
            self.apply_keyboard_surface(desired);
        } else {
            crate::xwayland::note_keyboard_focus(self);
        }
    }

    /// Run after `Display::dispatch_clients` and before `flush_clients`.
    ///
    /// An exclusive layer that dies with its client is destroyed inside
    /// `wl_client_destroy`. `wl_keyboard.enter` for the window underneath is
    /// queued there and sometimes never leaves the server. Syncing again here
    /// sends it once the destructor has returned.
    pub fn after_dispatch(&mut self) {
        crate::protocols::drm_ext::finish_image_info(self);
        self.sync_keyboard_focus();
    }

    /// Seat target for `id`. An X11 window with a live keyboard grab is the grab
    /// surface; every other view is its toplevel.
    fn keyboard_target_for_view(&self, id: u64) -> Option<WlSurface> {
        let idx = self.view_index_by_id(id)?;
        let view = &self.views[idx];
        if view.x11_window.is_some() {
            if let Some(grab) = crate::xwayland::keyboard_grab_surface(self) {
                return Some(grab);
            }
        }
        view.toplevel.try_wl_surface()
    }

    pub fn focus_layer_surface_on_demand(&mut self, surface: WlSurface) {
        if self.session_locked {
            return;
        }
        if self.exclusive_layer_surface().is_some() {
            return;
        }
        if self.layer_surface_accepts_on_demand(&surface) {
            self.focused_layer_surface = Some(surface);
            self.sync_keyboard_focus();
        }
    }

    pub fn on_layer_surface_removed(&mut self, wl: &WlSurface) {
        let mut removed = false;
        for out in &mut self.outputs {
            if out.layer_map.unmap_by_surface(wl) {
                removed = true;
                out.layer_map.arrange(out.logical_geometry().size);
            }
        }
        if self.focused_layer_surface.as_ref() == Some(wl) {
            self.focused_layer_surface = None;
        }
        self.sync_keyboard_focus();
        self.sync_pointer_focus();
        if removed {
            self.mark_all_outputs_dirty();
            self.refresh_outputs_and_notify();
        }
    }

    pub fn focus_view(&mut self, target_id: Option<u64>) {
        let target_id = target_id.map(|tid| self.modal_focus_target(tid));
        if let Some(tid) = target_id {
            if let Some(idx) = self.view_index_by_id(tid) {
                if self.views[idx].minimized {
                    self.views[idx].minimized = false;
                    self.views[idx].mark_ssd_dirty();
                }
                if self.views[idx].is_on_workspace(self.workspaces.current) {
                    self.workspaces.clear_show_desktop(self.workspaces.current);
                }
            }
        }
        if self.active_view_id == target_id {
            if let Some(id) = target_id {
                self.note_focus(id);
            }
            if self.focused_layer_surface.is_some() && self.exclusive_layer_surface().is_none() {
                self.focused_layer_surface = None;
                self.sync_keyboard_focus();
            }
            self.sync_pointer_focus();
            return;
        }
        let prev = self.active_view_id;
        self.active_view_id = target_id;
        if let Some(id) = target_id {
            self.note_focus(id);
        }

        if let Some(pid) = prev {
            if let Some(idx) = self.view_index_by_id(pid) {
                self.views[idx].mark_ssd_dirty();
                self.views[idx].send_configure(false, None);
            }
        }

        if let Some(tid) = target_id {
            if let Some(idx) = self.view_index_by_id(tid) {
                self.views[idx].minimized = false;
                self.views[idx].mark_ssd_dirty();
                self.views[idx].send_configure(true, None);
            }
        }

        if self.exclusive_layer_surface().is_none() {
            self.focused_layer_surface = None;
        }
        self.sync_keyboard_focus();
        self.sync_pointer_focus();
        self.mark_desktop_dirty();
    }

    /// Send `wl_pointer.enter`/`leave` when the surface under a still cursor changed.
    /// A raise or Alt-Tab does not move the pointer, so without this the wheel keeps
    /// hitting the window that used to be on top.
    pub fn sync_pointer_focus(&mut self) {
        if self.session_locked
            || self.interactive_move.is_some()
            || self.interactive_resize.is_some()
            || self.open_menu.is_some()
            || self.data_device_state.drag_grabbing()
            || self.seat.pointer.buttons_down > 0
        {
            return;
        }
        let under = self.surface_under(self.cursor_pos);
        let next = under.as_ref().map(|(surface, _)| surface);
        if self.seat.pointer.focused_surface() == next {
            return;
        }
        let time = self.now_msec();
        self.seat.pointer.motion(under, next_serial(), time, self.cursor_pos);
        self.seat.pointer.frame();
        self.refresh_pointer_constraints();
    }

    /// Ask the client to close. An X11 window gets `WM_DELETE_WINDOW`, or `KillClient` when
    /// `kill` is set. A Wayland toplevel gets `xdg_toplevel.close`.
    pub fn request_close(&mut self, id: u64, kill: bool) {
        let window = self.view_index_by_id(id).and_then(|idx| self.views[idx].x11_window);
        if let Some(idx) = self.view_index_by_id(id) {
            if window.is_none() || !kill {
                self.views[idx].toplevel.send_close();
            }
        }
        if let Some(window) = window {
            crate::xwayland::close_x11(self, window, kill);
        }
    }

    /// A modal child of `id` takes keyboard focus while it is mapped.
    fn modal_focus_target(&self, id: u64) -> u64 {
        let Some(idx) = self.view_index_by_id(id) else {
            return id;
        };
        let Some(surface) = self.views[idx].toplevel.try_wl_surface() else {
            return id;
        };
        self.views
            .iter()
            .rev()
            .find(|v| {
                v.modal && !v.minimized && v.toplevel.parent_surface().as_ref() == Some(&surface)
            })
            .map(|v| v.id)
            .unwrap_or(id)
    }

    pub fn activate_view(&mut self, view_id: u64) {
        let Some(idx) = self.view_index_by_id(view_id) else {
            return;
        };
        if !self.views[idx].is_on_workspace(self.workspaces.current) {
            let target_ws = self.views[idx].workspace;
            self.workspaces.switch_to(
                target_ws,
                self.rc.workspace_popup_time_ms,
                &self.theme,
                &self.font,
                self.rc.font_osd.size + 2.0,
            );
        }
        if let Some(idx) = self.view_index_by_id(view_id) {
            self.views[idx].minimized = false;
            self.views[idx].mark_ssd_dirty();
        }
        self.workspaces.clear_show_desktop(self.workspaces.current);
        self.raise_view(view_id);
        self.focus_view(Some(view_id));
    }

    fn note_focus(&mut self, id: u64) {
        self.focus_history.retain(|existing| *existing != id);
        self.focus_history.insert(0, id);
    }

    pub fn switcher_entries_for_current_workspace(&mut self) -> (Vec<CycleEntry>, Option<usize>) {
        self.prune_dead_views();
        let ws = self.workspaces.current;
        let stack_index: HashMap<u64, usize> =
            self.views.iter().enumerate().map(|(i, v)| (v.id, i)).collect();
        let mut ordered_ids: Vec<u64> = self
            .views
            .iter()
            .filter(|v| v.is_on_workspace(ws) && !v.skip_taskbar)
            .map(|v| v.id)
            .collect();
        let history = self.focus_history.clone();
        match self.rc.switcher_order {
            WindowSwitcherOrder::Focus => {
                ordered_ids.sort_by(|a, b| {
                    let ha = history.iter().position(|id| id == a);
                    let hb = history.iter().position(|id| id == b);
                    match (ha, hb) {
                        (Some(i), Some(j)) => i.cmp(&j),
                        (Some(_), None) => std::cmp::Ordering::Less,
                        (None, Some(_)) => std::cmp::Ordering::Greater,
                        (None, None) => {
                            stack_index.get(b).unwrap_or(&0).cmp(stack_index.get(a).unwrap_or(&0))
                        }
                    }
                });
            }
            WindowSwitcherOrder::Age => ordered_ids.sort_unstable(),
        }
        let active_index =
            self.active_view_id.and_then(|id| ordered_ids.iter().position(|x| *x == id));
        let specs: Vec<(u64, String, String, Option<String>, Option<(u32, u32, Vec<u8>)>)> =
            ordered_ids
                .iter()
                .filter_map(|id| {
                    let v = self.views.iter().find(|v| v.id == *id)?;
                    Some((
                        v.id,
                        v.display_label(),
                        v.app_id(),
                        v.client_icon_name.clone(),
                        v.client_icon_rgba.clone(),
                    ))
                })
                .collect();
        let font_sz = self.rc.switcher_osd_font_px();
        let icon_px = classic_icon_px(&self.font, font_sz);
        let theme_name = self.rc.icon_theme_name.clone();
        let fallback = self.rc.fallback_app_icon.clone();
        let mut entries = Vec::with_capacity(specs.len());
        for (id, label, app_id, client_name, client_rgba) in specs {
            let mut names = Vec::new();
            if let Some(name) = client_name.as_deref().filter(|name| !name.is_empty()) {
                names.push(name.to_string());
            }
            if !app_id.is_empty() {
                names.push(app_id);
            }
            let named = self.icons.icon_for_names(theme_name.as_deref(), &names, icon_px);
            let painted = named.or_else(|| {
                client_rgba.as_ref().and_then(|(w, h, bytes)| {
                    crate::icons::pixmap_from_premultiplied(*w, *h, bytes, icon_px)
                })
            });
            let icon = painted
                .or_else(|| self.icons.icon_for_app(theme_name.as_deref(), "", &fallback, icon_px));
            entries.push(CycleEntry {
                view_id: id,
                label,
                icon,
            });
        }
        (entries, active_index)
    }

    fn switcher_restore_snapshot(&self) -> SwitcherRestore {
        SwitcherRestore {
            focus: self.active_view_id,
            order: self.views.iter().map(|v| v.id).collect(),
            shaded: self.views.iter().filter(|v| v.shaded).map(|v| v.id).collect(),
            minimized: self.views.iter().filter(|v| v.minimized).map(|v| v.id).collect(),
        }
    }

    fn restore_switcher_baseline(&mut self, restore: &SwitcherRestore) {
        let mut ordered = Vec::with_capacity(self.views.len());
        for id in &restore.order {
            if let Some(idx) = self.views.iter().position(|v| v.id == *id) {
                ordered.push(self.views.remove(idx));
            }
        }
        ordered.append(&mut self.views);
        self.views = ordered;
        let shaded: HashSet<u64> = restore.shaded.iter().copied().collect();
        let minimized: HashSet<u64> = restore.minimized.iter().copied().collect();
        for view in &mut self.views {
            let want_shaded = shaded.contains(&view.id);
            let want_minimized = minimized.contains(&view.id);
            if view.shaded != want_shaded || view.minimized != want_minimized {
                view.shaded = want_shaded;
                view.minimized = want_minimized;
                view.mark_ssd_dirty();
            }
        }
    }

    /// Raise, unminimize and temporarily unshade the highlighted window.
    pub fn sync_switcher_visuals(&mut self) {
        let (restore, selected, preview, unshade) = {
            let Some(cycle) = self.cycle.as_ref() else {
                return;
            };
            (cycle.restore.clone(), cycle.selected_view_id(), cycle.preview, cycle.unshade)
        };
        self.restore_switcher_baseline(&restore);
        let Some(id) = selected else {
            self.sync_pointer_focus();
            return;
        };
        if unshade {
            if let Some(view) = self.views.iter_mut().find(|v| v.id == id) {
                if view.shaded {
                    view.shaded = false;
                    view.mark_ssd_dirty();
                }
            }
        }
        if !preview {
            self.sync_pointer_focus();
            return;
        }
        if let Some(view) = self.views.iter_mut().find(|v| v.id == id) {
            if view.minimized {
                view.minimized = false;
                view.mark_ssd_dirty();
            }
        }
        self.raise_view(id);
        self.focus_for_switcher_preview(id);
        self.sync_pointer_focus();
    }

    fn focus_for_switcher_preview(&mut self, id: u64) {
        if self.active_view_id == Some(id) {
            return;
        }
        let prev = self.active_view_id;
        self.active_view_id = Some(id);
        if let Some(pid) = prev {
            if let Some(idx) = self.view_index_by_id(pid) {
                self.views[idx].mark_ssd_dirty();
                self.views[idx].send_configure(false, None);
            }
        }
        if let Some(idx) = self.view_index_by_id(id) {
            self.views[idx].mark_ssd_dirty();
            self.views[idx].send_configure(true, None);
        }
        if self.exclusive_layer_surface().is_none() {
            self.focused_layer_surface = None;
        }
        self.sync_keyboard_focus();
    }

    pub fn dismiss_switcher(&mut self, restore_focus: bool) {
        let Some(cycle) = self.cycle.take() else {
            return;
        };
        let restore = cycle.restore.clone();
        self.restore_switcher_baseline(&restore);
        if restore_focus {
            self.focus_view(restore.focus);
            // focus_view unminimizes its target. Put shade and minimize back.
            self.restore_switcher_baseline(&restore);
        }
        self.sync_pointer_focus();
        self.icons.release_session_cache();
        crate::runtime::trim_heap();
    }

    pub fn commit_switcher(&mut self) {
        let Some(cycle) = self.cycle.take() else {
            return;
        };
        let selected = cycle.selected_view_id();
        let unshade = cycle.unshade;
        let was_shaded = selected.is_some_and(|id| cycle.restore.shaded.contains(&id));
        self.restore_switcher_baseline(&cycle.restore);
        self.icons.release_session_cache();
        crate::runtime::trim_heap();
        if let Some(id) = selected {
            if unshade && was_shaded {
                if let Some(view) = self.views.iter_mut().find(|v| v.id == id) {
                    view.shaded = false;
                    view.mark_ssd_dirty();
                }
            }
            self.activate_view(id);
            self.note_focus(id);
        }
    }

    pub fn raise_view(&mut self, id: u64) {
        let parent = self.view_index_by_id(id).and_then(|idx| {
            let v = self.views.remove(idx);
            let surface = v.toplevel.try_wl_surface();
            self.views.push(v);
            surface
        });
        let Some(parent) = parent else {
            return;
        };
        let children: Vec<u64> = self
            .views
            .iter()
            .filter(|v| v.toplevel.parent_surface().as_ref() == Some(&parent))
            .map(|v| v.id)
            .collect();
        for child in children {
            if let Some(idx) = self.view_index_by_id(child) {
                let v = self.views.remove(idx);
                self.views.push(v);
            }
        }
        self.mark_all_outputs_dirty();
        self.sync_pointer_focus();
    }

    pub fn lower_view(&mut self, id: u64) {
        if let Some(idx) = self.view_index_by_id(id) {
            let v = self.views.remove(idx);
            self.views.insert(0, v);
            self.mark_all_outputs_dirty();
            self.sync_pointer_focus();
        }
    }

    /// Hit-test a logical point across views (front-to-back respecting stacking layers).
    pub fn view_under(&self, pt: Point<f64, Logical>) -> Option<(u64, SsdPart)> {
        let ws = self.workspaces.current;
        for layer in [StackingLayer::Top, StackingLayer::Normal, StackingLayer::Bottom] {
            for view in self.views.iter().rev() {
                if view.dnd_passthrough
                    || view.stacking != layer
                    || !view.is_visible_on_workspace(ws)
                {
                    continue;
                }
                let metrics = view.ssd_metrics(&self.theme, &self.rc);
                let client = view.display_client_geometry(&self.theme, &self.rc);
                if let Some(part) =
                    hit_test_ssd(pt, client, view.shaded, metrics, &self.theme, &self.rc)
                {
                    return Some((view.id, part));
                }
            }
        }
        None
    }

    pub fn layer_surface_under(
        &self,
        pt: Point<f64, Logical>,
        layers: &[Layer],
    ) -> Option<LayerSurfaceHandle> {
        let oi = self.output_index_at_point(pt)?;
        let out_state = &self.outputs[oi];
        let out_loc = out_state.position;
        let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
        for &layer in layers {
            if let Some((ls, geo)) = out_state.layer_map.layer_under(layer, local_pt) {
                let surf_pt =
                    Point::from((local_pt.x - geo.loc.x as f64, local_pt.y - geo.loc.y as f64));
                if ls.surface_under(surf_pt).is_some() {
                    return Some(ls);
                }
            }
        }
        None
    }

    pub fn has_top_layer_under(&self, pt: Point<f64, Logical>) -> bool {
        self.layer_surface_under(pt, &[Layer::Overlay, Layer::Top]).is_some()
    }

    pub fn popup_window_origin(
        &self,
        popup: &crate::wayland::xdg_shell::PopupHandle,
    ) -> Option<(u64, Point<i32, Logical>)> {
        let ws = self.workspaces.current;
        let mut offset = popup.geometry.loc;
        let mut cur_parent = popup.parent.clone()?;
        for _ in 0..16 {
            if let Some(v) = self.views.iter().find(|v| v.toplevel.same_surface(&cur_parent)) {
                if !v.is_visible_on_workspace(ws) {
                    return None;
                }
                return Some((v.id, Point::new(v.location.x + offset.x, v.location.y + offset.y)));
            }
            if let Some(parent_popup) = self
                .xdg_shell_state
                .popups
                .iter()
                .find(|p| p.wl_surface == cur_parent && p.wl_surface.is_alive())
            {
                offset = Point::new(
                    offset.x + parent_popup.geometry.loc.x,
                    offset.y + parent_popup.geometry.loc.y,
                );
                cur_parent = parent_popup.parent.clone()?;
            } else {
                return None;
            }
        }
        None
    }

    pub fn popup_surface_origin(
        &self,
        popup: &crate::wayland::xdg_shell::PopupHandle,
    ) -> Option<(u64, Point<i32, Logical>)> {
        let (root_vid, win_origin) = self.popup_window_origin(popup)?;
        let geom_loc = popup.window_geometry().map(|g| g.loc).unwrap_or_default();
        Some((root_vid, Point::new(win_origin.x - geom_loc.x, win_origin.y - geom_loc.y)))
    }

    pub fn popup_under(
        &self,
        pt: Point<f64, Logical>,
    ) -> Option<(u64, WlSurface, Point<f64, Logical>)> {
        for p in self.xdg_shell_state.popups.iter().rev() {
            if !p.wl_surface.is_alive() {
                continue;
            }
            let Some((root_vid, surf_origin)) = self.popup_surface_origin(p) else {
                continue;
            };
            if self.views.iter().any(|view| view.id == root_vid && view.dnd_passthrough) {
                continue;
            }
            let rel = Point::new(pt.x - surf_origin.x as f64, pt.y - surf_origin.y as f64);
            if let Some((surf, local)) =
                crate::wayland::compositor::surface_hit_test(&p.wl_surface, rel)
            {
                return Some((root_vid, surf, local));
            }
        }
        None
    }

    pub fn dismiss_grabbed_popups(&mut self) {
        self.xdg_shell_state.popups.retain(|p| p.wl_surface.is_alive());
        for p in self.xdg_shell_state.popups.iter_mut().rev() {
            if p.grabbed {
                p.grabbed = false;
                if p.xdg_popup.is_alive() {
                    p.xdg_popup.popup_done();
                }
            }
        }
    }

    pub fn surface_under(
        &self,
        pt: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let hit = self.view_under(pt);
        self.surface_under_with_hit(pt, hit)
    }

    pub fn surface_under_with_hit(
        &self,
        pt: Point<f64, Logical>,
        cached_view_hit: Option<(u64, SsdPart)>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let out_idx = self.output_index_at_point(pt);
        if let Some(oi) = out_idx {
            let out_state = &self.outputs[oi];
            let out_loc = out_state.position;
            let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
            for layer in [Layer::Overlay] {
                if let Some((ls, geo)) = out_state.layer_map.layer_under(layer, local_pt) {
                    let surf_pt =
                        Point::from((local_pt.x - geo.loc.x as f64, local_pt.y - geo.loc.y as f64));
                    if let Some((surf, offset)) = ls.surface_under(surf_pt) {
                        return Some((surf, offset));
                    }
                }
            }
        }
        if let Some(hit) = crate::xwayland::unmanaged_under(self, pt) {
            return Some(hit);
        }
        if let Some(oi) = out_idx {
            let out_state = &self.outputs[oi];
            let out_loc = out_state.position;
            let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
            for layer in [Layer::Top] {
                if let Some((ls, geo)) = out_state.layer_map.layer_under(layer, local_pt) {
                    let surf_pt =
                        Point::from((local_pt.x - geo.loc.x as f64, local_pt.y - geo.loc.y as f64));
                    if let Some((surf, offset)) = ls.surface_under(surf_pt) {
                        return Some((surf, offset));
                    }
                }
            }
        }

        if let Some((_, surf, offset)) = self.popup_under(pt) {
            return Some((surf, offset));
        }

        if let Some((vid, SsdPart::Client)) = cached_view_hit {
            if let Some(v) = self.views.iter().find(|v| v.id == vid) {
                let win_geo = v.toplevel.geometry();
                let surf_origin = Point::<f64, Logical>::from((
                    (v.location.x - win_geo.loc.x) as f64,
                    (v.location.y - win_geo.loc.y) as f64,
                ));
                let rel = Point::from((pt.x - surf_origin.x, pt.y - surf_origin.y));
                if let Some((surf, offset)) = v.toplevel.surface_under(rel) {
                    return Some((surf, offset));
                }
                // The pointer is inside the window the client declared, but no
                // surface accepted it. Firefox paints into a subsurface with an
                // empty input region while the GTK toplevel buffer can be smaller
                // than xdg window geometry, so a size-only hit test drops the click
                // and the browser never sees the pointer. Keyboard focus is unaffected.
                if let Some(wl) = v.toplevel.try_wl_surface() {
                    let inside_window = win_geo.size.w > 0
                        && win_geo.size.h > 0
                        && Rectangle::new(win_geo.loc, win_geo.size).contains_f64(rel);
                    let input_allows = crate::wayland::compositor::SurfaceData::of(&wl)
                        .map(|d| {
                            d.inner
                                .lock()
                                .unwrap()
                                .input_region
                                .as_ref()
                                .is_none_or(|r| r.contains(rel))
                        })
                        .unwrap_or(true);
                    if inside_window && input_allows {
                        return Some((wl, rel));
                    }
                }
            }
        }

        if let Some(oi) = out_idx {
            let out_state = &self.outputs[oi];
            let out_loc = out_state.position;
            let local_pt = Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64));
            for layer in [Layer::Bottom, Layer::Background] {
                if let Some((ls, geo)) = out_state.layer_map.layer_under(layer, local_pt) {
                    let surf_pt =
                        Point::from((local_pt.x - geo.loc.x as f64, local_pt.y - geo.loc.y as f64));
                    if let Some((surf, offset)) = ls.surface_under(surf_pt) {
                        return Some((surf, offset));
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
                    let saved = self.views[idx].natural_geometry.take();
                    self.views[idx].maximized = MaximizeState::default();
                    self.views[idx].tiled = None;
                    self.views[idx].constrained_outer = None;
                    if let Some(nat) = saved {
                        self.views[idx].send_configure(true, Some(nat.size));
                        mv.start_location = Point::from((
                            cursor.x.round() as i32 - nat.size.w / 2,
                            cursor.y.round() as i32,
                        ));
                        mv.start_cursor = cursor;
                        self.views[idx].location = mv.start_location;
                    } else {
                        self.views[idx].toplevel.set_pending_size(None);
                        self.views[idx].send_configure(true, None);
                        mv.start_cursor = cursor;
                        mv.start_location = self.views[idx].location;
                    }
                    self.views[idx].mark_ssd_dirty();
                } else if !is_max {
                    self.views[idx].constrained_outer = None;
                    let proposed_client =
                        Point::from((mv.start_location.x + dx, mv.start_location.y + dy));
                    let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
                    let size = self.views[idx].client_geometry().size;
                    let proposed_outer = metrics.outer_rect(Rectangle::new(proposed_client, size));
                    let mut edge_strength = EdgeResistance::uniform(self.rc.screen_edge_strength);
                    if let Some(oi) = self.output_index_at_point(cursor) {
                        let insets = self.dockapps.reserved_insets_for_output(oi);
                        edge_strength.left += insets.resist_left;
                        edge_strength.right += insets.resist_right;
                        edge_strength.top += insets.resist_top;
                        edge_strength.bottom += insets.resist_bottom;
                    }
                    let resisted_outer = apply_screen_edge_resistance_per_edge(
                        proposed_outer,
                        usable,
                        edge_strength,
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
                self.snap_preview = match snap_edge {
                    Some(edge) => {
                        let target = snap_outer_geometry(edge, usable, self.rc.gap);
                        match self.snap_preview {
                            Some(prev) if prev.edge == edge && prev.target == target => Some(prev),
                            _ => Some(self.new_snap_preview(edge, target)),
                        }
                    }
                    None => None,
                };
                self.cursor_from_client = false;
                self.cursor_icon = CursorIcon::Grabbing;
                self.mark_desktop_dirty();
            }
            self.interactive_move = Some(mv);
            return;
        }

        if let Some(mut rz) = self.interactive_resize.take() {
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

                let new_loc = Point::from((x, y));
                let new_size = Size::from((w, h));
                let loc_changed = self.views[idx].location != new_loc;
                let size_changed = rz.last_configured_size != new_size;
                if loc_changed || size_changed {
                    self.views[idx].constrained_outer = None;
                    self.views[idx].location = new_loc;
                    if size_changed {
                        self.views[idx].send_configure(true, Some(new_size));
                        rz.last_configured_size = new_size;
                    }
                    self.mark_desktop_dirty();
                }
            }
            self.interactive_resize = Some(rz);
            return;
        }

        // Update hover icon & SSD hovered button
        self.update_hover_feedback(cursor);
    }

    pub fn update_hover_feedback(&mut self, cursor: Point<f64, Logical>) {
        let under = self.view_under(cursor);
        self.update_hover_feedback_with_hit(cursor, under);
    }

    pub fn update_hover_feedback_with_hit(
        &mut self,
        cursor: Point<f64, Logical>,
        under: Option<(u64, SsdPart)>,
    ) {
        if let Some(ref mut menu) = self.open_menu {
            let prev_sel = menu.selected;
            menu.update_hover(cursor, &self.theme, &self.font, self.rc.font_menu_item.size + 1.0);
            if menu.selected != prev_sel {
                self.mark_all_outputs_dirty();
            }
            self.assign_compositor_cursor(CursorIcon::Default);
            return;
        }

        let mut new_icon = CursorIcon::Default;
        let mut from_client = false;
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
                    from_client = true;
                    // Focus-follows-mouse if enabled
                    if self.rc.focus_follow_mouse && self.active_view_id != Some(vid) {
                        self.focus_view(Some(vid));
                        if self.rc.raise_on_focus {
                            self.raise_view(vid);
                        }
                    }
                }
            }
        } else if self.surface_under_with_hit(cursor, None).is_some() {
            from_client = true;
        }

        let mut redraw = if from_client {
            self.cursor_from_client != from_client
        } else {
            self.cursor_from_client || self.cursor_icon != new_icon
        };
        if let Some(prev_vid) = self.last_hover_view {
            if prev_vid != new_hover_view.unwrap_or(0) {
                if let Some(idx) = self.view_index_by_id(prev_vid) {
                    if self.views[idx].hovered_button.take().is_some() {
                        self.views[idx].mark_ssd_dirty();
                        redraw = true;
                    }
                }
            }
        }
        if let Some(vid) = new_hover_view {
            if let Some(idx) = self.view_index_by_id(vid) {
                if self.views[idx].hovered_button != new_hover_btn {
                    self.views[idx].hovered_button = new_hover_btn;
                    self.views[idx].mark_ssd_dirty();
                    redraw = true;
                }
            }
        }
        self.last_hover_view = new_hover_view;
        if from_client {
            self.cursor_from_client = true;
        } else {
            self.assign_compositor_cursor(new_icon);
        }
        if redraw {
            self.mark_all_outputs_dirty();
        }
    }

    /// A client cursor request arrived. Redraw when that request is what the pointer shows.
    pub fn note_client_cursor(&mut self) {
        if self.cursor_from_client
            && self.interactive_move.is_none()
            && self.interactive_resize.is_none()
            && self.open_menu.is_none()
        {
            self.mark_all_outputs_dirty();
        }
    }

    fn assign_compositor_cursor(&mut self, icon: CursorIcon) {
        self.cursor_from_client = false;
        self.cursor_icon = icon;
    }

    pub fn finish_interactive_grab(&mut self) {
        if let Some(mv) = self.interactive_move.take() {
            if let Some(edge) = mv.pending_snap {
                self.snap_view_to_edge(mv.view_id, edge);
            }
            self.snap_preview = None;
            self.assign_compositor_cursor(CursorIcon::Default);
            self.mark_desktop_dirty();
        }
        if self.interactive_resize.take().is_some() {
            self.assign_compositor_cursor(CursorIcon::Default);
            self.mark_desktop_dirty();
        }
    }

    /// Position the toplevel attached to the running drag and start moving it.
    pub fn sync_toplevel_drag_window(&mut self) {
        let Some((toplevel, x_offset, y_offset)) = self
            .data_device_state
            .current_toplevel_attachment()
            .map(|attached| (attached.toplevel.clone(), attached.x_offset, attached.y_offset))
        else {
            return;
        };
        let Some(handle) = toplevel.data::<ToplevelHandle>() else {
            return;
        };
        let Some(surface) = handle.try_wl_surface() else {
            return;
        };
        let Some(idx) = self.view_index_by_surface(&surface) else {
            return;
        };
        let geom = self.views[idx].toplevel.geometry();
        if geom.size.w <= 0 || geom.size.h <= 0 {
            return;
        }
        let id = self.views[idx].id;
        self.views[idx].dnd_passthrough = true;
        if self.interactive_move.as_ref().is_some_and(|mv| mv.view_id == id) {
            self.toplevel_drag_view = Some(id);
            return;
        }
        let cursor = self.cursor_pos;
        self.views[idx].constrained_outer = None;
        self.views[idx].location =
            Point::from((cursor.x.round() as i32 - x_offset, cursor.y.round() as i32 - y_offset));
        self.views[idx].placed = true;
        self.views[idx].mark_ssd_dirty();
        self.toplevel_drag_view = Some(id);
        self.raise_view(id);
        self.start_move(id);
    }

    /// Drop ended. Stop moving the attached window and let it take hits again.
    pub fn settle_toplevel_drag(&mut self, snap: bool) {
        for view in &mut self.views {
            view.dnd_passthrough = false;
        }
        let Some(id) = self.toplevel_drag_view.take() else {
            return;
        };
        if self.interactive_move.as_ref().is_some_and(|mv| mv.view_id == id) {
            if !snap {
                if let Some(mv) = &mut self.interactive_move {
                    mv.pending_snap = None;
                }
            }
            self.finish_interactive_grab();
        }
    }

    fn detach_unmapped_toplevel_drag(&mut self, surface: &WlSurface) {
        if !self.data_device_state.clear_toplevel_attachment_for_surface(surface) {
            return;
        }
        let id = self.view_index_by_surface(surface).map(|idx| self.views[idx].id);
        if let Some(idx) = self.view_index_by_surface(surface) {
            self.views[idx].dnd_passthrough = false;
        }
        if id.is_some() && self.toplevel_drag_view == id {
            self.settle_toplevel_drag(false);
        }
    }

    pub fn start_dock_drag_panel(&mut self, dock_idx: usize, cursor: Point<f64, Logical>) {
        let Some(panel) = self.dockapps.panels.get(dock_idx) else {
            return;
        };
        if !panel.is_visible() {
            return;
        }
        self.dock_drag = Some(DockDragState {
            dock_idx,
            start_cursor: cursor,
            start_dock_loc: panel.dock_rect.loc,
            candidate_output: panel.output_index,
            candidate_pos: panel.position,
            target_rect: panel.dock_rect,
            has_candidate: true,
        });
        self.cursor_from_client = false;
        self.cursor_icon = CursorIcon::Grabbing;
        self.mark_all_outputs_dirty();
    }

    pub fn start_dock_drag(&mut self, cursor: Point<f64, Logical>) {
        let dock_idx = self
            .dockapps
            .hit_test_panel(cursor)
            .map(|(d, _, _)| d)
            .or_else(|| self.dockapps.panels.iter().position(|p| p.is_visible()));
        if let Some(idx) = dock_idx {
            self.start_dock_drag_panel(idx, cursor);
        }
    }

    fn output_base_usable(&self, output_index: usize) -> Rectangle<i32, Logical> {
        let Some(out) = self.outputs.get(output_index) else {
            return Rectangle::new(Point::from((0, 0)), Size::from((1280, 720)));
        };
        let out_geo = out.logical_geometry();
        let non_excl = out.layer_map.non_exclusive_zone();
        let mut base = if non_excl.size.w > 0 && non_excl.size.h > 0 {
            Rectangle::new(
                Point::from((out.position.x + non_excl.loc.x, out.position.y + non_excl.loc.y)),
                non_excl.size,
            )
        } else {
            out_geo
        };
        for m in &self.rc.margins {
            let applies = match &m.output {
                None => true,
                Some(target) => target.eq_ignore_ascii_case(&out.name),
            };
            if applies {
                base.loc.x += m.left;
                base.loc.y += m.top;
                base.size.w = (base.size.w - m.left - m.right).max(1);
                base.size.h = (base.size.h - m.top - m.bottom).max(1);
            }
        }
        base
    }

    pub fn update_dock_drag(&mut self, cursor: Point<f64, Logical>) {
        let Some(mut drag) = self.dock_drag.take() else {
            return;
        };
        let Some(panel) = self.dockapps.panels.get(drag.dock_idx) else {
            self.snap_preview = None;
            return;
        };
        let tile_count = panel.len();
        let tile_size = panel.config.size;
        let gap = panel.config.gap;

        let target_oi = self
            .output_index_at_point(cursor)
            .or_else(|| self.primary_output_index())
            .unwrap_or(drag.candidate_output);
        let base_area = self.output_base_usable(target_oi);
        let mut best: Option<(usize, crate::dockapps::DockPosition, Rectangle<i32, Logical>)> =
            nearest_free_dock_position(cursor, base_area, |pos| {
                self.dockapps.is_position_occupied_by_other(target_oi, pos, drag.dock_idx)
            })
            .map(|pos| (target_oi, pos, base_area));

        if best.is_none() {
            let mut best_dist2 = f64::INFINITY;
            for (oi, out) in self.outputs.iter().enumerate() {
                if !out.enabled || oi == target_oi {
                    continue;
                }
                let area = self.output_base_usable(oi);
                let Some(pos) = nearest_free_dock_position(cursor, area, |p| {
                    self.dockapps.is_position_occupied_by_other(oi, p, drag.dock_idx)
                }) else {
                    continue;
                };
                let anchor = dock_anchor_point(pos, area);
                let dx = cursor.x - anchor.x;
                let dy = cursor.y - anchor.y;
                let d2 = dx * dx + dy * dy;
                if d2 < best_dist2 {
                    best_dist2 = d2;
                    best = Some((oi, pos, area));
                }
            }
        }

        if let Some((best_oi, best_pos, best_area)) = best {
            let target_rect = dock_rect_for(best_area, best_pos, tile_count, tile_size, gap);
            drag.candidate_output = best_oi;
            drag.candidate_pos = best_pos;
            drag.target_rect = target_rect;
            drag.has_candidate = true;

            let edge = dock_snap_edge(best_pos);
            self.snap_preview = match self.snap_preview {
                Some(prev) if prev.edge == edge && prev.target == target_rect => Some(prev),
                _ => Some(self.new_snap_preview(edge, target_rect)),
            };
        } else {
            drag.has_candidate = false;
            self.snap_preview = None;
        }
        self.dock_drag = Some(drag);
        self.cursor_from_client = false;
        self.cursor_icon = CursorIcon::Grabbing;
        self.mark_all_outputs_dirty();
    }

    pub fn finish_dock_drag(&mut self) {
        let Some(drag) = self.dock_drag.take() else {
            return;
        };
        self.snap_preview = None;
        self.assign_compositor_cursor(CursorIcon::Default);
        if drag.has_candidate
            && !self.dockapps.is_position_occupied_by_other(
                drag.candidate_output,
                drag.candidate_pos,
                drag.dock_idx,
            )
        {
            self.dockapps.set_panel_placement(
                drag.dock_idx,
                drag.candidate_output,
                drag.candidate_pos,
            );
        }
        self.refresh_outputs_and_notify();
        self.mark_desktop_dirty();
    }

    /// Move floating windows when the dock's reserved edge changes.
    ///
    /// Windows resting on the old usable edge follow it, so the previous side
    /// gives its `size + resistance` inset back and the new side takes it.
    /// Windows that merely overlap the new strip are pushed clear.
    pub fn shift_views_for_dock_resistance(
        &mut self,
        old_usables: &[Rectangle<i32, Logical>],
        donors: &[(Rectangle<i32, Logical>, Rectangle<i32, Logical>)],
    ) {
        let mut moved: Vec<(Rectangle<i32, Logical>, Rectangle<i32, Logical>)> = donors.to_vec();
        let mut updated = vec![false; self.views.len()];
        for idx in 0..self.views.len() {
            if self.views[idx].fullscreen
                || self.views[idx].maximized.is_both()
                || self.views[idx].tiled.is_some()
                || !self.views[idx].placed
                || self.views[idx].minimized
                || self.views[idx].fixed_position
            {
                continue;
            }
            let outer = self.views[idx].frame_geometry(&self.theme, &self.rc);
            let center = Point::from((
                outer.loc.x as f64 + outer.size.w as f64 * 0.5,
                outer.loc.y as f64 + outer.size.h as f64 * 0.5,
            ));
            let Some(oi) = self.output_index_at_point(center) else {
                continue;
            };
            let Some(new_usable) = self.outputs.get(oi).map(|out| out.usable_area) else {
                continue;
            };
            let old_usable = old_usables.get(oi).copied().unwrap_or(new_usable);
            let edges = self.dockapps.reserved_insets_for_output(oi).active_edges();
            let Some(new_outer) =
                relocate_outer_for_usable_change_edges(outer, old_usable, new_usable, &edges)
            else {
                continue;
            };
            self.apply_dock_outer(idx, outer, new_outer);
            moved.push((outer, new_outer));
            updated[idx] = true;
        }
        // A window stacked on one that already moved (Firefox over a snapped Kate,
        // in either order) is not itself flush with the usable edge, so the pass
        // above leaves it where it was. Follow the window under its center.
        let donors_now = moved;
        for idx in 0..self.views.len() {
            if updated[idx]
                || self.views[idx].fullscreen
                || self.views[idx].maximized.is_both()
                || self.views[idx].tiled.is_some()
                || !self.views[idx].placed
                || self.views[idx].minimized
                || self.views[idx].fixed_position
            {
                continue;
            }
            let outer = self.views[idx].frame_geometry(&self.theme, &self.rc);
            let mut best: Option<(i64, Rectangle<i32, Logical>)> = None;
            for (old, new) in &donors_now {
                let Some(followed) = follow_stacked_outer(outer, *old, *new) else {
                    continue;
                };
                let area = old.intersection(outer).map(|hit| hit.size.w as i64 * hit.size.h as i64);
                let Some(area) = area else {
                    continue;
                };
                if best.as_ref().is_none_or(|(best_area, _)| area > *best_area) {
                    best = Some((area, followed));
                }
            }
            if let Some((_, new_outer)) = best {
                self.apply_dock_outer(idx, outer, new_outer);
            }
        }
    }

    fn apply_dock_outer(
        &mut self,
        idx: usize,
        outer: Rectangle<i32, Logical>,
        new_outer: Rectangle<i32, Logical>,
    ) {
        let old_dmg = self.views[idx].damage_bounds(&self.theme, &self.rc);
        self.views[idx].hold_client_position = true;
        if new_outer.size != outer.size {
            let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
            let client = outer_to_client_rect(new_outer, metrics);
            let active = Some(self.views[idx].id) == self.active_view_id;
            self.views[idx].location = client.loc;
            self.views[idx].constrained_outer = Some(new_outer);
            self.views[idx].send_configure(active, Some(client.size));
            self.views[idx].mark_ssd_dirty();
        } else {
            let dx = new_outer.loc.x - outer.loc.x;
            let dy = new_outer.loc.y - outer.loc.y;
            self.views[idx].location =
                Point::from((self.views[idx].location.x + dx, self.views[idx].location.y + dy));
        }
        let new_dmg = self.views[idx].damage_bounds(&self.theme, &self.rc);
        self.views[idx].last_damage_bounds = Some(new_dmg);
        self.mark_rect_dirty(old_dmg);
        self.mark_rect_dirty(new_dmg);
    }

    pub fn start_move(&mut self, view_id: u64) {
        self.drop_center_hold(view_id);
        if let Some(idx) = self.view_index_by_id(view_id) {
            self.views[idx].hold_client_position = false;
            self.interactive_move = Some(InteractiveMove {
                view_id,
                start_cursor: self.cursor_pos,
                start_location: self.views[idx].location,
                pending_snap: None,
            });
            self.cursor_from_client = false;
            self.cursor_icon = CursorIcon::Grabbing;
        }
    }

    pub fn start_resize(&mut self, view_id: u64, edges: ResizeEdge) {
        self.drop_center_hold(view_id);
        if let Some(idx) = self.view_index_by_id(view_id) {
            self.views[idx].constrained_outer = None;
            self.views[idx].hold_client_position = false;
            let client = self.views[idx].client_geometry();
            self.interactive_resize = Some(InteractiveResize {
                view_id,
                edges,
                start_cursor: self.cursor_pos,
                start_client: client,
                last_configured_size: client.size,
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
            self.set_view_maximized_in(view_id, true, true, Some(usable));
            return;
        }
        self.views[idx].save_natural_geometry();
        self.views[idx].maximized = MaximizeState::default();
        self.views[idx].tiled = Some(edge);
        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
        let outer = snap_outer_geometry(edge, usable, self.rc.gap);
        let client = outer_to_client_rect(outer, metrics);
        self.views[idx].constrained_outer = Some(outer);
        self.views[idx].location = client.loc;
        self.views[idx].send_configure(Some(view_id) == self.active_view_id, Some(client.size));
        self.views[idx].mark_ssd_dirty();
        self.mark_desktop_dirty();
    }

    pub fn set_view_maximized(&mut self, view_id: u64, horiz: bool, vert: bool) {
        self.set_view_maximized_in(view_id, horiz, vert, None);
    }

    fn set_view_maximized_in(
        &mut self,
        view_id: u64,
        horiz: bool,
        vert: bool,
        usable_override: Option<Rectangle<i32, Logical>>,
    ) {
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
            self.views[idx].constrained_outer = None;
            if let Some(nat) = self.views[idx].natural_geometry.take() {
                self.views[idx].location = nat.loc;
                self.views[idx]
                    .send_configure(Some(view_id) == self.active_view_id, Some(nat.size));
            } else {
                self.views[idx].toplevel.set_pending_size(None);
                self.views[idx].send_configure(Some(view_id) == self.active_view_id, None);
            }
            self.views[idx].mark_ssd_dirty();
            self.mark_desktop_dirty();
            return;
        }

        let usable = usable_override.unwrap_or_else(|| {
            let g = self.views[idx].client_geometry();
            let center = Point::from((
                g.loc.x as f64 + g.size.w as f64 * 0.5,
                g.loc.y as f64 + g.size.h as f64 * 0.5,
            ));
            self.usable_area_at(center)
        });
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
        self.views[idx].constrained_outer = if horiz && vert {
            Some(target_outer)
        } else {
            None
        };
        self.views[idx].location = client.loc;
        self.views[idx].send_configure(Some(view_id) == self.active_view_id, Some(client.size));
        self.views[idx].mark_ssd_dirty();
        self.mark_desktop_dirty();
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
            self.views[idx].constrained_outer = Some(out_geo);
            self.views[idx].location = out_geo.loc;
            self.views[idx]
                .send_configure(Some(view_id) == self.active_view_id, Some(out_geo.size));
        } else {
            self.views[idx].fullscreen = false;
            self.views[idx].constrained_outer = None;
            if let Some(nat) = self.views[idx].natural_geometry.take() {
                self.views[idx].location = nat.loc;
                self.views[idx]
                    .send_configure(Some(view_id) == self.active_view_id, Some(nat.size));
            } else {
                self.views[idx].toplevel.set_pending_size(None);
                self.views[idx].send_configure(Some(view_id) == self.active_view_id, None);
            }
        }
        self.views[idx].mark_ssd_dirty();
        self.mark_desktop_dirty();
    }

    pub fn open_menu_by_id(&mut self, menu_id: &str, at_cursor: bool, target_view_id: Option<u64>) {
        let def = if menu_id == "client-list-combined-menu" {
            self.prune_dead_views();
            let ws = self.workspaces.current;
            let mut items: Vec<crate::menu::MenuItem> = self
                .views
                .iter()
                .rev()
                .filter(|v| !v.skip_taskbar)
                .map(|v| {
                    let base = v.display_label();
                    let label = if v.is_on_workspace(ws) {
                        base
                    } else {
                        let ws_name = self
                            .workspaces
                            .names
                            .get(v.workspace)
                            .map(String::as_str)
                            .unwrap_or("Workspace");
                        format!("[{ws_name}] {base}")
                    };
                    crate::menu::MenuItem::Action {
                        label,
                        actions: vec![Action::Raise, Action::Focus],
                        target_view_id: Some(v.id),
                    }
                })
                .collect();
            if items.is_empty() {
                items.push(crate::menu::MenuItem::Separator {
                    label: Some("No windows".to_string()),
                });
            }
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
        self.mark_all_outputs_dirty();
    }

    pub fn execute_action(&mut self, action: &Action, target_view: Option<u64>) {
        self.mark_desktop_dirty();
        let vid = target_view.or(self.active_view_id);
        // ResizeTo then MoveToCenter share one hold. Any other action means the
        // user placed the window themselves, so a late client commit must not yank it.
        if !matches!(
            action,
            Action::ResizeTo { .. }
                | Action::MoveToCenter { .. }
                | Action::ForEach { .. }
                | Action::If { .. }
        ) {
            if let Some(id) = vid {
                self.drop_center_hold(id);
            }
        }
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
                    self.request_close(id, false);
                }
            }
            Action::Kill => {
                if let Some(id) = vid {
                    self.request_close(id, true);
                }
            }
            Action::Focus => {
                if let Some(id) = vid {
                    if let Some(idx) = self.view_index_by_id(id) {
                        if !self.views[idx].is_on_workspace(self.workspaces.current) {
                            let target_ws = self.views[idx].workspace;
                            self.workspaces.switch_to(
                                target_ws,
                                self.rc.workspace_popup_time_ms,
                                &self.theme,
                                &self.font,
                                self.rc.font_osd.size + 2.0,
                            );
                        }
                    }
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
                        self.views[idx].mark_ssd_dirty();
                        if self.active_view_id == Some(id) {
                            let next = self
                                .views
                                .iter()
                                .rev()
                                .find(|v| {
                                    v.id != id && v.is_visible_on_workspace(self.workspaces.current)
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
                    let edge = if let Some((hit_vid, SsdPart::Border(e))) =
                        self.view_under(self.cursor_pos)
                    {
                        if hit_vid == id && e != ResizeEdge::None {
                            e
                        } else if let Some(v) = self.views.iter().find(|v| v.id == id) {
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
                        }
                    } else if let Some(v) = self.views.iter().find(|v| v.id == id) {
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
                        self.views[idx].constrained_outer = None;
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
                        self.views[idx].constrained_outer = None;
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
                    let base = self.view_index_by_id(id).map(|idx| {
                        let view = &self.views[idx];
                        let current = view.client_geometry().size;
                        let floating =
                            view.maximized.is_any() || view.fullscreen || view.tiled.is_some();
                        view.natural_geometry
                            .filter(|_| floating)
                            .map(|nat| (nat.size.w, nat.size.h))
                            .unwrap_or((current.w, current.h))
                    });
                    if self.views.iter().any(|v| v.id == id && v.fullscreen) {
                        self.set_view_fullscreen(id, false);
                    }
                    if self
                        .views
                        .iter()
                        .any(|v| v.id == id && (v.maximized.is_any() || v.tiled.is_some()))
                    {
                        self.set_view_maximized(id, false, false);
                    }
                    if let Some((base_w, base_h)) = base {
                        if let Some(idx) = self.view_index_by_id(id) {
                            let nw = width.unwrap_or(base_w).max(100);
                            let nh = height.unwrap_or(base_h).max(60);
                            let size = Size::from((nw, nh));
                            self.views[idx].constrained_outer = None;
                            self.views[idx]
                                .send_configure(Some(id) == self.active_view_id, Some(size));
                            self.views[idx].natural_geometry =
                                Some(Rectangle::new(self.views[idx].location, size));
                            self.views[idx].mark_ssd_dirty();
                            self.mark_desktop_dirty();
                        }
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
                        self.views[idx].constrained_outer = None;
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
                            self.views[idx].maximized = MaximizeState::default();
                            self.views[idx].tiled = None;
                            let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
                            let outer = region_outer_geometry(&reg, usable);
                            let client = outer_to_client_rect(outer, metrics);
                            self.views[idx].constrained_outer = Some(outer);
                            self.views[idx].location = client.loc;
                            self.views[idx]
                                .send_configure(Some(id) == self.active_view_id, Some(client.size));
                            self.views[idx].mark_ssd_dirty();
                            self.mark_desktop_dirty();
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
                            .find(|v| v.is_visible_on_workspace(target))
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
                self.prune_dead_views();
                self.dismiss_switcher(true);
                let ws = self.workspaces.current;
                let visible_ids: Vec<u64> = self
                    .views
                    .iter()
                    .filter(|v| v.is_visible_on_workspace(ws))
                    .map(|v| v.id)
                    .collect();
                if !visible_ids.is_empty() {
                    let prev_active = self.active_view_id.filter(|id| visible_ids.contains(id));
                    for v in &mut self.views {
                        if visible_ids.contains(&v.id) {
                            v.minimized = true;
                            v.mark_ssd_dirty();
                        }
                    }
                    self.workspaces.record_show_desktop(ws, visible_ids, prev_active);
                    self.focus_view(None);
                } else {
                    let (saved_ids, saved_active) = self.workspaces.take_show_desktop(ws);
                    let mut restored = 0usize;
                    for v in &mut self.views {
                        if v.is_on_workspace(ws) && saved_ids.contains(&v.id) {
                            v.minimized = false;
                            v.mark_ssd_dirty();
                            restored += 1;
                        }
                    }
                    if restored == 0 {
                        for v in &mut self.views {
                            if v.is_on_workspace(ws) && v.minimized {
                                v.minimized = false;
                                v.mark_ssd_dirty();
                            }
                        }
                    }
                    let target = saved_active
                        .filter(|&id| {
                            self.views.iter().any(|v| v.id == id && v.is_visible_on_workspace(ws))
                        })
                        .or_else(|| {
                            self.views
                                .iter()
                                .rev()
                                .find(|v| v.is_visible_on_workspace(ws))
                                .map(|v| v.id)
                        });
                    self.focus_view(target);
                }
            }
            Action::NextWindow | Action::PreviousWindow => {
                let forward = matches!(action, Action::NextWindow);
                let font_sz = self.rc.switcher_osd_font_px();
                if self.cycle.is_some() {
                    let theme = self.theme.clone();
                    let font = self.font.clone();
                    if let Some(ref mut c) = self.cycle {
                        c.step(forward, &theme, &font, font_sz);
                    }
                } else {
                    let (entries, active_index) = self.switcher_entries_for_current_workspace();
                    let opener = self.switcher_opener_mods();
                    let restore = self.switcher_restore_snapshot();
                    let pzdc = self.pzdc_guard_active();
                    let style = if pzdc {
                        crate::config::rcxml::WindowSwitcherOsdStyle::Classic
                    } else {
                        self.rc.switcher_osd_style
                    };
                    let preview = !pzdc && self.rc.switcher_preview;
                    let unshade = self.rc.switcher_unshade;
                    self.cycle = CycleState::start_with_active(
                        entries,
                        forward,
                        active_index,
                        style,
                        preview,
                        unshade,
                        restore,
                        &self.theme,
                        &self.font,
                        font_sz,
                    );
                    if let Some(ref mut c) = self.cycle {
                        c.held_mods = opener;
                    }
                }
                self.sync_switcher_visuals();
            }
            Action::NextWindowImmediate | Action::PreviousWindowImmediate => {
                let (entries, active_index) = self.switcher_entries_for_current_workspace();
                if !entries.is_empty() {
                    let forward = matches!(action, Action::NextWindowImmediate);
                    let len = entries.len();
                    let target_idx = if len == 1 {
                        0
                    } else if let Some(current) = active_index.filter(|i| *i < len) {
                        if forward {
                            (current + 1) % len
                        } else {
                            (current + len - 1) % len
                        }
                    } else if forward {
                        0
                    } else {
                        len - 1
                    };
                    let id = entries[target_idx].view_id;
                    if self.rc.switcher_unshade {
                        if let Some(view) = self.views.iter_mut().find(|v| v.id == id) {
                            if view.shaded {
                                view.shaded = false;
                                view.mark_ssd_dirty();
                            }
                        }
                    }
                    self.activate_view(id);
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
                            self.views[idx].constrained_outer = None;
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
                        let min_x = usable.loc.x.saturating_add(metrics.border_width);
                        let max_x = usable
                            .loc
                            .x
                            .saturating_add(usable.size.w)
                            .saturating_sub(client.size.w)
                            .saturating_sub(metrics.border_width)
                            .max(min_x);
                        let min_y = usable
                            .loc
                            .y
                            .saturating_add(metrics.border_width)
                            .saturating_add(metrics.titlebar_height);
                        let max_y = usable
                            .loc
                            .y
                            .saturating_add(usable.size.h)
                            .saturating_sub(client.size.h)
                            .saturating_sub(metrics.border_width)
                            .max(min_y);
                        client.loc.x = client.loc.x.clamp(min_x, max_x);
                        client.loc.y = client.loc.y.clamp(min_y, max_y);
                        self.views[idx].constrained_outer = None;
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
                        self.views[idx].constrained_outer = None;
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
                        self.views[idx].constrained_outer = None;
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
                        self.views[idx].constrained_outer = None;
                        let sz = self.views[idx].client_geometry().size;
                        self.views[idx].location = Point::from((
                            self.cursor_pos.x.round() as i32 - sz.w / 2,
                            self.cursor_pos.y.round() as i32 - sz.h / 2,
                        ));
                    }
                }
            }
            Action::MoveToCenter {
                outputs,
            } => {
                if let Some(id) = vid {
                    let spec = parse_move_to_center_outputs(outputs);
                    self.move_view_to_center(id, &spec);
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
                query_identifier,
                query_title,
                query_shaded,
                query_maximized,
                then_actions,
                else_actions,
            } => {
                let matched = self.if_query_matches(
                    vid,
                    query_identifier,
                    query_title,
                    query_shaded,
                    query_maximized,
                );
                let actions = if matched {
                    then_actions
                } else {
                    else_actions
                };
                for a in actions {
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

    /// Drop maximize, snap, and fullscreen so the saved floating size can be centered.
    fn restore_floating_geometry(&mut self, id: u64) {
        if self.views.iter().any(|v| v.id == id && v.fullscreen) {
            self.set_view_fullscreen(id, false);
        }
        let Some(idx) = self.view_index_by_id(id) else {
            return;
        };
        if !self.views[idx].maximized.is_any() && self.views[idx].tiled.is_none() {
            return;
        }
        self.views[idx].maximized = MaximizeState::default();
        self.views[idx].tiled = None;
        self.views[idx].constrained_outer = None;
        if let Some(nat) = self.views[idx].natural_geometry.take() {
            self.views[idx].location = nat.loc;
            let active = Some(id) == self.active_view_id;
            self.views[idx].send_configure(active, Some(nat.size));
        }
        self.views[idx].mark_ssd_dirty();
    }

    fn resolve_center_output(&self, id: u64, spec: &MoveToCenterOutputs) -> Option<usize> {
        if let Some(name) = &spec.output_name {
            if let Some(i) =
                self.outputs.iter().position(|o| o.enabled && o.name.eq_ignore_ascii_case(name))
            {
                return Some(i);
            }
        }
        if spec.cursor_output {
            if let Some(i) = self.output_index_at_point(self.cursor_pos) {
                return Some(i);
            }
        }
        if spec.focus_output {
            if let Some(i) = self.active_output_index() {
                return Some(i);
            }
        }
        if let Some(v) = self.views.iter().find(|v| v.id == id) {
            let outer = v.outer_geometry(&self.theme, &self.rc);
            let center = Point::<f64, Logical>::from((
                outer.loc.x as f64 + outer.size.w as f64 * 0.5,
                outer.loc.y as f64 + outer.size.h as f64 * 0.5,
            ));
            if let Some(i) = self.output_index_at_point(center) {
                return Some(i);
            }
        }
        self.output_index_at_point(self.cursor_pos).or_else(|| self.primary_output_index())
    }

    fn center_client_size(&self, id: u64) -> Option<Size<i32, Logical>> {
        let idx = self.view_index_by_id(id)?;
        let view = &self.views[idx];
        // The configure is still in flight. Centering the old buffer leaves the
        // top-left in place, and the smaller committed window sits up and to the left.
        if let Some((w, h)) = view.toplevel.pending_unapplied_size() {
            return Some(Size::from((w, h)));
        }
        Some(view.client_geometry().size)
    }

    fn place_view_at_center(
        &mut self,
        id: u64,
        spec: &MoveToCenterOutputs,
        client_size: Size<i32, Logical>,
    ) {
        let Some(oi) = self.resolve_center_output(id, spec) else {
            return;
        };
        let usable = self.outputs[oi].usable_area;
        let Some(idx) = self.view_index_by_id(id) else {
            return;
        };
        let metrics = self.views[idx].ssd_metrics(&self.theme, &self.rc);
        let outer_w = client_size.w + metrics.border_width * 2;
        let outer_h = client_size.h + metrics.border_width * 2 + metrics.titlebar_height;
        let outer_x = usable.loc.x + (usable.size.w - outer_w) / 2;
        let outer_y = usable.loc.y + (usable.size.h - outer_h) / 2;
        self.views[idx].constrained_outer = None;
        self.views[idx].location = Point::from((
            outer_x + metrics.border_width,
            outer_y + metrics.border_width + metrics.titlebar_height,
        ));
        self.views[idx].mark_ssd_dirty();
        if spec.warp_cursor {
            self.clamp_cursor(Point::from((
                outer_x as f64 + outer_w as f64 * 0.5,
                outer_y as f64 + outer_h as f64 * 0.5,
            )));
        }
        if spec.focus_window {
            self.focus_view(Some(id));
        }
    }

    fn drop_center_hold(&mut self, id: u64) {
        self.center_holds.retain(|hold| hold.view_id != id);
    }

    fn arm_center_hold(&mut self, id: u64, spec: &MoveToCenterOutputs, seen: (i32, i32)) {
        if let Some(hold) = self.center_holds.iter_mut().find(|hold| hold.view_id == id) {
            hold.spec = spec.clone();
            hold.seen = seen;
            hold.until = Instant::now() + CENTER_HOLD;
            return;
        }
        self.center_holds.push(CenterHold {
            view_id: id,
            spec: spec.clone(),
            seen,
            until: Instant::now() + CENTER_HOLD,
        });
    }

    /// The client committed a window size. If `MoveToCenter` just ran on a size
    /// the client has not drawn yet, place the window again at the size it drew.
    pub fn note_view_size_changed(&mut self, id: u64) {
        let Some(hold_idx) = self.center_holds.iter().position(|hold| hold.view_id == id) else {
            return;
        };
        if Instant::now() >= self.center_holds[hold_idx].until {
            self.center_holds.remove(hold_idx);
            return;
        }
        let Some(idx) = self.view_index_by_id(id) else {
            self.center_holds.remove(hold_idx);
            return;
        };
        let committed = self.views[idx].client_geometry().size;
        let now = (committed.w, committed.h);
        if self.center_holds[hold_idx].seen == now {
            return;
        }
        self.views[idx].toplevel.mark_pending_size_applied();
        let spec = self.center_holds[hold_idx].spec.clone();
        self.place_view_at_center(id, &spec, committed);
        if let Some(hold) = self.center_holds.iter_mut().find(|hold| hold.view_id == id) {
            hold.seen = now;
        }
    }

    fn move_view_to_center(&mut self, id: u64, spec: &MoveToCenterOutputs) {
        self.restore_floating_geometry(id);
        let Some(size) = self.center_client_size(id) else {
            return;
        };
        let seen = self.view_index_by_id(id).map(|idx| {
            let current = self.views[idx].client_geometry().size;
            (current.w, current.h)
        });
        self.place_view_at_center(id, spec, size);
        if let Some(seen) = seen {
            self.arm_center_hold(id, spec, seen);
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

    fn if_query_matches(
        &self,
        vid: Option<u64>,
        identifier: &Option<String>,
        title: &Option<String>,
        shaded: &Option<bool>,
        maximized: &Option<bool>,
    ) -> bool {
        if identifier.is_none() && title.is_none() && shaded.is_none() && maximized.is_none() {
            return true;
        }
        let Some(id) = vid else {
            return false;
        };
        let Some(view) = self.views.iter().find(|v| v.id == id) else {
            return false;
        };
        if let Some(pat) = identifier {
            if !crate::config::window_rules::glob_match(pat, &view.app_id()) {
                return false;
            }
        }
        if let Some(pat) = title {
            if !crate::config::window_rules::glob_match(pat, &view.title()) {
                return false;
            }
        }
        if let Some(want) = shaded {
            if view.shaded != *want {
                return false;
            }
        }
        if let Some(want) = maximized {
            let is_max = view.maximized.is_any() || view.fullscreen;
            if is_max != *want {
                return false;
            }
        }
        true
    }

    pub fn tick_timers(&mut self) -> bool {
        crate::protocols::feedback::idle_tick(self);
        if self.reconfigure_notify_at.is_some_and(|at| Instant::now() >= at) {
            self.reconfigure_notify_at = None;
            crate::config::session::notify_session("Reconfigured");
        }
        let mut redraw = self.workspaces.clear_expired_osd();
        let now = Instant::now();
        redraw |= self.tick_pzdc_guard(now);
        redraw |= self.prune_dead_views();
        if !self.pzdc_guard_active() {
            redraw |= self.tick_burn_animations(now);
        }
        let dock_dirty_outputs = self.dockapps.tick(Instant::now(), &self.theme);
        let had_dock_redraw = !dock_dirty_outputs.is_empty();
        let mut any_layer_pruned = false;
        for out in &mut self.outputs {
            if out.layer_map.prune_dead() {
                any_layer_pruned = true;
                out.layer_map.arrange(out.logical_geometry().size);
            }
        }
        if any_layer_pruned {
            self.sync_keyboard_focus();
            self.refresh_outputs_and_notify();
            redraw = true;
        }
        if self.rc.hide_cursor
            && !self.cursor_hidden
            && self.cursor_last_activity.elapsed()
                >= Duration::from_millis(self.rc.hide_cursor_delay_ms)
        {
            self.cursor_hidden = true;
            redraw = true;
        }
        if redraw {
            self.mark_all_outputs_dirty();
        } else {
            for output_index in dock_dirty_outputs {
                self.mark_output_dirty(output_index);
            }
        }
        redraw || had_dock_redraw
    }

    pub fn find_output_by_wl(
        &self,
        wl_output: &wayland_server::protocol::wl_output::WlOutput,
    ) -> Option<&OutputHandle> {
        let name = OutputHandle::from_resource(wl_output)?.name();
        self.outputs.iter().find(|o| o.name == name).map(|o| &o.output)
    }

    pub fn add_layer_surface(
        &mut self,
        surface: LayerSurfaceHandle,
        wl_output: Option<wayland_server::protocol::wl_output::WlOutput>,
    ) {
        let target_idx = wl_output
            .as_ref()
            .and_then(OutputHandle::from_resource)
            .and_then(|oh| {
                let name = oh.name();
                self.outputs.iter().position(|o| o.name == name)
            })
            .or_else(|| self.primary_output_index());
        let Some(idx) = target_idx else {
            return;
        };
        let sz = self.outputs[idx].logical_geometry().size;
        self.outputs[idx].layer_map.map_layer(surface);
        self.outputs[idx].layer_map.arrange(sz);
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
            capslock: self.seat.keyboard.caps_lock(),
            numlock: self.seat.keyboard.num_lock(),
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
        self.seat.keyboard.set_layout(idx, next_serial());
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

fn collect_burn_surface_parts(
    surface: &WlSurface,
    origin: Point<i32, Logical>,
    clip: Option<Rectangle<i32, Logical>>,
    out: &mut Vec<BurnSurfacePart>,
    depth: u8,
) {
    if depth >= 32 {
        return;
    }
    let Some(sd) = SurfaceData::of(surface) else {
        return;
    };
    let (size, part_opt, below, above) = {
        let st = sd.inner.lock().unwrap();
        let sz = st.logical_size();
        let part_opt = if sz.w > 0 && sz.h > 0 {
            let rect = Rectangle::new(origin, sz);
            let visible = clip.is_none_or(|c| rect.intersection(c).is_some());
            if visible {
                let uv = crate::render::gles::surface_sample_uvs(
                    st.viewport_src,
                    st.buffer_px,
                    st.buffer_scale,
                    st.buffer_transform,
                );
                let mut single_pixel = None;
                let mut shm_fallback = None;
                if let Some(ref buf) = st.buffer {
                    use crate::wayland::shm::{BufferData, with_shm_buffer_contents};
                    use wayland_server::protocol::wl_shm::Format as ShmFormat;
                    match buf.data::<BufferData>() {
                        Some(BufferData::SinglePixel {
                            r,
                            g,
                            b,
                            a,
                        }) => {
                            let inv = 1.0 / (u32::MAX as f32);
                            let af = *a as f32 * inv * st.alpha.clamp(0.0, 1.0);
                            single_pixel = Some(crate::types::Color32F::new(
                                *r as f32 * inv * af,
                                *g as f32 * inv * af,
                                *b as f32 * inv * af,
                                af,
                            ));
                        }
                        Some(BufferData::Shm(_)) => {
                            shm_fallback = with_shm_buffer_contents(buf, |bytes, spec| {
                                let fourcc = match spec.format {
                                    ShmFormat::Argb8888 => crate::types::Fourcc::ARGB8888,
                                    ShmFormat::Xrgb8888 => crate::types::Fourcc::XRGB8888,
                                    ShmFormat::Abgr8888 => crate::types::Fourcc::ABGR8888,
                                    ShmFormat::Xbgr8888 => crate::types::Fourcc::XBGR8888,
                                    _ => crate::types::Fourcc::ARGB8888,
                                };
                                let w = spec.width.max(1);
                                let h = spec.height.max(1);
                                let row_bytes = w as usize * 4;
                                let stride = spec.stride.max(0) as usize;
                                let packed = if stride == row_bytes
                                    && bytes.len() >= row_bytes * h as usize
                                {
                                    bytes[..row_bytes * h as usize].to_vec()
                                } else {
                                    let mut data = vec![0u8; row_bytes * h as usize];
                                    for y in 0..h as usize {
                                        let src_start = y * stride;
                                        let dst_start = y * row_bytes;
                                        let n =
                                            bytes.len().saturating_sub(src_start).min(row_bytes);
                                        if n > 0 {
                                            data[dst_start..dst_start + n]
                                                .copy_from_slice(&bytes[src_start..src_start + n]);
                                        }
                                    }
                                    data
                                };
                                crate::types::PixelBuffer::from_slice(
                                    &packed,
                                    fourcc,
                                    (w, h),
                                    st.buffer_scale.max(1),
                                    crate::types::Transform::Normal,
                                )
                            });
                        }
                        _ => {}
                    }
                }
                Some(BurnSurfacePart {
                    surface_id: surface.id(),
                    commit_serial: st.commit_serial,
                    pos: origin,
                    size: sz,
                    uv,
                    alpha: st.alpha,
                    clip,
                    single_pixel,
                    shm_fallback,
                })
            } else {
                None
            }
        } else {
            None
        };

        if st.subsurfaces.is_empty() {
            (sz, part_opt, Vec::new(), Vec::new())
        } else {
            let below_count = st.subsurfaces_below_count.min(st.subsurfaces.len());
            let mut below = Vec::with_capacity(below_count);
            let mut above = Vec::with_capacity(st.subsurfaces.len() - below_count);
            for (idx, s) in st.subsurfaces.iter().enumerate() {
                let Some(csd) = SurfaceData::of(s) else {
                    continue;
                };
                let pos = csd.inner.lock().unwrap().subsurface_pos;
                if idx < below_count {
                    below.push((s.clone(), pos));
                } else {
                    above.push((s.clone(), pos));
                }
            }
            (sz, part_opt, below, above)
        }
    };
    let _ = size;
    for (sub, offset) in below {
        collect_burn_surface_parts(
            &sub,
            Point::new(origin.x + offset.x, origin.y + offset.y),
            clip,
            out,
            depth + 1,
        );
    }
    if let Some(part) = part_opt {
        out.push(part);
    }
    for (sub, offset) in above {
        collect_burn_surface_parts(
            &sub,
            Point::new(origin.x + offset.x, origin.y + offset.y),
            clip,
            out,
            depth + 1,
        );
    }
}

fn view_is_fullscreen_on_output(
    view: &View,
    current_ws: usize,
    out_geo: Rectangle<i32, Logical>,
    theme: &Theme,
    rc: &RcXml,
) -> bool {
    if !view.fullscreen || view.shaded || !view.is_visible_on_workspace(current_ws) {
        return false;
    }
    let rect = view.constrained_outer.unwrap_or_else(|| view.outer_geometry(theme, rc));
    rect.size.w > 0 && rect.size.h > 0 && rect.intersection(out_geo).is_some()
}
