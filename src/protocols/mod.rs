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
//! Wayland protocol delegate implementations for `GefachState`.

pub mod screencopy;

use smithay::backend::renderer::utils::on_commit_buffer_handler;
use smithay::desktop::{layer_map_for_output, Window};
use smithay::input::pointer::CursorImageStatus;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as XdgDecoMode;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::protocol::{
    wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface,
};
use smithay::reexports::wayland_server::Client;
use smithay::utils::{Logical, Point, Serial};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    add_pre_commit_hook, with_states, CompositorClientState, CompositorHandler, CompositorState,
};
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::foreign_toplevel_list::{ForeignToplevelListHandler, ForeignToplevelListState};
use smithay::wayland::fractional_scale::{
    with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState,
};
use smithay::wayland::output::OutputHandler;
use smithay::wayland::pointer_constraints::{PointerConstraintsHandler, PointerConstraintsState};
use smithay::wayland::tablet_manager::TabletSeatHandler;
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::ext_data_control::{
    DataControlHandler as ExtDataControlHandler, DataControlState as ExtDataControlState,
};
use smithay::wayland::selection::primary_selection::{
    PrimarySelectionHandler, PrimarySelectionState,
};
use smithay::wayland::selection::wlr_data_control::{
    DataControlHandler as WlrDataControlHandler, DataControlState as WlrDataControlState,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::session_lock::{
    LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
};
use smithay::wayland::shell::kde::decoration::{KdeDecorationHandler, KdeDecorationState};
use smithay::wayland::shell::wlr_layer::{
    Layer, LayerSurface, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState,
};
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::single_pixel_buffer::SinglePixelBufferState;
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};
use smithay::{
    delegate_compositor, delegate_cursor_shape, delegate_data_control, delegate_data_device,
    delegate_dmabuf, delegate_ext_data_control, delegate_foreign_toplevel_list,
    delegate_fractional_scale, delegate_kde_decoration, delegate_layer_shell, delegate_output,
    delegate_pointer_constraints, delegate_primary_selection, delegate_relative_pointer,
    delegate_seat, delegate_session_lock, delegate_shm, delegate_single_pixel_buffer,
    delegate_viewporter, delegate_xdg_activation, delegate_xdg_decoration, delegate_xdg_shell,
};
use wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::{
    Mode as KdeMode, OrgKdeKwinServerDecoration,
};
use wayland_server::WEnum;

use crate::state::{GefachClientState, GefachState};

impl CompositorHandler for GefachState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<GefachClientState>().expect("client data").compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);

        // Update fractional scale if bound
        let mut scale = 1.0f64;
        if let Some(oi) = self.primary_output_index() {
            scale = self.outputs[oi].scale;
        }
        with_states(surface, |states| {
            with_fractional_scale(states, |fs| {
                fs.set_preferred_scale(scale);
            });
        });

        // Update popup manager
        self.popups.commit(surface);

        // Update view placement & SSD cache on commit
        if let Some(idx) = self.view_index_by_surface(surface) {
            let vid = self.views[idx].id;
            self.views[idx].window.on_commit();
            self.place_view_if_needed(vid);
            self.views[idx].mark_ssd_dirty();
            return;
        }

        // Update layer-shell layout on commit
        let mut matched_layer: Option<smithay::desktop::LayerSurface> = None;
        for out in &self.outputs {
            let mut map = layer_map_for_output(&out.output);
            if let Some(ls) =
                map.layer_for_surface(surface, smithay::desktop::WindowSurfaceType::ALL).cloned()
            {
                map.arrange();
                matched_layer = Some(ls);
                break;
            }
        }
        if let Some(ls) = matched_layer {
            let initial_configure_sent = with_states(surface, |states| {
                states
                    .data_map
                    .get::<LayerSurfaceData>()
                    .map(|d| d.lock().unwrap().initial_configure_sent)
            })
            .unwrap_or(false);
            if !initial_configure_sent {
                ls.layer_surface().send_configure();
            }
            self.refresh_outputs_and_notify();
        }
    }
}

impl BufferHandler for GefachState {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for GefachState {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl DmabufHandler for GefachState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        self.dmabuf_state.as_mut().expect("dmabuf_state accessed when not initialized")
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        _dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: ImportNotifier,
    ) {
        let _ = notifier.successful::<Self>();
    }
}

impl OutputHandler for GefachState {}

impl SeatHandler for GefachState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, _seat: &Seat<Self>, _focused: Option<&Self::KeyboardFocus>) {}

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        match image {
            CursorImageStatus::Named(icon) => self.cursor_icon = icon,
            CursorImageStatus::Hidden => {}
            CursorImageStatus::Surface(_) => {}
        }
    }
}

impl SelectionHandler for GefachState {
    type SelectionUserData = ();
}

impl DataDeviceHandler for GefachState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for GefachState {}
impl ServerDndGrabHandler for GefachState {}

impl PrimarySelectionHandler for GefachState {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl WlrDataControlHandler for GefachState {
    fn data_control_state(&self) -> &WlrDataControlState {
        &self.wlr_data_control_state
    }
}

impl ExtDataControlHandler for GefachState {
    fn data_control_state(&self) -> &ExtDataControlState {
        &self.ext_data_control_state
    }
}

impl XdgShellHandler for GefachState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let ssd_enabled = self.rc.server_side_deco;
        surface.with_pending_state(|state| {
            state.decoration_mode = Some(if ssd_enabled {
                XdgDecoMode::ServerSide
            } else {
                XdgDecoMode::ClientSide
            });
        });
        surface.send_configure();
        let window = Window::new_wayland_window(surface);
        self.register_new_view(window, ssd_enabled);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl = surface.wl_surface();
        if let Some(idx) = self.view_index_by_surface(wl) {
            let id = self.views[idx].id;
            self.views.remove(idx);
            if self.active_view_id == Some(id) {
                let ws = self.workspaces.current;
                let next = self
                    .views
                    .iter()
                    .rev()
                    .find(|v| v.is_visible_on_workspace(ws, false))
                    .map(|v| v.id);
                self.active_view_id = None;
                self.focus_view(next);
            }
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        let _ = self.popups.track_popup(surface.clone().into());
        let _ = surface.send_configure();
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: WlSeat, _serial: Serial) {}

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, _serial: Serial) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.start_move(id);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        _serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.start_resize(id, Self::resize_edge_from_xdg(edges));
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.set_view_maximized(id, true, true);
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.set_view_maximized(id, false, false);
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.set_view_fullscreen(id, true);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.set_view_fullscreen(id, false);
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.execute_action(&crate::actions::Action::Iconify, Some(id));
        }
    }

    fn show_window_menu(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        _serial: Serial,
        _location: Point<i32, Logical>,
    ) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            let id = self.views[idx].id;
            self.open_menu_by_id("client-menu", true, Some(id));
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.view_index_by_surface(surface.wl_surface()) {
            self.views[idx].mark_ssd_dirty();
        }
    }
}

impl XdgDecorationHandler for GefachState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        let mode = if self.rc.server_side_deco {
            XdgDecoMode::ServerSide
        } else {
            XdgDecoMode::ClientSide
        };
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(mode);
        });
        toplevel.send_configure();
        if let Some(idx) = self.view_index_by_surface(toplevel.wl_surface()) {
            self.views[idx].ssd_enabled = self.rc.server_side_deco;
            self.views[idx].mark_ssd_dirty();
        }
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: XdgDecoMode) {
        let use_ssd = match mode {
            XdgDecoMode::ClientSide => false,
            _ => self.rc.server_side_deco,
        };
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(if use_ssd {
                XdgDecoMode::ServerSide
            } else {
                XdgDecoMode::ClientSide
            });
        });
        toplevel.send_configure();
        if let Some(idx) = self.view_index_by_surface(toplevel.wl_surface()) {
            self.views[idx].ssd_enabled = use_ssd;
            self.views[idx].mark_ssd_dirty();
        }
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        let use_ssd = self.rc.server_side_deco;
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(if use_ssd {
                XdgDecoMode::ServerSide
            } else {
                XdgDecoMode::ClientSide
            });
        });
        toplevel.send_configure();
        if let Some(idx) = self.view_index_by_surface(toplevel.wl_surface()) {
            self.views[idx].ssd_enabled = use_ssd;
            self.views[idx].mark_ssd_dirty();
        }
    }
}

impl KdeDecorationHandler for GefachState {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.kde_decoration_state
    }

    fn new_decoration(&mut self, surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration) {
        let mode = if self.rc.server_side_deco {
            KdeMode::Server
        } else {
            KdeMode::Client
        };
        decoration.mode(mode);
        if let Some(idx) = self.view_index_by_surface(surface) {
            self.views[idx].ssd_enabled = self.rc.server_side_deco;
            self.views[idx].mark_ssd_dirty();
        }
    }

    fn request_mode(
        &mut self,
        surface: &WlSurface,
        decoration: &OrgKdeKwinServerDecoration,
        mode: WEnum<KdeMode>,
    ) {
        if let WEnum::Value(m) = mode {
            let use_ssd = matches!(m, KdeMode::Server);
            decoration.mode(if use_ssd {
                KdeMode::Server
            } else {
                KdeMode::Client
            });
            if let Some(idx) = self.view_index_by_surface(surface) {
                self.views[idx].ssd_enabled = use_ssd;
                self.views[idx].mark_ssd_dirty();
            }
        }
    }
}

impl WlrLayerShellHandler for GefachState {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        wl_output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let desktop_layer = smithay::desktop::LayerSurface::new(surface, namespace);
        self.add_layer_surface(desktop_layer, wl_output);
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        let wl = surface.wl_surface().clone();
        for out in &self.outputs {
            let mut map = layer_map_for_output(&out.output);
            let found = map.layers().find(|l| l.wl_surface() == &wl).cloned();
            if let Some(ls) = found {
                map.unmap_layer(&ls);
                map.arrange();
            }
        }
        self.refresh_outputs_and_notify();
    }
}

impl FractionalScaleHandler for GefachState {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.primary_output_index().map(|i| self.outputs[i].scale).unwrap_or(1.0);
        with_states(&surface, |states| {
            with_fractional_scale(states, |fs| {
                fs.set_preferred_scale(scale);
            });
        });
        let _ = add_pre_commit_hook::<Self, _>(&surface, |_state, _dh, _surface| {});
    }
}

impl XdgActivationHandler for GefachState {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn request_activation(
        &mut self,
        _token: XdgActivationToken,
        _token_data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        if let Some(idx) = self.view_index_by_surface(&surface) {
            let id = self.views[idx].id;
            self.raise_view(id);
            self.focus_view(Some(id));
        }
    }
}

impl ForeignToplevelListHandler for GefachState {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.foreign_toplevel_list_state
    }
}

impl SessionLockHandler for GefachState {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        self.session_locked = true;
        confirmation.lock();
    }

    fn unlock(&mut self) {
        self.session_locked = false;
        self.lock_surfaces.clear();
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        if let Some(output) = Output::from_resource(&wl_output) {
            let name = output.name();
            if let Some(out_state) = self.outputs.iter().find(|o| o.name == name) {
                let sz = out_state.logical_geometry().size;
                surface.with_pending_state(|state| {
                    state.size = Some((sz.w.max(1) as u32, sz.h.max(1) as u32).into());
                });
                surface.send_configure();
            }
            self.lock_surfaces.insert(name, surface);
        }
    }
}

impl PointerConstraintsHandler for GefachState {
    fn new_constraint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &smithay::input::pointer::PointerHandle<Self>,
    ) {
    }
    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &smithay::input::pointer::PointerHandle<Self>,
        _location: Point<f64, Logical>,
    ) {
    }
}

impl TabletSeatHandler for GefachState {}

// Keep unused imports referenced cleanly
#[allow(dead_code)]
fn _keep_types(
    _: (
        &ViewporterState,
        &SinglePixelBufferState,
        &FractionalScaleManagerState,
        &PointerConstraintsState,
    ),
) {
}

delegate_compositor!(GefachState);
delegate_shm!(GefachState);
delegate_dmabuf!(GefachState);
delegate_output!(GefachState);
delegate_seat!(GefachState);
delegate_data_device!(GefachState);
delegate_primary_selection!(GefachState);
delegate_data_control!(GefachState);
delegate_ext_data_control!(GefachState);
delegate_xdg_shell!(GefachState);
delegate_xdg_decoration!(GefachState);
delegate_kde_decoration!(GefachState);
delegate_layer_shell!(GefachState);
delegate_viewporter!(GefachState);
delegate_fractional_scale!(GefachState);
delegate_single_pixel_buffer!(GefachState);
delegate_xdg_activation!(GefachState);
delegate_foreign_toplevel_list!(GefachState);
delegate_session_lock!(GefachState);
delegate_relative_pointer!(GefachState);
delegate_pointer_constraints!(GefachState);
delegate_cursor_shape!(GefachState);
