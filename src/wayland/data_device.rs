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
//! Direct `wl_data_device_manager`, `zwp_primary_selection_device_manager_v1`,
//! `zwlr_data_control_manager_v1`, and `ext_data_control_manager_v1` implementation.
//!
//! Clipboard selection and pointer drag-and-drop share `wl_data_device`. A drag keeps
//! the implicit button grab on the origin surface and delivers `enter`/`motion`/`drop`
//! to the client under the pointer. `xdg_toplevel_drag_v1` can move a window with that
//! same grab.

use std::os::unix::io::AsFd;
use std::sync::{Arc, Mutex};

use crate::xwayland::X11Bridge;

use wayland_server::WEnum;

use wayland_protocols::ext::data_control::v1::server::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::{self, ExtDataControlManagerV1},
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};
use wayland_protocols::wp::primary_selection::zv1::server::{
    zwp_primary_selection_device_manager_v1::{self, ZwpPrimarySelectionDeviceManagerV1},
    zwp_primary_selection_device_v1::{self, ZwpPrimarySelectionDeviceV1},
    zwp_primary_selection_offer_v1::{self, ZwpPrimarySelectionOfferV1},
    zwp_primary_selection_source_v1::{self, ZwpPrimarySelectionSourceV1},
};
use wayland_protocols_wlr::data_control::v1::server::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::{self, ZwlrDataControlManagerV1},
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_data_device::{self, WlDataDevice};
use wayland_server::protocol::wl_data_device_manager::{self, DndAction, WlDataDeviceManager};
use wayland_server::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_server::protocol::wl_data_source::{self, WlDataSource};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::types::{Logical, Point, next_serial};
use crate::wayland::compositor::{SurfaceData, SurfaceRole};
use crate::wayland::toplevel_drag::ToplevelDragSession;

use crate::state::GefachState;

#[derive(Debug, Clone, Default)]
pub struct SourceMimes {
    pub mimes: Arc<Mutex<Vec<String>>>,
    /// `wl_data_source.set_actions` bitfield (`DndAction`).
    pub actions: Arc<Mutex<u32>>,
    /// Set once the source is used for a selection or a drag.
    pub used: Arc<Mutex<bool>>,
}

pub const DND_NONE: u32 = 0;
pub const DND_COPY: u32 = 1;
pub const DND_MOVE: u32 = 2;
pub const DND_ASK: u32 = 4;
// Sum, not `|`: the bits are disjoint, so `|` and `^` build the same mask.
const DND_MASK: u32 = DND_COPY + DND_MOVE + DND_ASK;

/// Pick the single action both sides accept. Ctrl forces copy, Shift forces move,
/// Ctrl+Shift forces ask, when that action is in the intersection. Otherwise the
/// destination's preferred action wins, then copy, move, ask.
pub fn choose_dnd_action(source: u32, dest: u32, preferred: u32, ctrl: bool, shift: bool) -> u32 {
    let mask = (source & dest) & DND_MASK;
    let forced = if ctrl && shift {
        DND_ASK
    } else if ctrl {
        DND_COPY
    } else if shift {
        DND_MOVE
    } else {
        DND_NONE
    };
    if forced != 0 && mask & forced != 0 {
        return forced;
    }
    let preferred = preferred & DND_MASK;
    if preferred != 0 && preferred.count_ones() == 1 && mask & preferred != 0 {
        return preferred;
    }
    if mask & DND_COPY != 0 {
        DND_COPY
    } else if mask & DND_MOVE != 0 {
        DND_MOVE
    } else if mask & DND_ASK != 0 {
        DND_ASK
    } else {
        DND_NONE
    }
}

fn dnd_bits(value: WEnum<DndAction>) -> u32 {
    let raw = match value {
        WEnum::Value(action) => action.bits(),
        WEnum::Unknown(bits) => bits,
    };
    raw & DND_MASK
}

fn dnd_action(bits: u32) -> DndAction {
    DndAction::from_bits_truncate(bits & DND_MASK)
}

#[derive(Debug, Clone)]
pub enum ActiveSelection {
    DataSource(WlDataSource, Arc<Mutex<Vec<String>>>),
    WlrSource(ZwlrDataControlSourceV1, Arc<Mutex<Vec<String>>>),
    ExtSource(ExtDataControlSourceV1, Arc<Mutex<Vec<String>>>),
    PrimarySource(ZwpPrimarySelectionSourceV1, Arc<Mutex<Vec<String>>>),
    /// Selection owned by an X11 client. `receive` asks the XWM to convert it.
    X11 {
        primary: bool,
        mimes: Arc<Mutex<Vec<String>>>,
        bridge: X11Bridge,
    },
}

impl ActiveSelection {
    fn mime_types(&self) -> Vec<String> {
        let m = match self {
            Self::DataSource(_, m)
            | Self::WlrSource(_, m)
            | Self::ExtSource(_, m)
            | Self::PrimarySource(_, m)
            | Self::X11 {
                mimes: m,
                ..
            } => m,
        };
        m.lock().unwrap().clone()
    }

    pub(crate) fn x11(primary: bool, mimes: Vec<String>, bridge: X11Bridge) -> Self {
        Self::X11 {
            primary,
            mimes: Arc::new(Mutex::new(mimes)),
            bridge,
        }
    }

    pub(crate) fn is_x11(&self) -> bool {
        matches!(self, Self::X11 { .. })
    }

    /// Mime list to advertise on X11. An X11 selection is not copied back to X11.
    pub(crate) fn export_mimes(&self) -> Option<Vec<String>> {
        match self {
            Self::X11 {
                ..
            } => None,
            other => Some(other.mime_types()),
        }
    }

    /// `true` when a live Wayland source or the X11 bridge accepted the transfer.
    /// A dead object accepts nothing: `send_event` drops `InvalidId`.
    pub(crate) fn send(&self, mime: String, fd: std::os::unix::io::OwnedFd) -> bool {
        match self {
            Self::DataSource(s, _) if s.is_alive() => {
                s.target(Some(mime.clone()));
                s.send(mime, fd.as_fd());
                true
            }
            Self::WlrSource(s, _) if s.is_alive() => {
                s.send(mime, fd.as_fd());
                true
            }
            Self::ExtSource(s, _) if s.is_alive() => {
                s.send(mime, fd.as_fd());
                true
            }
            Self::PrimarySource(s, _) if s.is_alive() => {
                s.send(mime, fd.as_fd());
                true
            }
            Self::X11 {
                bridge,
                primary,
                ..
            } => {
                bridge.transfer(*primary, mime, fd);
                true
            }
            _ => false,
        }
    }

    /// `true` when `cancelled` was sent to a live Wayland source. X11 has no cancel event.
    fn cancel(&self) -> bool {
        match self {
            Self::DataSource(s, _) if s.is_alive() => {
                s.cancelled();
                true
            }
            Self::WlrSource(s, _) if s.is_alive() => {
                s.cancelled();
                true
            }
            Self::ExtSource(s, _) if s.is_alive() => {
                s.cancelled();
                true
            }
            Self::PrimarySource(s, _) if s.is_alive() => {
                s.cancelled();
                true
            }
            _ => false,
        }
    }

    fn is_wl_source(&self, source: &WlDataSource) -> bool {
        matches!(self, Self::DataSource(current, _) if current == source)
    }

    fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::DataSource(a, _), Self::DataSource(b, _)) => a == b,
            (Self::WlrSource(a, _), Self::WlrSource(b, _)) => a == b,
            (Self::ExtSource(a, _), Self::ExtSource(b, _)) => a == b,
            (Self::PrimarySource(a, _), Self::PrimarySource(b, _)) => a == b,
            _ => false,
        }
    }
}

struct DragFocus {
    surface: WlSurface,
    device: WlDataDevice,
    offer: Option<WlDataOffer>,
    rejected: bool,
}

struct Drag {
    source: Option<WlDataSource>,
    icon: Option<WlSurface>,
    origin: WlSurface,
    local_only: bool,
    source_actions: u32,
    dest_actions: u32,
    dest_actions_set: bool,
    preferred: u32,
    chosen: u32,
    action_sent: bool,
    focus: Option<DragFocus>,
    grabbing: bool,
    dropped: bool,
}

/// Clipboard offers carry the selection. Drag offers look up [`DataDeviceState::drag`].
#[derive(Debug, Clone)]
enum OfferData {
    Selection(ActiveSelection),
    Drag,
}

pub struct DataDeviceState {
    _ddm_global: GlobalId,
    _primary_global: GlobalId,
    _wlr_dc_global: GlobalId,
    _ext_dc_global: GlobalId,
    _toplevel_drag_global: GlobalId,
    pub clipboard: Option<ActiveSelection>,
    pub primary: Option<ActiveSelection>,
    pub data_devices: Vec<WlDataDevice>,
    pub primary_devices: Vec<ZwpPrimarySelectionDeviceV1>,
    pub wlr_devices: Vec<ZwlrDataControlDeviceV1>,
    pub ext_devices: Vec<ExtDataControlDeviceV1>,
    drag: Option<Drag>,
    pub toplevel_drags: Vec<ToplevelDragSession>,
}

impl DataDeviceState {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            _ddm_global: display.create_global::<GefachState, WlDataDeviceManager, ()>(3, ()),
            _primary_global: display
                .create_global::<GefachState, ZwpPrimarySelectionDeviceManagerV1, ()>(1, ()),
            _wlr_dc_global: display
                .create_global::<GefachState, ZwlrDataControlManagerV1, ()>(2, ()),
            _ext_dc_global: display
                .create_global::<GefachState, ExtDataControlManagerV1, ()>(1, ()),
            _toplevel_drag_global: Self::toplevel_drag_global(display),
            clipboard: None,
            primary: None,
            data_devices: Vec::new(),
            primary_devices: Vec::new(),
            wlr_devices: Vec::new(),
            ext_devices: Vec::new(),
            drag: None,
            toplevel_drags: Vec::new(),
        }
    }

    pub(crate) fn drag_source_handle(&self) -> Option<WlDataSource> {
        self.drag.as_ref().filter(|drag| drag.grabbing).and_then(|drag| drag.source.clone())
    }

    pub fn drag_grabbing(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.grabbing)
    }

    pub(crate) fn is_clipboard_source(&self, source: &WlDataSource) -> bool {
        self.clipboard.as_ref().is_some_and(|sel| sel.is_wl_source(source))
    }

    pub(crate) fn drag_uses(&self, source: &WlDataSource) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.source.as_ref() == Some(source))
    }

    pub(crate) fn reannounce_clipboard(&mut self, dh: &DisplayHandle, focus: Option<&Client>) {
        self.announce_clipboard(dh, focus);
    }

    /// Icon surface following the pointer, while the button grab is active.
    pub fn drag_icon(&self) -> Option<WlSurface> {
        self.drag
            .as_ref()
            .filter(|drag| drag.grabbing)
            .and_then(|drag| drag.icon.as_ref().filter(|surface| surface.is_alive()).cloned())
    }

    pub fn drag_motion(
        &mut self,
        dh: &DisplayHandle,
        under: Option<(WlSurface, Point<f64, Logical>)>,
        time_msec: u32,
        ctrl: bool,
        shift: bool,
    ) {
        if !self.drag_grabbing() {
            return;
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.source.as_ref().is_some_and(|source| !source.is_alive()))
        {
            self.cancel_drag(dh);
            return;
        }
        let target = under.filter(|(surface, _)| self.drag_allows(surface));
        let same = match (&self.drag.as_ref().and_then(|drag| drag.focus.as_ref()), &target) {
            (Some(focus), Some((surface, _))) => &focus.surface == surface,
            _ => false,
        };
        if same {
            if let (Some(drag), Some((_, local))) = (&self.drag, &target) {
                if let Some(focus) = &drag.focus {
                    if focus.device.is_alive() {
                        focus.device.motion(time_msec, local.x, local.y);
                    }
                }
            }
            self.refresh_action(ctrl, shift);
            return;
        }
        self.leave_focus();
        let Some((surface, local)) = target else {
            return;
        };
        self.enter_focus(dh, surface, local, time_msec);
        self.refresh_action(ctrl, shift);
    }

    pub fn end_drag_grab(&mut self, dh: &DisplayHandle, ctrl: bool, shift: bool) {
        if !self.drag_grabbing() {
            return;
        }
        let rejected = self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.focus.as_ref().is_some_and(|focus| focus.rejected));
        let has_focus = self.drag.as_ref().is_some_and(|drag| drag.focus.is_some());
        let attached = self.current_toplevel_attachment().is_some();
        if (!has_focus || rejected) && attached {
            self.complete_unowned_toplevel_drop();
            return;
        }
        if !has_focus || rejected {
            if let Some(drag) = &mut self.drag {
                drag.grabbing = false;
                drag.icon = None;
            }
            self.cancel_drag(dh);
            return;
        }
        self.refresh_action(ctrl, shift);
        if let Some(drag) = &mut self.drag {
            drag.grabbing = false;
            drag.icon = None;
        }
        let Some(drag) = &mut self.drag else {
            return;
        };
        if drag.chosen == DND_NONE {
            let source_actions = drag.source_actions;
            let dest = if drag.dest_actions_set {
                drag.dest_actions
            } else {
                source_actions
            };
            drag.chosen = choose_dnd_action(source_actions, dest, DND_COPY, ctrl, shift);
            if drag.chosen == DND_NONE && !drag.dest_actions_set && source_actions == 0 {
                drag.chosen = DND_COPY;
            }
        }
        let chosen = self.drag.as_ref().map(|drag| drag.chosen).unwrap_or(DND_NONE);
        if chosen == DND_NONE {
            if self.current_toplevel_attachment().is_some() {
                self.complete_unowned_toplevel_drop();
            } else {
                self.cancel_drag(dh);
            }
            return;
        }
        self.send_chosen_action(chosen);
        let source = {
            let Some(drag) = &mut self.drag else {
                return;
            };
            drag.dropped = true;
            if let Some(focus) = &drag.focus {
                if focus.device.is_alive() {
                    focus.device.drop();
                }
            }
            drag.source.clone()
        };
        let source_alive = source.as_ref().is_some_and(|source| source.is_alive());
        if let Some(source) = &source {
            if source.is_alive() && source.version() >= 3 {
                source.dnd_drop_performed();
            }
            self.mark_toplevel_drag_ended(source);
        }
        if !source_alive {
            self.drag = None;
        }
    }

    pub fn cancel_drag(&mut self, _dh: &DisplayHandle) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let Some(focus) = &drag.focus {
            if focus.device.is_alive() {
                focus.device.leave();
            }
        }
        if !drag.dropped {
            if let Some(source) = &drag.source {
                if source.is_alive() && source.version() >= 3 {
                    source.cancelled();
                }
                self.mark_toplevel_drag_ended(source);
            }
        }
    }

    /// Button released with a toplevel attached and no accepting drop target.
    /// The source hears a finished drop, so the client keeps the new window.
    pub fn complete_unowned_toplevel_drop(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let Some(focus) = &drag.focus {
            if focus.device.is_alive() {
                focus.device.leave();
            }
        }
        if let Some(source) = &drag.source {
            if source.is_alive() {
                source.target(None);
                if source.version() >= 3 {
                    source.dnd_drop_performed();
                    source.dnd_finished();
                }
            }
            self.mark_toplevel_drag_ended(source);
        }
    }

    pub fn refresh_action(&mut self, ctrl: bool, shift: bool) {
        let Some(drag) = &self.drag else {
            return;
        };
        if drag.dropped || !drag.grabbing || !drag.dest_actions_set {
            return;
        }
        let dest = drag.dest_actions;
        let chosen = choose_dnd_action(drag.source_actions, dest, drag.preferred, ctrl, shift);
        if drag.chosen == chosen && drag.action_sent {
            return;
        }
        if let Some(drag) = &mut self.drag {
            drag.chosen = chosen;
        }
        self.send_chosen_action(chosen);
    }

    fn drag_allows(&self, surface: &WlSurface) -> bool {
        let Some(drag) = &self.drag else {
            return false;
        };
        if drag.local_only {
            return surface.client().is_some() && surface.client() == drag.origin.client();
        }
        true
    }

    fn leave_focus(&mut self) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        if let Some(focus) = drag.focus.take() {
            if focus.device.is_alive() {
                focus.device.leave();
            }
        }
        drag.dest_actions = 0;
        drag.dest_actions_set = false;
        drag.preferred = 0;
        drag.chosen = 0;
        drag.action_sent = false;
        if let Some(source) = &drag.source {
            if source.is_alive() {
                source.target(None);
            }
        }
    }

    fn enter_focus(
        &mut self,
        dh: &DisplayHandle,
        surface: WlSurface,
        local: Point<f64, Logical>,
        _time_msec: u32,
    ) {
        let Some(client) = surface.client() else {
            return;
        };
        let Some(device) = self.device_for_client(&client) else {
            return;
        };
        let serial = next_serial();
        let local_only = self.drag.as_ref().is_some_and(|drag| drag.local_only);
        let mimes = self.drag.as_ref().and_then(|drag| {
            drag.source.as_ref().and_then(|source| {
                source.data::<SourceMimes>().map(|data| data.mimes.lock().unwrap().clone())
            })
        });
        let source_actions = self.drag.as_ref().map(|drag| drag.source_actions).unwrap_or(0);
        let offer = if local_only {
            None
        } else if let Some(mimes) = mimes {
            match client.create_resource::<WlDataOffer, OfferData, GefachState>(
                dh,
                device.version(),
                OfferData::Drag,
            ) {
                Ok(offer) => {
                    if device.is_alive() {
                        device.data_offer(&offer);
                        for mime in mimes {
                            offer.offer(mime);
                        }
                        if offer.version() >= 3 {
                            offer.source_actions(dnd_action(source_actions));
                        }
                    }
                    Some(offer)
                }
                Err(_) => None,
            }
        } else {
            None
        };
        if device.is_alive() {
            device.enter(serial, &surface, local.x, local.y, offer.as_ref());
        }
        if let Some(drag) = &mut self.drag {
            drag.focus = Some(DragFocus {
                surface,
                device,
                offer,
                rejected: false,
            });
        }
    }

    fn device_for_client(&mut self, client: &Client) -> Option<WlDataDevice> {
        self.data_devices.retain(Resource::is_alive);
        self.data_devices.iter().find(|dev| dev.client().as_ref() == Some(client)).cloned()
    }

    fn send_chosen_action(&mut self, chosen: u32) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.action_sent = true;
        let action = dnd_action(chosen);
        if let Some(focus) = &drag.focus {
            if let Some(offer) = &focus.offer {
                if offer.is_alive() && offer.version() >= 3 {
                    offer.action(action);
                }
            }
        }
        if let Some(source) = &drag.source {
            if source.is_alive() && source.version() >= 3 {
                source.action(action);
            }
        }
    }

    fn drag_offer_is_current(&self, offer: &WlDataOffer) -> bool {
        self.drag.as_ref().is_some_and(|drag| {
            drag.focus.as_ref().is_some_and(|focus| focus.offer.as_ref() == Some(offer))
        })
    }

    fn on_drag_accept(&mut self, offer: &WlDataOffer, mime: Option<String>) {
        if !self.drag_offer_is_current(offer) {
            return;
        }
        let Some(drag) = &mut self.drag else {
            return;
        };
        if let Some(focus) = &mut drag.focus {
            focus.rejected = mime.is_none();
        }
        if let Some(source) = &drag.source {
            if source.is_alive() {
                source.target(mime);
            }
        }
    }

    fn on_drag_actions(
        &mut self,
        offer: &WlDataOffer,
        actions: u32,
        preferred: u32,
        ctrl: bool,
        shift: bool,
    ) {
        if !self.drag_offer_is_current(offer) {
            return;
        }
        if let Some(drag) = &mut self.drag {
            drag.dest_actions = actions & DND_MASK;
            drag.dest_actions_set = true;
            drag.preferred = preferred & DND_MASK;
            drag.action_sent = false;
        }
        if self.drag.as_ref().is_some_and(|drag| drag.dropped) {
            let chosen = {
                let drag = self.drag.as_ref().unwrap();
                choose_dnd_action(
                    drag.source_actions,
                    drag.dest_actions,
                    drag.preferred,
                    false,
                    false,
                )
            };
            if let Some(drag) = &mut self.drag {
                drag.chosen = chosen;
            }
            self.send_chosen_action(chosen);
            return;
        }
        self.refresh_action(ctrl, shift);
    }

    fn on_drag_finish(&mut self, offer: &WlDataOffer) -> bool {
        if !self.drag_offer_is_current(offer) {
            return false;
        }
        let dropped = self.drag.as_ref().is_some_and(|drag| drag.dropped);
        if !dropped {
            return false;
        }
        let Some(drag) = self.drag.take() else {
            return false;
        };
        if let Some(source) = &drag.source {
            if source.is_alive() && source.version() >= 3 {
                source.dnd_finished();
            }
        }
        true
    }

    fn on_drag_offer_destroy(&mut self, offer: &WlDataOffer) {
        if !self.drag_offer_is_current(offer) {
            return;
        }
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.dropped {
            if let Some(source) = &drag.source {
                if source.is_alive() && source.version() >= 3 {
                    source.cancelled();
                }
            }
        }
    }

    fn on_drag_receive(&self, offer: &WlDataOffer, mime: String, fd: std::os::unix::io::OwnedFd) {
        if !self.drag_offer_is_current(offer) {
            return;
        }
        let Some(source) = self.drag.as_ref().and_then(|drag| drag.source.as_ref()) else {
            return;
        };
        if source.is_alive() {
            source.send(mime, fd.as_fd());
        }
    }

    pub fn set_clipboard(
        &mut self,
        dh: &DisplayHandle,
        next: Option<ActiveSelection>,
        focus: Option<&Client>,
    ) {
        if self.replace(true, next) {
            self.announce_clipboard(dh, focus);
        }
    }

    pub fn set_primary(
        &mut self,
        dh: &DisplayHandle,
        next: Option<ActiveSelection>,
        focus: Option<&Client>,
        enabled: bool,
    ) {
        if !enabled {
            return;
        }
        if self.replace(false, next) {
            self.announce_primary(dh, focus);
        }
    }

    /// Keyboard focus moved. Seat devices of the new client learn the current selections.
    /// Data-control devices already heard about the selection when it changed.
    pub fn on_keyboard_focus(&mut self, dh: &DisplayHandle, focus: Option<&Client>, primary: bool) {
        self.retain_alive();
        let Some(focus) = focus else {
            return;
        };
        let clipboard = self.clipboard.clone();
        for dev in &self.data_devices {
            if dev.client().as_ref() == Some(focus) {
                send_wl_selection(dh, dev, clipboard.clone());
            }
        }
        if !primary {
            return;
        }
        let primary_sel = self.primary.clone();
        for dev in &self.primary_devices {
            if dev.client().as_ref() == Some(focus) {
                send_primary_selection(dh, dev, primary_sel.clone());
            }
        }
    }

    fn replace(&mut self, clipboard: bool, next: Option<ActiveSelection>) -> bool {
        let slot = if clipboard {
            &mut self.clipboard
        } else {
            &mut self.primary
        };
        if slot.as_ref().is_some_and(|prev| next.as_ref().is_some_and(|n| prev.same_source(n))) {
            return false;
        }
        if let Some(prev) = slot.take() {
            prev.cancel();
        }
        *slot = next;
        true
    }

    fn announce_clipboard(&mut self, dh: &DisplayHandle, focus: Option<&Client>) {
        self.retain_alive();
        let sel = self.clipboard.clone();
        if let Some(focus) = focus {
            for dev in &self.data_devices {
                if dev.client().as_ref() == Some(focus) {
                    send_wl_selection(dh, dev, sel.clone());
                }
            }
        }
        for dev in &self.wlr_devices {
            send_wlr_selection(dh, dev, sel.clone());
        }
        for dev in &self.ext_devices {
            send_ext_selection(dh, dev, sel.clone());
        }
    }

    fn announce_primary(&mut self, dh: &DisplayHandle, focus: Option<&Client>) {
        self.retain_alive();
        let sel = self.primary.clone();
        if let Some(focus) = focus {
            for dev in &self.primary_devices {
                if dev.client().as_ref() == Some(focus) {
                    send_primary_selection(dh, dev, sel.clone());
                }
            }
        }
        for dev in &self.wlr_devices {
            if dev.version() >= 2 {
                send_wlr_primary(dh, dev, sel.clone());
            }
        }
        for dev in &self.ext_devices {
            send_ext_primary(dh, dev, sel.clone());
        }
    }

    fn retain_alive(&mut self) {
        self.data_devices.retain(Resource::is_alive);
        self.primary_devices.retain(Resource::is_alive);
        self.wlr_devices.retain(Resource::is_alive);
        self.ext_devices.retain(Resource::is_alive);
    }
}

fn send_wl_selection(dh: &DisplayHandle, dev: &WlDataDevice, sel: Option<ActiveSelection>) {
    if !dev.is_alive() {
        return;
    }
    let Some(sel) = sel else {
        dev.selection(None);
        return;
    };
    let Some(client) = dev.client() else {
        return;
    };
    let Ok(offer) = client.create_resource::<WlDataOffer, OfferData, GefachState>(
        dh,
        dev.version(),
        OfferData::Selection(sel.clone()),
    ) else {
        return;
    };
    dev.data_offer(&offer);
    for mime in sel.mime_types() {
        offer.offer(mime);
    }
    dev.selection(Some(&offer));
}

fn send_primary_selection(
    dh: &DisplayHandle,
    dev: &ZwpPrimarySelectionDeviceV1,
    sel: Option<ActiveSelection>,
) {
    if !dev.is_alive() {
        return;
    }
    let Some(sel) = sel else {
        dev.selection(None);
        return;
    };
    let Some(client) = dev.client() else {
        return;
    };
    let Ok(offer) = client
        .create_resource::<ZwpPrimarySelectionOfferV1, Option<ActiveSelection>, GefachState>(
            dh,
            1,
            Some(sel.clone()),
        )
    else {
        return;
    };
    dev.data_offer(&offer);
    for mime in sel.mime_types() {
        offer.offer(mime);
    }
    dev.selection(Some(&offer));
}

fn send_wlr_selection(
    dh: &DisplayHandle,
    dev: &ZwlrDataControlDeviceV1,
    sel: Option<ActiveSelection>,
) {
    if !dev.is_alive() {
        return;
    }
    let Some(sel) = sel else {
        dev.selection(None);
        return;
    };
    let Some(client) = dev.client() else {
        return;
    };
    let Ok(offer) = client
        .create_resource::<ZwlrDataControlOfferV1, Option<ActiveSelection>, GefachState>(
            dh,
            1,
            Some(sel.clone()),
        )
    else {
        return;
    };
    dev.data_offer(&offer);
    for mime in sel.mime_types() {
        offer.offer(mime);
    }
    dev.selection(Some(&offer));
}

fn send_wlr_primary(
    dh: &DisplayHandle,
    dev: &ZwlrDataControlDeviceV1,
    sel: Option<ActiveSelection>,
) {
    if !dev.is_alive() || dev.version() < 2 {
        return;
    }
    let Some(sel) = sel else {
        dev.primary_selection(None);
        return;
    };
    let Some(client) = dev.client() else {
        return;
    };
    let Ok(offer) = client
        .create_resource::<ZwlrDataControlOfferV1, Option<ActiveSelection>, GefachState>(
            dh,
            1,
            Some(sel.clone()),
        )
    else {
        return;
    };
    dev.data_offer(&offer);
    for mime in sel.mime_types() {
        offer.offer(mime);
    }
    dev.primary_selection(Some(&offer));
}

fn send_ext_selection(
    dh: &DisplayHandle,
    dev: &ExtDataControlDeviceV1,
    sel: Option<ActiveSelection>,
) {
    if !dev.is_alive() {
        return;
    }
    let Some(sel) = sel else {
        dev.selection(None);
        return;
    };
    let Some(client) = dev.client() else {
        return;
    };
    let Ok(offer) = client
        .create_resource::<ExtDataControlOfferV1, Option<ActiveSelection>, GefachState>(
            dh,
            1,
            Some(sel.clone()),
        )
    else {
        return;
    };
    dev.data_offer(&offer);
    for mime in sel.mime_types() {
        offer.offer(mime);
    }
    dev.selection(Some(&offer));
}

fn send_ext_primary(
    dh: &DisplayHandle,
    dev: &ExtDataControlDeviceV1,
    sel: Option<ActiveSelection>,
) {
    if !dev.is_alive() {
        return;
    }
    let Some(sel) = sel else {
        dev.primary_selection(None);
        return;
    };
    let Some(client) = dev.client() else {
        return;
    };
    let Ok(offer) = client
        .create_resource::<ExtDataControlOfferV1, Option<ActiveSelection>, GefachState>(
            dh,
            1,
            Some(sel.clone()),
        )
    else {
        return;
    };
    dev.data_offer(&offer);
    for mime in sel.mime_types() {
        offer.offer(mime);
    }
    dev.primary_selection(Some(&offer));
}

impl GlobalDispatch<WlDataDeviceManager, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlDataDeviceManager>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlDataDeviceManager, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &WlDataDeviceManager,
        request: wl_data_device_manager::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_data_device_manager::Request::CreateDataSource {
                id,
            } => {
                data_init.init(id, SourceMimes::default());
            }
            wl_data_device_manager::Request::GetDataDevice {
                id,
                ..
            } => {
                let dev = data_init.init(id, ());
                state.data_device_state.data_devices.retain(Resource::is_alive);
                state.data_device_state.data_devices.push(dev);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, SourceMimes> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &WlDataSource,
        request: wl_data_source::Request,
        data: &SourceMimes,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_data_source::Request::Offer {
                mime_type,
            } => {
                data.mimes.lock().unwrap().push(mime_type);
            }
            wl_data_source::Request::SetActions {
                dnd_actions,
            } => {
                let bits = dnd_bits(dnd_actions);
                *data.actions.lock().unwrap() = bits;
                let is_drag_source = state
                    .data_device_state
                    .drag
                    .as_ref()
                    .is_some_and(|drag| drag.source.as_ref() == Some(resource));
                if is_drag_source {
                    if let Some(drag) = &mut state.data_device_state.drag {
                        drag.source_actions = bits;
                        drag.action_sent = false;
                    }
                    let mods = state.seat.keyboard.modifier_state();
                    state.data_device_state.refresh_action(mods.ctrl, mods.shift);
                }
            }
            wl_data_source::Request::Destroy => {
                let is_drag_source = state
                    .data_device_state
                    .drag
                    .as_ref()
                    .is_some_and(|drag| drag.source.as_ref() == Some(resource));
                if is_drag_source {
                    let dh = state.display_handle.clone();
                    if state.data_device_state.drag.as_ref().is_some_and(|drag| drag.dropped) {
                        state.data_device_state.drag = None;
                    } else {
                        state.data_device_state.cancel_drag(&dh);
                    }
                    state.settle_toplevel_drag(false);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &WlDataDevice,
        request: wl_data_device::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_data_device::Request::SetSelection {
                source,
                ..
            } => {
                if let Some(source) = source.as_ref() {
                    if crate::wayland::toplevel_drag::reject_selection_source(state, source) {
                        return;
                    }
                    if source_already_used(source) {
                        // A drag source must not also become the clipboard.
                        if state.data_device_state.drag_uses(source) {
                            resource.post_error(
                                wl_data_device::Error::UsedSource,
                                "data source already used",
                            );
                            return;
                        }
                        // Firefox claims one clipboard source on every wl_data_device
                        // it created. A protocol error here disconnects the browser.
                        if state.data_device_state.is_clipboard_source(source) {
                            let focus = keyboard_focus_client(state);
                            let dh = state.display_handle.clone();
                            state.data_device_state.reannounce_clipboard(&dh, focus.as_ref());
                            return;
                        }
                    }
                }
                let next = source.map(|s| {
                    mark_source_used(&s);
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::DataSource(s, m)
                });
                let focus = keyboard_focus_client(state);
                let dh = state.display_handle.clone();
                state.data_device_state.set_clipboard(&dh, next, focus.as_ref());
                crate::xwayland::push_wayland_selection(state, false);
            }
            wl_data_device::Request::StartDrag {
                source,
                origin,
                icon,
                serial,
            } => {
                if state.seat.pointer.buttons_down == 0
                    || state.seat.pointer.grab_serial != Some(serial)
                {
                    return;
                }
                if let Some(source) = source.as_ref() {
                    if source_already_used(source) {
                        resource.post_error(
                            wl_data_device::Error::UsedSource,
                            "data source already used",
                        );
                        return;
                    }
                }
                if let Some(icon) = icon.as_ref() {
                    let role = SurfaceData::of(icon).map(|data| data.inner.lock().unwrap().role);
                    if role.is_some_and(|role| {
                        role != SurfaceRole::None && role != SurfaceRole::DragIcon
                    }) {
                        resource.post_error(
                            wl_data_device::Error::Role,
                            "drag icon surface has another role",
                        );
                        return;
                    }
                    if let Some(data) = SurfaceData::of(icon) {
                        data.inner.lock().unwrap().role = SurfaceRole::DragIcon;
                    }
                }
                let dh = state.display_handle.clone();
                if state.data_device_state.drag.as_ref().is_some_and(|drag| drag.dropped) {
                    if let Some(drag) = state.data_device_state.drag.take() {
                        if let Some(source) = drag.source {
                            if source.is_alive() && source.version() >= 3 {
                                source.dnd_finished();
                            }
                        }
                    }
                } else if state.data_device_state.drag.is_some() {
                    state.data_device_state.cancel_drag(&dh);
                    state.settle_toplevel_drag(false);
                }
                if let Some(source) = source.as_ref() {
                    mark_source_used(source);
                }
                let source_actions = source
                    .as_ref()
                    .and_then(|source| source.data::<SourceMimes>())
                    .map(|data| *data.actions.lock().unwrap())
                    .unwrap_or(0);
                let local_only = source.is_none();
                state.data_device_state.drag = Some(Drag {
                    source,
                    icon,
                    origin,
                    local_only,
                    source_actions,
                    dest_actions: 0,
                    dest_actions_set: false,
                    preferred: 0,
                    chosen: 0,
                    action_sent: false,
                    focus: None,
                    grabbing: true,
                    dropped: false,
                });
                let pos = state.cursor_pos;
                let under = state.surface_under(pos);
                let mods = state.seat.keyboard.modifier_state();
                state.data_device_state.drag_motion(&dh, under, 0, mods.ctrl, mods.shift);
                state.sync_toplevel_drag_window();
            }
            _ => {}
        }
    }
}

fn source_already_used(source: &WlDataSource) -> bool {
    source.data::<SourceMimes>().is_some_and(|data| *data.used.lock().unwrap())
}

fn mark_source_used(source: &WlDataSource) {
    if let Some(data) = source.data::<SourceMimes>() {
        *data.used.lock().unwrap() = true;
    }
}

fn keyboard_focus_client(state: &GefachState) -> Option<Client> {
    state.seat.keyboard.focused_surface().and_then(|surface| surface.client())
}

impl Dispatch<WlDataOffer, OfferData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &WlDataOffer,
        request: wl_data_offer::Request,
        data: &OfferData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match data {
            OfferData::Selection(sel) => match request {
                wl_data_offer::Request::Receive {
                    mime_type,
                    fd,
                } => {
                    sel.send(mime_type, fd);
                }
                wl_data_offer::Request::Accept {
                    mime_type,
                    ..
                } => {
                    if let ActiveSelection::DataSource(src, _) = sel {
                        if src.is_alive() {
                            src.target(mime_type);
                        }
                    }
                }
                _ => {}
            },
            OfferData::Drag => match request {
                wl_data_offer::Request::Receive {
                    mime_type,
                    fd,
                } => {
                    state.data_device_state.on_drag_receive(resource, mime_type, fd);
                }
                wl_data_offer::Request::Accept {
                    mime_type,
                    ..
                } => {
                    state.data_device_state.on_drag_accept(resource, mime_type);
                }
                wl_data_offer::Request::SetActions {
                    dnd_actions,
                    preferred_action,
                } => {
                    let mods = state.seat.keyboard.modifier_state();
                    state.data_device_state.on_drag_actions(
                        resource,
                        dnd_bits(dnd_actions),
                        dnd_bits(preferred_action),
                        mods.ctrl,
                        mods.shift,
                    );
                }
                wl_data_offer::Request::Finish => {
                    if !state.data_device_state.on_drag_finish(resource) {
                        resource.post_error(
                            wl_data_offer::Error::InvalidFinish,
                            "finish without a drop",
                        );
                    }
                }
                wl_data_offer::Request::Destroy => {
                    state.data_device_state.on_drag_offer_destroy(resource);
                }
                _ => {}
            },
        }
    }
}

impl GlobalDispatch<ZwpPrimarySelectionDeviceManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpPrimarySelectionDeviceManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpPrimarySelectionDeviceManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwpPrimarySelectionDeviceManagerV1,
        request: zwp_primary_selection_device_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_primary_selection_device_manager_v1::Request::CreateSource {
                id,
            } => {
                data_init.init(id, SourceMimes::default());
            }
            zwp_primary_selection_device_manager_v1::Request::GetDevice {
                id,
                ..
            } => {
                let dev = data_init.init(id, ());
                state.data_device_state.primary_devices.retain(Resource::is_alive);
                state.data_device_state.primary_devices.push(dev);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPrimarySelectionSourceV1, SourceMimes> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwpPrimarySelectionSourceV1,
        request: zwp_primary_selection_source_v1::Request,
        data: &SourceMimes,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_primary_selection_source_v1::Request::Offer {
            mime_type,
        } = request
        {
            data.mimes.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<ZwpPrimarySelectionDeviceV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwpPrimarySelectionDeviceV1,
        request: zwp_primary_selection_device_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_primary_selection_device_v1::Request::SetSelection {
            source,
            ..
        } = request
        {
            let next = source.map(|s| {
                let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                ActiveSelection::PrimarySource(s, m)
            });
            let focus = keyboard_focus_client(state);
            let dh = state.display_handle.clone();
            let enabled = state.rc.primary_selection;
            state.data_device_state.set_primary(&dh, next, focus.as_ref(), enabled);
            crate::xwayland::push_wayland_selection(state, true);
        }
    }
}

impl Dispatch<ZwpPrimarySelectionOfferV1, Option<ActiveSelection>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwpPrimarySelectionOfferV1,
        request: zwp_primary_selection_offer_v1::Request,
        data: &Option<ActiveSelection>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_primary_selection_offer_v1::Request::Receive {
            mime_type,
            fd,
        } = request
        {
            if let Some(sel) = data {
                sel.send(mime_type, fd);
            }
        }
    }
}

impl GlobalDispatch<ZwlrDataControlManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrDataControlManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwlrDataControlManagerV1,
        request: zwlr_data_control_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_data_control_manager_v1::Request::CreateDataSource {
                id,
            } => {
                data_init.init(id, SourceMimes::default());
            }
            zwlr_data_control_manager_v1::Request::GetDataDevice {
                id,
                ..
            } => {
                let dev = data_init.init(id, ());
                let dh = state.display_handle.clone();
                let clipboard = state.data_device_state.clipboard.clone();
                let primary = state.data_device_state.primary.clone();
                let primary_on = state.rc.primary_selection;
                send_wlr_selection(&dh, &dev, clipboard);
                if primary_on {
                    send_wlr_primary(&dh, &dev, primary);
                }
                state.data_device_state.wlr_devices.retain(Resource::is_alive);
                state.data_device_state.wlr_devices.push(dev);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlSourceV1, SourceMimes> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwlrDataControlSourceV1,
        request: zwlr_data_control_source_v1::Request,
        data: &SourceMimes,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_data_control_source_v1::Request::Offer {
            mime_type,
        } = request
        {
            data.mimes.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwlrDataControlDeviceV1,
        request: zwlr_data_control_device_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_data_control_device_v1::Request::SetSelection {
                source,
            } => {
                let next = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::WlrSource(s, m)
                });
                let focus = keyboard_focus_client(state);
                let dh = state.display_handle.clone();
                state.data_device_state.set_clipboard(&dh, next, focus.as_ref());
                crate::xwayland::push_wayland_selection(state, false);
            }
            zwlr_data_control_device_v1::Request::SetPrimarySelection {
                source,
            } => {
                let next = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::WlrSource(s, m)
                });
                let focus = keyboard_focus_client(state);
                let dh = state.display_handle.clone();
                let enabled = state.rc.primary_selection;
                state.data_device_state.set_primary(&dh, next, focus.as_ref(), enabled);
                crate::xwayland::push_wayland_selection(state, true);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlOfferV1, Option<ActiveSelection>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwlrDataControlOfferV1,
        request: zwlr_data_control_offer_v1::Request,
        data: &Option<ActiveSelection>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_data_control_offer_v1::Request::Receive {
            mime_type,
            fd,
        } = request
        {
            if let Some(sel) = data {
                sel.send(mime_type, fd);
            }
        }
    }
}

impl GlobalDispatch<ExtDataControlManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ExtDataControlManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ExtDataControlManagerV1,
        request: ext_data_control_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_data_control_manager_v1::Request::CreateDataSource {
                id,
            } => {
                data_init.init(id, SourceMimes::default());
            }
            ext_data_control_manager_v1::Request::GetDataDevice {
                id,
                ..
            } => {
                let dev = data_init.init(id, ());
                let dh = state.display_handle.clone();
                let clipboard = state.data_device_state.clipboard.clone();
                let primary = state.data_device_state.primary.clone();
                let primary_on = state.rc.primary_selection;
                send_ext_selection(&dh, &dev, clipboard);
                if primary_on {
                    send_ext_primary(&dh, &dev, primary);
                }
                state.data_device_state.ext_devices.retain(Resource::is_alive);
                state.data_device_state.ext_devices.push(dev);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, SourceMimes> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtDataControlSourceV1,
        request: ext_data_control_source_v1::Request,
        data: &SourceMimes,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_data_control_source_v1::Request::Offer {
            mime_type,
        } = request
        {
            data.mimes.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ExtDataControlDeviceV1,
        request: ext_data_control_device_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_data_control_device_v1::Request::SetSelection {
                source,
            } => {
                let next = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::ExtSource(s, m)
                });
                let focus = keyboard_focus_client(state);
                let dh = state.display_handle.clone();
                state.data_device_state.set_clipboard(&dh, next, focus.as_ref());
                crate::xwayland::push_wayland_selection(state, false);
            }
            ext_data_control_device_v1::Request::SetPrimarySelection {
                source,
            } => {
                let next = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::ExtSource(s, m)
                });
                let focus = keyboard_focus_client(state);
                let dh = state.display_handle.clone();
                let enabled = state.rc.primary_selection;
                state.data_device_state.set_primary(&dh, next, focus.as_ref(), enabled);
                crate::xwayland::push_wayland_selection(state, true);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlOfferV1, Option<ActiveSelection>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtDataControlOfferV1,
        request: ext_data_control_offer_v1::Request,
        data: &Option<ActiveSelection>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_data_control_offer_v1::Request::Receive {
            mime_type,
            fd,
        } = request
        {
            if let Some(sel) = data {
                sel.send(mime_type, fd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{GefachClientState, SandboxMeta};
    use crate::xwayland::WmCommand;
    use std::io::{Read, Write};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;
    use wayland_client::protocol::wl_compositor::WlCompositor as CCompositor;
    use wayland_client::protocol::wl_data_device::{self as c_dd, WlDataDevice as CDataDevice};
    use wayland_client::protocol::wl_data_device_manager::{
        DndAction as CDndAction, WlDataDeviceManager as CDataDeviceManager,
    };
    use wayland_client::protocol::wl_data_offer::{self as c_do, WlDataOffer as CDataOffer};
    use wayland_client::protocol::wl_data_source::{self as c_ds, WlDataSource as CDataSource};
    use wayland_client::protocol::wl_registry::{self as c_reg, WlRegistry as CRegistry};
    use wayland_client::protocol::wl_seat::WlSeat as CSeat;
    use wayland_client::protocol::wl_surface::WlSurface as CSurface;
    use wayland_client::{Connection, Dispatch as CDispatch, EventQueue, Proxy, QueueHandle};
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{self as c_ext_d, ExtDataControlDeviceV1 as CExtDevice},
        ext_data_control_manager_v1::ExtDataControlManagerV1 as CExtManager,
        ext_data_control_offer_v1::{self as c_ext_o, ExtDataControlOfferV1 as CExtOffer},
        ext_data_control_source_v1::{self as c_ext_s, ExtDataControlSourceV1 as CExtSource},
    };
    use wayland_protocols::wp::primary_selection::zv1::client::{
        zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1 as CPrimManager,
        zwp_primary_selection_device_v1::{
            self as c_prim_d, ZwpPrimarySelectionDeviceV1 as CPrimDevice,
        },
        zwp_primary_selection_offer_v1::{
            self as c_prim_o, ZwpPrimarySelectionOfferV1 as CPrimOffer,
        },
        zwp_primary_selection_source_v1::{
            self as c_prim_s, ZwpPrimarySelectionSourceV1 as CPrimSource,
        },
    };
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{self as c_wlr_d, ZwlrDataControlDeviceV1 as CWlrDevice},
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as CWlrManager,
        zwlr_data_control_offer_v1::{self as c_wlr_o, ZwlrDataControlOfferV1 as CWlrOffer},
        zwlr_data_control_source_v1::{self as c_wlr_s, ZwlrDataControlSourceV1 as CWlrSource},
    };
    use wayland_server::Display;

    #[derive(Default)]
    struct ClientLog {
        wlr_version: u32,
        ddm_version: u32,
        globals: Vec<String>,
        compositor: Option<CCompositor>,
        seat: Option<CSeat>,
        ddm: Option<CDataDeviceManager>,
        prim_mgr: Option<CPrimManager>,
        wlr_mgr: Option<CWlrManager>,
        ext_mgr: Option<CExtManager>,

        send_payload: Vec<u8>,
        send_mimes: Vec<String>,
        targets: Vec<Option<String>>,
        cancelled_count: usize,
        source_actions_ev: Vec<u32>,
        dnd_drop_performed: usize,
        dnd_finished: usize,

        clip_offers: Vec<(CDataOffer, Vec<String>)>,
        clip_selection: Option<Option<CDataOffer>>,
        clip_selection_events: usize,
        offer_source_actions: Vec<u32>,
        offer_actions: Vec<u32>,

        dnd_enters: Vec<(u32, f64, f64, Option<CDataOffer>)>,
        dnd_motions: Vec<(f64, f64)>,
        dnd_leaves: usize,
        dnd_drops: usize,

        prim_offers: Vec<(CPrimOffer, Vec<String>)>,
        prim_selection: Option<Option<CPrimOffer>>,
        prim_selection_events: usize,

        wlr_offers: Vec<(CWlrOffer, Vec<String>)>,
        wlr_selection: Option<Option<CWlrOffer>>,
        wlr_primary: Option<Option<CWlrOffer>>,
        wlr_primary_events: usize,

        ext_offers: Vec<(CExtOffer, Vec<String>)>,
        ext_selection: Option<Option<CExtOffer>>,
        ext_primary: Option<Option<CExtOffer>>,
        ext_primary_events: usize,
    }

    impl ClientLog {
        fn new(wlr_version: u32, ddm_version: u32, payload: &[u8]) -> Self {
            Self {
                wlr_version,
                ddm_version,
                send_payload: payload.to_vec(),
                ..Self::default()
            }
        }

        fn offer_mimes_wl(&self, offer: &CDataOffer) -> Vec<String> {
            self.clip_offers
                .iter()
                .find(|(o, _)| o == offer)
                .map(|(_, m)| m.clone())
                .unwrap_or_default()
        }

        fn offer_mimes_prim(&self, offer: &CPrimOffer) -> Vec<String> {
            self.prim_offers
                .iter()
                .find(|(o, _)| o == offer)
                .map(|(_, m)| m.clone())
                .unwrap_or_default()
        }

        fn offer_mimes_wlr(&self, offer: &CWlrOffer) -> Vec<String> {
            self.wlr_offers
                .iter()
                .find(|(o, _)| o == offer)
                .map(|(_, m)| m.clone())
                .unwrap_or_default()
        }

        fn offer_mimes_ext(&self, offer: &CExtOffer) -> Vec<String> {
            self.ext_offers
                .iter()
                .find(|(o, _)| o == offer)
                .map(|(_, m)| m.clone())
                .unwrap_or_default()
        }
    }

    fn write_payload_and_drop(fd: OwnedFd, payload: &[u8]) {
        let mut f = std::fs::File::from(fd);
        let _ = f.write_all(payload);
    }

    fn make_pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        assert_eq!(rc, 0, "pipe2 failed");
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    fn read_pipe(fd: OwnedFd) -> Vec<u8> {
        let mut f = std::fs::File::from(fd);
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        buf
    }

    impl CDispatch<CRegistry, ()> for ClientLog {
        fn event(
            state: &mut Self,
            reg: &CRegistry,
            event: c_reg::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let c_reg::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                state.globals.push(interface.clone());
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(4), qh, ()));
                    }
                    "wl_seat" => {
                        state.seat = Some(reg.bind(name, version.min(5), qh, ()));
                    }
                    "wl_data_device_manager" => {
                        state.ddm = Some(reg.bind(name, version.min(state.ddm_version), qh, ()));
                    }
                    "zwp_primary_selection_device_manager_v1" => {
                        state.prim_mgr = Some(reg.bind(name, 1, qh, ()));
                    }
                    "zwlr_data_control_manager_v1" if state.wlr_version > 0 => {
                        state.wlr_mgr =
                            Some(reg.bind(name, version.min(state.wlr_version), qh, ()));
                    }
                    "ext_data_control_manager_v1" => {
                        state.ext_mgr = Some(reg.bind(name, 1, qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    macro_rules! noop_dispatch {
        ($($ty:ty),* $(,)?) => {
            $(
                impl CDispatch<$ty, ()> for ClientLog {
                    fn event(
                        _: &mut Self,
                        _: &$ty,
                        _: <$ty as Proxy>::Event,
                        _: &(),
                        _: &Connection,
                        _: &QueueHandle<Self>,
                    ) {}
                }
            )*
        };
    }
    noop_dispatch!(
        CCompositor,
        CSurface,
        CSeat,
        CDataDeviceManager,
        CPrimManager,
        CWlrManager,
        CExtManager
    );

    impl CDispatch<CDataSource, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CDataSource,
            event: c_ds::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_ds::Event::Target {
                    mime_type,
                } => state.targets.push(mime_type),
                c_ds::Event::Send {
                    mime_type,
                    fd,
                } => {
                    state.send_mimes.push(mime_type);
                    write_payload_and_drop(fd, &state.send_payload);
                }
                c_ds::Event::Cancelled => state.cancelled_count += 1,
                c_ds::Event::DndDropPerformed => state.dnd_drop_performed += 1,
                c_ds::Event::DndFinished => state.dnd_finished += 1,
                c_ds::Event::Action {
                    dnd_action,
                } => state.source_actions_ev.push(match dnd_action {
                    wayland_client::WEnum::Value(a) => a.bits(),
                    wayland_client::WEnum::Unknown(b) => b,
                }),
                _ => {}
            }
        }
    }

    impl CDispatch<CDataOffer, ()> for ClientLog {
        fn event(
            state: &mut Self,
            offer: &CDataOffer,
            event: c_do::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_do::Event::Offer {
                    mime_type,
                } => {
                    if let Some((_, m)) = state.clip_offers.iter_mut().find(|(o, _)| o == offer) {
                        m.push(mime_type);
                    }
                }
                c_do::Event::SourceActions {
                    source_actions,
                } => state.offer_source_actions.push(match source_actions {
                    wayland_client::WEnum::Value(a) => a.bits(),
                    wayland_client::WEnum::Unknown(b) => b,
                }),
                c_do::Event::Action {
                    dnd_action,
                } => state.offer_actions.push(match dnd_action {
                    wayland_client::WEnum::Value(a) => a.bits(),
                    wayland_client::WEnum::Unknown(b) => b,
                }),
                _ => {}
            }
        }
    }

    impl CDispatch<CDataDevice, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CDataDevice,
            event: c_dd::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_dd::Event::DataOffer {
                    id,
                } => state.clip_offers.push((id, Vec::new())),
                c_dd::Event::Selection {
                    id,
                } => {
                    state.clip_selection = Some(id);
                    state.clip_selection_events += 1;
                }
                c_dd::Event::Enter {
                    serial,
                    x,
                    y,
                    id,
                    ..
                } => state.dnd_enters.push((serial, x, y, id)),
                c_dd::Event::Motion {
                    x,
                    y,
                    ..
                } => state.dnd_motions.push((x, y)),
                c_dd::Event::Leave => state.dnd_leaves += 1,
                c_dd::Event::Drop => state.dnd_drops += 1,
                _ => {}
            }
        }

        wayland_client::event_created_child!(ClientLog, CDataDevice, [
            c_dd::EVT_DATA_OFFER_OPCODE => (CDataOffer, ()),
        ]);
    }

    impl CDispatch<CPrimSource, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CPrimSource,
            event: c_prim_s::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_prim_s::Event::Send {
                    mime_type,
                    fd,
                } => {
                    state.send_mimes.push(mime_type);
                    write_payload_and_drop(fd, &state.send_payload);
                }
                c_prim_s::Event::Cancelled => state.cancelled_count += 1,
                _ => {}
            }
        }
    }

    impl CDispatch<CPrimOffer, ()> for ClientLog {
        fn event(
            state: &mut Self,
            offer: &CPrimOffer,
            event: c_prim_o::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let c_prim_o::Event::Offer {
                mime_type,
            } = event
            {
                if let Some((_, m)) = state.prim_offers.iter_mut().find(|(o, _)| o == offer) {
                    m.push(mime_type);
                }
            }
        }
    }

    impl CDispatch<CPrimDevice, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CPrimDevice,
            event: c_prim_d::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_prim_d::Event::DataOffer {
                    offer,
                } => state.prim_offers.push((offer, Vec::new())),
                c_prim_d::Event::Selection {
                    id,
                } => {
                    state.prim_selection = Some(id);
                    state.prim_selection_events += 1;
                }
                _ => {}
            }
        }

        wayland_client::event_created_child!(ClientLog, CPrimDevice, [
            c_prim_d::EVT_DATA_OFFER_OPCODE => (CPrimOffer, ()),
        ]);
    }

    impl CDispatch<CWlrSource, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CWlrSource,
            event: c_wlr_s::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_wlr_s::Event::Send {
                    mime_type,
                    fd,
                } => {
                    state.send_mimes.push(mime_type);
                    write_payload_and_drop(fd, &state.send_payload);
                }
                c_wlr_s::Event::Cancelled => state.cancelled_count += 1,
                _ => {}
            }
        }
    }

    impl CDispatch<CWlrOffer, ()> for ClientLog {
        fn event(
            state: &mut Self,
            offer: &CWlrOffer,
            event: c_wlr_o::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let c_wlr_o::Event::Offer {
                mime_type,
            } = event
            {
                if let Some((_, m)) = state.wlr_offers.iter_mut().find(|(o, _)| o == offer) {
                    m.push(mime_type);
                }
            }
        }
    }

    impl CDispatch<CWlrDevice, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CWlrDevice,
            event: c_wlr_d::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_wlr_d::Event::DataOffer {
                    id,
                } => state.wlr_offers.push((id, Vec::new())),
                c_wlr_d::Event::Selection {
                    id,
                } => state.wlr_selection = Some(id),
                c_wlr_d::Event::PrimarySelection {
                    id,
                } => {
                    state.wlr_primary = Some(id);
                    state.wlr_primary_events += 1;
                }
                _ => {}
            }
        }

        wayland_client::event_created_child!(ClientLog, CWlrDevice, [
            c_wlr_d::EVT_DATA_OFFER_OPCODE => (CWlrOffer, ()),
        ]);
    }

    impl CDispatch<CExtSource, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CExtSource,
            event: c_ext_s::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_ext_s::Event::Send {
                    mime_type,
                    fd,
                } => {
                    state.send_mimes.push(mime_type);
                    write_payload_and_drop(fd, &state.send_payload);
                }
                c_ext_s::Event::Cancelled => state.cancelled_count += 1,
                _ => {}
            }
        }
    }

    impl CDispatch<CExtOffer, ()> for ClientLog {
        fn event(
            state: &mut Self,
            offer: &CExtOffer,
            event: c_ext_o::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let c_ext_o::Event::Offer {
                mime_type,
            } = event
            {
                if let Some((_, m)) = state.ext_offers.iter_mut().find(|(o, _)| o == offer) {
                    m.push(mime_type);
                }
            }
        }
    }

    impl CDispatch<CExtDevice, ()> for ClientLog {
        fn event(
            state: &mut Self,
            _: &CExtDevice,
            event: c_ext_d::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                c_ext_d::Event::DataOffer {
                    id,
                } => state.ext_offers.push((id, Vec::new())),
                c_ext_d::Event::Selection {
                    id,
                } => state.ext_selection = Some(id),
                c_ext_d::Event::PrimarySelection {
                    id,
                } => {
                    state.ext_primary = Some(id);
                    state.ext_primary_events += 1;
                }
                _ => {}
            }
        }

        wayland_client::event_created_child!(ClientLog, CExtDevice, [
            c_ext_d::EVT_DATA_OFFER_OPCODE => (CExtOffer, ()),
        ]);
    }

    struct TestClient {
        conn: Connection,
        eq: EventQueue<ClientLog>,
        qh: QueueHandle<ClientLog>,
        log: ClientLog,
    }

    impl TestClient {
        fn connect(
            display: &mut Display<GefachState>,
            client_data: Arc<GefachClientState>,
            wlr_version: u32,
            payload: &[u8],
        ) -> Self {
            Self::connect_with_ddm(display, client_data, wlr_version, 3, payload)
        }

        fn connect_with_ddm(
            display: &mut Display<GefachState>,
            client_data: Arc<GefachClientState>,
            wlr_version: u32,
            ddm_version: u32,
            payload: &[u8],
        ) -> Self {
            let (server_sock, client_sock) = UnixStream::pair().unwrap();
            display.handle().insert_client(server_sock, client_data).unwrap();
            let conn = Connection::from_socket(client_sock).unwrap();
            let eq = conn.new_event_queue();
            let qh = eq.handle();
            let _reg = conn.display().get_registry(&qh, ());
            Self {
                conn,
                eq,
                qh,
                log: ClientLog::new(wlr_version, ddm_version, payload),
            }
        }

        fn flush(&self) {
            let _ = self.conn.flush();
        }

        fn read_and_dispatch(&mut self) {
            let _ = self.conn.flush();
            if let Some(guard) = self.conn.prepare_read() {
                let _ = guard.read();
            }
            let _ = self.eq.dispatch_pending(&mut self.log);
        }
    }

    fn make_state() -> (Display<GefachState>, GefachState, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let display: Display<GefachState> = Display::new().unwrap();
        let state = GefachState::new(
            display.handle(),
            "test-dd".to_string(),
            None,
            Some(tmp.path().to_path_buf()),
            false,
        );
        (display, state, tmp)
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        clients: &mut [&mut TestClient],
    ) {
        for _ in 0..3 {
            for c in clients.iter_mut() {
                c.flush();
            }
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();
            for c in clients.iter_mut() {
                c.read_and_dispatch();
            }
        }
    }

    #[test]
    fn dnd_action_honors_preference_and_modifiers() {
        let both = DND_COPY | DND_MOVE;
        assert_eq!(choose_dnd_action(both, both, DND_MOVE, false, false), DND_MOVE);
        assert_eq!(choose_dnd_action(both, both, 0, false, false), DND_COPY);
        assert_eq!(choose_dnd_action(both, DND_MOVE, DND_COPY, false, false), DND_MOVE);
        assert_eq!(choose_dnd_action(both, both, DND_MOVE, true, false), DND_COPY);
        assert_eq!(choose_dnd_action(both, both, DND_COPY, false, true), DND_MOVE);
        assert_eq!(choose_dnd_action(both, both, DND_COPY, true, true), DND_COPY);
        assert_eq!(
            choose_dnd_action(both | DND_ASK, both | DND_ASK, DND_COPY, true, true),
            DND_ASK
        );
        assert_eq!(choose_dnd_action(DND_COPY, DND_COPY, DND_COPY, false, true), DND_COPY);
        assert_eq!(choose_dnd_action(0, 0, 0, false, false), 0);
        // dnd_bits masks unknown bits outside DND_MASK
        assert_eq!(dnd_bits(WEnum::Unknown(DND_MOVE | 0xF0)), DND_MOVE);
        assert_eq!(dnd_action(DND_COPY | 0xF0), DndAction::Copy);
    }

    #[test]
    fn active_selection_x11_helpers_and_transfer() {
        let (tx, rx) = mpsc::channel();
        let (wake_tx, _wake_rx) = UnixStream::pair().unwrap();
        let bridge = X11Bridge::new(tx, wake_tx);
        let sel = ActiveSelection::x11(false, vec!["UTF8_STRING".into()], bridge);

        assert!(sel.is_x11());
        assert_eq!(sel.export_mimes(), None);
        assert_eq!(sel.mime_types(), vec!["UTF8_STRING".to_string()]);
        assert!(!sel.same_source(&sel));
        assert!(!sel.cancel());

        let (_r, w) = make_pipe();
        assert!(sel.send("UTF8_STRING".into(), w));
        match rx.try_recv().expect("expected WmCommand::Transfer") {
            WmCommand::Transfer {
                primary,
                mime,
                ..
            } => {
                assert!(!primary);
                assert_eq!(mime, "UTF8_STRING");
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn wl_data_device_clipboard_focus_transfer_reannounce_and_cancel() {
        let (mut display, mut state, _tmp) = make_state();
        let mut ca = TestClient::connect(
            &mut display,
            Arc::new(GefachClientState::default()),
            2,
            b"hello-clip",
        );
        let mut cb = TestClient::connect(
            &mut display,
            Arc::new(GefachClientState::default()),
            2,
            b"world-clip",
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let sa = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let sb = cb.log.compositor.as_ref().unwrap().create_surface(&cb.qh, ());
        let da =
            ca.log.ddm.as_ref().unwrap().get_data_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ());
        let da2 =
            ca.log.ddm.as_ref().unwrap().get_data_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ());
        let db =
            cb.log.ddm.as_ref().unwrap().get_data_device(cb.log.seat.as_ref().unwrap(), &cb.qh, ());
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        // Resolve server WlSurface handles from the newly created resources
        let srv_sa: WlSurface = state.data_device_state.data_devices[0]
            .client()
            .unwrap()
            .object_from_protocol_id::<WlSurface>(&display.handle(), sa.id().protocol_id())
            .unwrap();
        let srv_sb: WlSurface = state.data_device_state.data_devices[2]
            .client()
            .unwrap()
            .object_from_protocol_id::<WlSurface>(&display.handle(), sb.id().protocol_id())
            .unwrap();

        // Focus client A
        state.seat.keyboard.set_focus(Some(srv_sa.clone()), next_serial());

        // Client A sets clipboard source_1
        let src1 = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src1.offer("text/plain".into());
        da.set_selection(Some(&src1), 1);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let srv_src1: WlDataSource = state.data_device_state.data_devices[0]
            .client()
            .unwrap()
            .object_from_protocol_id::<WlDataSource>(&display.handle(), src1.id().protocol_id())
            .unwrap();
        assert!(state.data_device_state.is_clipboard_source(&srv_src1));
        let clip = state.data_device_state.clipboard.as_ref().unwrap();
        assert!(!clip.is_x11());
        assert_eq!(clip.export_mimes(), Some(vec!["text/plain".to_string()]));
        assert!(clip.same_source(clip));
        assert!(clip.is_wl_source(&srv_src1));

        // Client A receives offer & accepts (tested separately from receive) + reads bytes
        let offer_a = ca.log.clip_selection.clone().flatten().expect("A should get clip offer");
        assert_eq!(ca.log.offer_mimes_wl(&offer_a), vec!["text/plain"]);
        offer_a.accept(1, Some("text/accept-only".into()));
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(ca.log.targets.contains(&Some("text/accept-only".to_string())));

        let (r1, w1) = make_pipe();
        offer_a.receive("text/plain".into(), w1.as_fd());
        drop(w1);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(ca.log.targets.contains(&Some("text/plain".to_string())));
        assert_eq!(read_pipe(r1), b"hello-clip");

        // Move keyboard focus A -> B; B receives clipboard offer and reads bytes
        state.seat.keyboard.set_focus(Some(srv_sb.clone()), next_serial());
        let focus_b = keyboard_focus_client(&state);
        state.data_device_state.on_keyboard_focus(&display.handle(), focus_b.as_ref(), true);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let offer_b = cb.log.clip_selection.clone().flatten().expect("B should get clip offer");
        assert_eq!(cb.log.offer_mimes_wl(&offer_b), vec!["text/plain"]);
        let (r2, w2) = make_pipe();
        offer_b.receive("text/plain".into(), w2.as_fd());
        drop(w2);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(read_pipe(r2), b"hello-clip");

        // Reannounce: A sets same src1 on its second data device -> does NOT cancel src1
        let prev_b_events = cb.log.clip_selection_events;
        da2.set_selection(Some(&src1), 2);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, 0);
        assert!(cb.log.clip_selection_events > prev_b_events);

        // Client B replaces clipboard with src2 -> src1 cancelled
        let src2 = cb.log.ddm.as_ref().unwrap().create_data_source(&cb.qh, ());
        src2.offer("text/html".into());
        db.set_selection(Some(&src2), 3);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, 1);
        assert!(!state.data_device_state.is_clipboard_source(&srv_src1));
        let offer_b2 = cb.log.clip_selection.clone().flatten().unwrap();
        assert_eq!(cb.log.offer_mimes_wl(&offer_b2), vec!["text/html"]);

        // Client B clears clipboard -> src2 cancelled, B receives selection(None)
        db.set_selection(None, 4);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.cancelled_count, 1);
        assert_eq!(cb.log.clip_selection, Some(None));

        // Reusing already-used src1 for start_drag triggers UsedSource protocol error
        let valid_serial = next_serial();
        state.seat.pointer.buttons_down = 1;
        state.seat.pointer.grab_serial = Some(valid_serial);
        da.start_drag(Some(&src1), &sa, None, valid_serial);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(ca.conn.protocol_error().is_some(), "expected UsedSource protocol error");

        let _ = (srv_sa, srv_sb);
        drop((da, da2, db, sa, sb, src1, src2, offer_a, offer_b, offer_b2));
        drop((ca, cb));
        let _ = display.dispatch_clients(&mut state);
    }

    #[test]
    fn primary_selection_lifecycle() {
        let (mut display, mut state, _tmp) = make_state();
        let mut ca =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"prim-a");
        let mut cb =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"prim-b");
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let sa = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let sb = cb.log.compositor.as_ref().unwrap().create_surface(&cb.qh, ());
        let pa =
            ca.log.prim_mgr.as_ref().unwrap().get_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ());
        let pb =
            cb.log.prim_mgr.as_ref().unwrap().get_device(cb.log.seat.as_ref().unwrap(), &cb.qh, ());
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let srv_sa: WlSurface = state.data_device_state.primary_devices[0]
            .client()
            .unwrap()
            .object_from_protocol_id::<WlSurface>(&display.handle(), sa.id().protocol_id())
            .unwrap();
        let srv_sb: WlSurface = state.data_device_state.primary_devices[1]
            .client()
            .unwrap()
            .object_from_protocol_id::<WlSurface>(&display.handle(), sb.id().protocol_id())
            .unwrap();
        state.seat.keyboard.set_focus(Some(srv_sa), next_serial());

        // Disabled primary selection is ignored
        state.rc.primary_selection = false;
        let ps_off = ca.log.prim_mgr.as_ref().unwrap().create_source(&ca.qh, ());
        ps_off.offer("text/plain".into());
        pa.set_selection(Some(&ps_off), 1);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(state.data_device_state.primary.is_none());
        assert_eq!(ca.log.prim_selection_events, 0);

        // Enabled primary selection lifecycle
        state.rc.primary_selection = true;
        let ps1 = ca.log.prim_mgr.as_ref().unwrap().create_source(&ca.qh, ());
        ps1.offer("text/plain;charset=utf-8".into());
        pa.set_selection(Some(&ps1), 2);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off_a = ca.log.prim_selection.clone().flatten().expect("A should get primary offer");
        assert_eq!(ca.log.offer_mimes_prim(&off_a), vec!["text/plain;charset=utf-8"]);
        let (r1, w1) = make_pipe();
        off_a.receive("text/plain;charset=utf-8".into(), w1.as_fd());
        drop(w1);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(read_pipe(r1), b"prim-a");

        // Focus moves A -> B
        state.seat.keyboard.set_focus(Some(srv_sb), next_serial());
        let focus_b = keyboard_focus_client(&state);
        state.data_device_state.on_keyboard_focus(&display.handle(), focus_b.as_ref(), true);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off_b = cb.log.prim_selection.clone().flatten().expect("B should get primary offer");
        let (r2, w2) = make_pipe();
        off_b.receive("text/plain;charset=utf-8".into(), w2.as_fd());
        drop(w2);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(read_pipe(r2), b"prim-a");

        // Re-setting same ps1 does NOT cancel it (PrimarySource::same_source == true)
        let prim_sel1 = state.data_device_state.primary.clone().unwrap();
        assert!(prim_sel1.same_source(&prim_sel1));
        pa.set_selection(Some(&ps1), 20);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, 0);

        // Replace with ps2 -> ps1 cancelled, and same_source between distinct PrimarySource is false
        let ps2 = cb.log.prim_mgr.as_ref().unwrap().create_source(&cb.qh, ());
        ps2.offer("text/plain".into());
        pb.set_selection(Some(&ps2), 3);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, 1);
        let prim_sel2 = state.data_device_state.primary.clone().unwrap();
        assert!(!prim_sel1.same_source(&prim_sel2));

        // Clear -> ps2 cancelled, B gets None
        pb.set_selection(None, 4);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.cancelled_count, 1);
        assert_eq!(cb.log.prim_selection, Some(None));

        drop((pa, pb, sa, sb, ps_off, ps1, ps2, off_a, off_b));
        drop((ca, cb));
        let _ = display.dispatch_clients(&mut state);
    }

    #[test]
    fn wlr_and_ext_data_control_and_sandbox_visibility() {
        let (mut display, mut state, _tmp) = make_state();
        state.rc.primary_selection = true;

        let mut sandboxed = TestClient::connect(
            &mut display,
            Arc::new(GefachClientState::sandboxed(SandboxMeta::default())),
            2,
            b"",
        );
        let mut reg_a =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"reg-a");
        let mut wlr_v2 =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"wlr-v2");
        let mut wlr_v1 =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 1, b"wlr-v1");
        let mut ext_c =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"ext-c");
        pump(
            &mut display,
            &mut state,
            &mut [&mut sandboxed, &mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c],
        );

        // Sandbox visibility check
        assert!(!sandboxed.log.globals.iter().any(|g| g == "zwlr_data_control_manager_v1"));
        assert!(!sandboxed.log.globals.iter().any(|g| g == "ext_data_control_manager_v1"));
        assert!(reg_a.log.globals.iter().any(|g| g == "zwlr_data_control_manager_v1"));
        assert!(reg_a.log.globals.iter().any(|g| g == "ext_data_control_manager_v1"));

        let sa = reg_a.log.compositor.as_ref().unwrap().create_surface(&reg_a.qh, ());
        let wl_dev_a = reg_a.log.ddm.as_ref().unwrap().get_data_device(
            reg_a.log.seat.as_ref().unwrap(),
            &reg_a.qh,
            (),
        );
        let prim_dev_a = reg_a.log.prim_mgr.as_ref().unwrap().get_device(
            reg_a.log.seat.as_ref().unwrap(),
            &reg_a.qh,
            (),
        );
        let wlr2_dev = wlr_v2.log.wlr_mgr.as_ref().unwrap().get_data_device(
            wlr_v2.log.seat.as_ref().unwrap(),
            &wlr_v2.qh,
            (),
        );
        let wlr1_dev = wlr_v1.log.wlr_mgr.as_ref().unwrap().get_data_device(
            wlr_v1.log.seat.as_ref().unwrap(),
            &wlr_v1.qh,
            (),
        );
        let ext_dev = ext_c.log.ext_mgr.as_ref().unwrap().get_data_device(
            ext_c.log.seat.as_ref().unwrap(),
            &ext_c.qh,
            (),
        );
        pump(
            &mut display,
            &mut state,
            &mut [&mut sandboxed, &mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c],
        );

        let srv_sa: WlSurface = state.data_device_state.data_devices[0]
            .client()
            .unwrap()
            .object_from_protocol_id::<WlSurface>(&display.handle(), sa.id().protocol_id())
            .unwrap();
        state.seat.keyboard.set_focus(Some(srv_sa), next_serial());

        // wlr_v2 sets clipboard and primary
        let wlr_clip = wlr_v2.log.wlr_mgr.as_ref().unwrap().create_data_source(&wlr_v2.qh, ());
        wlr_clip.offer("text/wlr-clip".into());
        wlr2_dev.set_selection(Some(&wlr_clip));
        let wlr_prim = wlr_v2.log.wlr_mgr.as_ref().unwrap().create_data_source(&wlr_v2.qh, ());
        wlr_prim.offer("text/wlr-prim".into());
        wlr2_dev.set_primary_selection(Some(&wlr_prim));
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);

        // wl_data_device & primary_device receive offers and transfer bytes
        let a_clip = reg_a.log.clip_selection.clone().flatten().expect("wl clip");
        assert_eq!(reg_a.log.offer_mimes_wl(&a_clip), vec!["text/wlr-clip"]);
        let (r1, w1) = make_pipe();
        a_clip.receive("text/wlr-clip".into(), w1.as_fd());
        drop(w1);
        let a_prim = reg_a.log.prim_selection.clone().flatten().expect("wl prim");
        assert_eq!(reg_a.log.offer_mimes_prim(&a_prim), vec!["text/wlr-prim"]);
        let (r2, w2) = make_pipe();
        a_prim.receive("text/wlr-prim".into(), w2.as_fd());
        drop(w2);
        // ext receives both & transfers bytes via ExtDataControlOfferV1::Receive
        let e_clip = ext_c.log.ext_selection.clone().flatten().expect("ext clip");
        assert_eq!(ext_c.log.offer_mimes_ext(&e_clip), vec!["text/wlr-clip"]);
        let (re, we) = make_pipe();
        e_clip.receive("text/wlr-clip".into(), we.as_fd());
        drop(we);
        let e_prim = ext_c.log.ext_primary.clone().flatten().expect("ext prim");
        assert_eq!(ext_c.log.offer_mimes_ext(&e_prim), vec!["text/wlr-prim"]);
        // wlr_v2 receives both, wlr_v1 receives clipboard ONLY
        assert!(wlr_v2.log.wlr_primary.clone().flatten().is_some());
        let w1_clip = wlr_v1.log.wlr_selection.clone().flatten().expect("wlr_v1 clip");
        assert_eq!(wlr_v1.log.offer_mimes_wlr(&w1_clip), vec!["text/wlr-clip"]);
        assert_eq!(wlr_v1.log.wlr_primary_events, 0);
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);
        assert_eq!(read_pipe(r1), b"wlr-v2");
        assert_eq!(read_pipe(r2), b"wlr-v2");
        assert_eq!(read_pipe(re), b"wlr-v2");

        // WlrSource::same_source: same source does not cancel; distinct sources compare false
        let wlr_clip_sel = state.data_device_state.clipboard.clone().unwrap();
        let wlr_prim_sel = state.data_device_state.primary.clone().unwrap();
        assert!(wlr_clip_sel.same_source(&wlr_clip_sel));
        assert!(!wlr_clip_sel.same_source(&wlr_prim_sel));
        wlr2_dev.set_selection(Some(&wlr_clip));
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);
        assert_eq!(wlr_v2.log.cancelled_count, 0);

        // Late-binding wlr v2 & ext v1 devices immediately receive existing selections
        let mut wlr_late =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"");
        let mut ext_late =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"");
        pump(&mut display, &mut state, &mut [&mut wlr_late, &mut ext_late]);
        let wlr_late_dev = wlr_late.log.wlr_mgr.as_ref().unwrap().get_data_device(
            wlr_late.log.seat.as_ref().unwrap(),
            &wlr_late.qh,
            (),
        );
        let ext_late_dev = ext_late.log.ext_mgr.as_ref().unwrap().get_data_device(
            ext_late.log.seat.as_ref().unwrap(),
            &ext_late.qh,
            (),
        );
        pump(&mut display, &mut state, &mut [&mut wlr_late, &mut ext_late]);
        assert!(wlr_late.log.wlr_selection.clone().flatten().is_some());
        assert!(wlr_late.log.wlr_primary.clone().flatten().is_some());
        assert!(ext_late.log.ext_selection.clone().flatten().is_some());
        assert!(ext_late.log.ext_primary.clone().flatten().is_some());

        // ext_c replaces both clipboard and primary -> previous wlr_v2 sources cancelled
        let ext_clip = ext_c.log.ext_mgr.as_ref().unwrap().create_data_source(&ext_c.qh, ());
        ext_clip.offer("text/ext-clip".into());
        ext_dev.set_selection(Some(&ext_clip));
        let ext_prim = ext_c.log.ext_mgr.as_ref().unwrap().create_data_source(&ext_c.qh, ());
        ext_prim.offer("text/ext-prim".into());
        ext_dev.set_primary_selection(Some(&ext_prim));
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);
        assert_eq!(wlr_v2.log.cancelled_count, 2);
        let a_clip2 = reg_a.log.clip_selection.clone().flatten().unwrap();
        assert_eq!(reg_a.log.offer_mimes_wl(&a_clip2), vec!["text/ext-clip"]);
        let (r3, w3) = make_pipe();
        a_clip2.receive("text/ext-clip".into(), w3.as_fd());
        drop(w3);
        let w2_prim2 = wlr_v2.log.wlr_primary.clone().flatten().unwrap();
        let (r4, w4) = make_pipe();
        w2_prim2.receive("text/ext-prim".into(), w4.as_fd());
        drop(w4);
        assert_eq!(wlr_v1.log.wlr_primary_events, 0);
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);
        assert_eq!(read_pipe(r3), b"ext-c");
        assert_eq!(read_pipe(r4), b"ext-c");

        // ExtSource::same_source & ExtSource::cancel
        let ext_clip_sel = state.data_device_state.clipboard.clone().unwrap();
        let ext_prim_sel = state.data_device_state.primary.clone().unwrap();
        assert!(ext_clip_sel.same_source(&ext_clip_sel));
        assert!(!ext_clip_sel.same_source(&ext_prim_sel));
        ext_dev.set_selection(Some(&ext_clip));
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);
        assert_eq!(ext_c.log.cancelled_count, 0);
        ext_dev.set_selection(None);
        pump(&mut display, &mut state, &mut [&mut reg_a, &mut wlr_v2, &mut wlr_v1, &mut ext_c]);
        assert_eq!(ext_c.log.cancelled_count, 1);

        // Short-lived client disconnect: retain_alive prunes dead resources from all 4 device lists
        let mut c_dead =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"");
        pump(&mut display, &mut state, &mut [&mut c_dead]);
        let dead_wl = c_dead.log.ddm.as_ref().unwrap().get_data_device(
            c_dead.log.seat.as_ref().unwrap(),
            &c_dead.qh,
            (),
        );
        let dead_prim = c_dead.log.prim_mgr.as_ref().unwrap().get_device(
            c_dead.log.seat.as_ref().unwrap(),
            &c_dead.qh,
            (),
        );
        let dead_wlr = c_dead.log.wlr_mgr.as_ref().unwrap().get_data_device(
            c_dead.log.seat.as_ref().unwrap(),
            &c_dead.qh,
            (),
        );
        let dead_ext = c_dead.log.ext_mgr.as_ref().unwrap().get_data_device(
            c_dead.log.seat.as_ref().unwrap(),
            &c_dead.qh,
            (),
        );
        pump(&mut display, &mut state, &mut [&mut c_dead]);
        drop((dead_wl, dead_prim, dead_wlr, dead_ext, c_dead));
        let _ = display.dispatch_clients(&mut state);
        state.data_device_state.on_keyboard_focus(&display.handle(), None, true);
        assert!(state.data_device_state.data_devices.iter().all(Resource::is_alive));
        assert!(state.data_device_state.primary_devices.iter().all(Resource::is_alive));
        assert!(state.data_device_state.wlr_devices.iter().all(Resource::is_alive));
        assert!(state.data_device_state.ext_devices.iter().all(Resource::is_alive));

        drop((
            sa,
            wl_dev_a,
            prim_dev_a,
            wlr2_dev,
            wlr1_dev,
            ext_dev,
            wlr_clip,
            wlr_prim,
            wlr_late_dev,
            ext_late_dev,
            ext_clip,
            ext_prim,
            a_clip,
            a_prim,
            e_clip,
            e_prim,
            w1_clip,
            a_clip2,
            w2_prim2,
        ));
        drop((sandboxed, reg_a, wlr_v2, wlr_v1, ext_c, wlr_late, ext_late));
        let _ = display.dispatch_clients(&mut state);
    }

    #[test]
    fn dnd_full_lifecycle_cancel_local_only_and_errors() {
        let (mut display, mut state, _tmp) = make_state();
        let mut ca = TestClient::connect(
            &mut display,
            Arc::new(GefachClientState::default()),
            2,
            b"dnd-data",
        );
        let mut cb =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"");
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let sa = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let icon = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let bad_icon = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let sb = cb.log.compositor.as_ref().unwrap().create_surface(&cb.qh, ());
        let da =
            ca.log.ddm.as_ref().unwrap().get_data_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ());
        let db =
            cb.log.ddm.as_ref().unwrap().get_data_device(cb.log.seat.as_ref().unwrap(), &cb.qh, ());
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let client_a_srv = state.data_device_state.data_devices[0].client().unwrap();
        let client_b_srv = state.data_device_state.data_devices[1].client().unwrap();
        let srv_sa: WlSurface =
            client_a_srv.object_from_protocol_id(&display.handle(), sa.id().protocol_id()).unwrap();
        let srv_bad_icon: WlSurface = client_a_srv
            .object_from_protocol_id(&display.handle(), bad_icon.id().protocol_id())
            .unwrap();
        let srv_sb: WlSurface =
            client_b_srv.object_from_protocol_id(&display.handle(), sb.id().protocol_id()).unwrap();

        // 1. Invalid serial ignored
        let src_ign = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        state.seat.pointer.buttons_down = 1;
        state.seat.pointer.grab_serial = Some(77);
        da.start_drag(Some(&src_ign), &sa, None, 99);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(!state.data_device_state.drag_grabbing());

        // 2. Happy-path cross-client DnD
        let src1 = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src1.offer("text/uri-list".into());
        src1.set_actions(CDndAction::Copy | CDndAction::Move);
        let serial1 = next_serial();
        state.seat.pointer.buttons_down = 1;
        state.seat.pointer.grab_serial = Some(serial1);
        da.start_drag(Some(&src1), &sa, Some(&icon), serial1);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(state.data_device_state.drag_grabbing());
        assert!(state.data_device_state.drag_source_handle().is_some());
        assert!(state.data_device_state.drag_icon().is_some());
        let srv_src1: WlDataSource = client_a_srv
            .object_from_protocol_id(&display.handle(), src1.id().protocol_id())
            .unwrap();
        assert!(state.data_device_state.drag_uses(&srv_src1));

        // Enter B at (10, 20)
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((10.0, 20.0)))),
            10,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_enters.len(), 1);
        assert_eq!(cb.log.dnd_enters[0].1, 10.0);
        assert_eq!(cb.log.dnd_enters[0].2, 20.0);
        // Enter calls refresh_action before the destination sets actions.
        // `dropped || !grabbing || !dest_set` must return; `||` → `&&` on the
        // last operator would still send wl_data_source.action here.
        assert!(
            ca.log.source_actions_ev.is_empty(),
            "no source action before dest_actions_set: {:?}",
            ca.log.source_actions_ev
        );
        assert!(
            cb.log.offer_actions.is_empty(),
            "no offer action before dest_actions_set: {:?}",
            cb.log.offer_actions
        );
        let enter_serial = cb.log.dnd_enters[0].0;
        let dnd_offer = cb.log.dnd_enters[0].3.clone().expect("drag offer");
        assert_eq!(cb.log.offer_mimes_wl(&dnd_offer), vec!["text/uri-list"]);
        assert_eq!(cb.log.offer_source_actions, vec![DND_COPY | DND_MOVE]);

        // Second motion on same surface emits motion only (no second enter/leave)
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((30.0, 40.0)))),
            20,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_enters.len(), 1);
        assert_eq!(cb.log.dnd_leaves, 0);
        assert_eq!(cb.log.dnd_motions, vec![(30.0, 40.0)]);

        // refresh_action before dest_actions_set is a no-op (L479:43)
        let pre_dest_acts = ca.log.source_actions_ev.len();
        state.data_device_state.refresh_action(true, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.source_actions_ev.len(), pre_dest_acts);

        // dest_actions &= DND_MASK (not |=): Copy only with Shift must stay Copy, not Move (L643)
        dnd_offer.accept(enter_serial, Some("text/uri-list".into()));
        dnd_offer.set_actions(CDndAction::Copy, CDndAction::Copy);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.refresh_action(false, true);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.source_actions_ev.last().copied(), Some(DND_COPY));

        // Accept + set_actions(preferred=Move)
        dnd_offer.accept(enter_serial, Some("text/uri-list".into()));
        dnd_offer.set_actions(CDndAction::Copy | CDndAction::Move, CDndAction::Move);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(ca.log.targets.contains(&Some("text/uri-list".to_string())));
        assert_eq!(ca.log.source_actions_ev.last().copied(), Some(DND_MOVE));
        assert_eq!(cb.log.offer_actions.last().copied(), Some(DND_MOVE));

        // Unrelated source calling set_actions during active drag must not alter drag action (L1074)
        src_ign.set_actions(CDndAction::Copy);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.source_actions_ev.last().copied(), Some(DND_MOVE));

        // refresh_action with Ctrl forces Copy; repeated call is deduplicated
        let src_act_cnt = ca.log.source_actions_ev.len();
        state.data_device_state.refresh_action(true, false);
        state.data_device_state.refresh_action(true, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.source_actions_ev.len(), src_act_cnt + 1);
        assert_eq!(ca.log.source_actions_ev.last().copied(), Some(DND_COPY));

        // Drop + receive + finish
        state.data_device_state.end_drag_grab(&display.handle(), true, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(!state.data_device_state.drag_grabbing());
        assert!(state.data_device_state.drag_icon().is_none());
        assert_eq!(cb.log.dnd_drops, 1);
        assert_eq!(ca.log.dnd_drop_performed, 1);

        let (r1, w1) = make_pipe();
        dnd_offer.receive("text/uri-list".into(), w1.as_fd());
        drop(w1);
        dnd_offer.finish();
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(read_pipe(r1), b"dnd-data");
        assert_eq!(ca.log.dnd_finished, 1);

        // 3. Starting a new drag while an old dropped drag is unfinished finishes old source
        let src_old = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src_old.offer("text/plain".into());
        src_old.set_actions(CDndAction::Copy);
        let serial_old = next_serial();
        state.seat.pointer.grab_serial = Some(serial_old);
        da.start_drag(Some(&src_old), &sa, None, serial_old);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            30,
            false,
            false,
        );
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.dnd_finished, 1);

        // Stale drag offer from drag 1 must be ignored during drag 2 (L609)
        dnd_offer.accept(1, Some("stale/mime".into()));
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(!ca.log.targets.contains(&Some("stale/mime".to_string())));

        let src_next = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        let serial_next = next_serial();
        state.seat.pointer.grab_serial = Some(serial_next);
        da.start_drag(Some(&src_next), &sa, None, serial_next);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.dnd_finished, 2);

        // 4. cancel_drag mid-grab
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            40,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let leaves_before = cb.log.dnd_leaves;
        let cancel_before = ca.log.cancelled_count;
        state.data_device_state.cancel_drag(&display.handle());
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_leaves, leaves_before + 1);
        assert_eq!(ca.log.cancelled_count, cancel_before + 1);

        // 5. Reject-then-drop cancels drag (no drop event)
        let src_rej = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src_rej.offer("text/plain".into());
        let serial_rej = next_serial();
        state.seat.pointer.grab_serial = Some(serial_rej);
        da.start_drag(Some(&src_rej), &sa, None, serial_rej);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            50,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off_rej = cb.log.dnd_enters.last().unwrap().3.clone().unwrap();
        off_rej.accept(cb.log.dnd_enters.last().unwrap().0, None);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let drops_before = cb.log.dnd_drops;
        let cancel_before = ca.log.cancelled_count;
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_drops, drops_before);
        assert_eq!(ca.log.cancelled_count, cancel_before + 1);

        // 6. offer.destroy() after Drop without finish() cancels source
        let src_dst = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src_dst.offer("text/plain".into());
        src_dst.set_actions(CDndAction::Copy);
        let serial_dst = next_serial();
        state.seat.pointer.grab_serial = Some(serial_dst);
        da.start_drag(Some(&src_dst), &sa, None, serial_dst);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            60,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off_dst = cb.log.dnd_enters.last().unwrap().3.clone().unwrap();
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let cancel_before = ca.log.cancelled_count;
        off_dst.destroy();
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, cancel_before + 1);

        // 7. source.destroy() mid-drag cancels drag & sends leave
        let src_kill = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src_kill.offer("text/plain".into());
        let serial_kill = next_serial();
        state.seat.pointer.grab_serial = Some(serial_kill);
        da.start_drag(Some(&src_kill), &sa, None, serial_kill);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            70,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let leaves_before = cb.log.dnd_leaves;
        src_kill.destroy();
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(!state.data_device_state.drag_grabbing());
        assert_eq!(cb.log.dnd_leaves, leaves_before + 1);

        // 8. Local-only drag (source = None) enters origin client only
        let serial_loc = next_serial();
        state.seat.pointer.grab_serial = Some(serial_loc);
        da.start_drag(None, &sa, None, serial_loc);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let b_enters_before = cb.log.dnd_enters.len();
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            80,
            false,
            false,
        );
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sa, Point::from((8.0, 9.0)))),
            81,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_enters.len(), b_enters_before);
        assert_eq!(ca.log.dnd_enters.len(), 1);
        assert!(ca.log.dnd_enters[0].3.is_none());
        state.data_device_state.cancel_drag(&display.handle());

        // 8b. end_drag_grab action-negotiation matrix (L395)
        // (a) source_actions == 0, dest_actions_set == false -> fallback Copy drop
        let s_a = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        s_a.offer("text/plain".into());
        let ser_a = next_serial();
        state.seat.pointer.grab_serial = Some(ser_a);
        da.start_drag(Some(&s_a), &sa, None, ser_a);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            82,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let drops_b = cb.log.dnd_drops;
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_drops, drops_b + 1);
        state.data_device_state.drag = None;

        // (b) source_actions == 0, dest_actions_set == true -> cancel (no drop)
        let s_b = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        s_b.offer("text/plain".into());
        let ser_b = next_serial();
        state.seat.pointer.grab_serial = Some(ser_b);
        da.start_drag(Some(&s_b), &sa, None, ser_b);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            83,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off_b = cb.log.dnd_enters.last().unwrap().3.clone().unwrap();
        off_b.set_actions(CDndAction::Copy, CDndAction::Copy);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let drops_b = cb.log.dnd_drops;
        let cancel_b = ca.log.cancelled_count;
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_drops, drops_b);
        assert_eq!(ca.log.cancelled_count, cancel_b + 1);

        // (c) source_actions == Copy, dest_actions == Move (disjoint) -> cancel (no drop)
        let s_c = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        s_c.offer("text/plain".into());
        s_c.set_actions(CDndAction::Copy);
        let ser_c = next_serial();
        state.seat.pointer.grab_serial = Some(ser_c);
        da.start_drag(Some(&s_c), &sa, None, ser_c);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((5.0, 5.0)))),
            84,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off_c = cb.log.dnd_enters.last().unwrap().3.clone().unwrap();
        off_c.set_actions(CDndAction::Move, CDndAction::Move);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let drops_b = cb.log.dnd_drops;
        let cancel_b = ca.log.cancelled_count;
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_drops, drops_b);
        assert_eq!(ca.log.cancelled_count, cancel_b + 1);

        // (d) source_actions == Move, dest_actions_set == false -> Drop with Move
        let s_d = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        s_d.offer("text/plain".into());
        s_d.set_actions(CDndAction::Move);
        let ser_d = next_serial();
        state.seat.pointer.grab_serial = Some(ser_d);
        da.start_drag(Some(&s_d), &sa, None, ser_d);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb, Point::from((5.0, 5.0)))),
            85,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let drops_b = cb.log.dnd_drops;
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_drops, drops_b + 1);
        assert_eq!(ca.log.source_actions_ev.last().copied(), Some(DND_MOVE));
        state.data_device_state.drag = None;

        // 9. Drag icon surface with XdgToplevel role posts Error::Role
        if let Some(d) = SurfaceData::of(&srv_bad_icon) {
            d.inner.lock().unwrap().role = SurfaceRole::XdgToplevel;
        }
        let serial_role = next_serial();
        state.seat.pointer.grab_serial = Some(serial_role);
        da.start_drag(None, &sa, Some(&bad_icon), serial_role);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert!(ca.conn.protocol_error().is_some(), "expected Error::Role protocol error");

        drop((
            sa, icon, bad_icon, sb, da, db, src_ign, src1, dnd_offer, src_old, src_next, src_rej,
            off_rej, src_dst, src_kill, s_a, s_b, off_b, s_c, off_c, s_d,
        ));
        drop((ca, cb));
        let _ = display.dispatch_clients(&mut state);
    }

    #[test]
    fn dnd_v2_skips_v3_only_events() {
        let (mut display, mut state, _tmp) = make_state();
        let mut ca = TestClient::connect_with_ddm(
            &mut display,
            Arc::new(GefachClientState::default()),
            2,
            2,
            b"v2",
        );
        let mut cb = TestClient::connect_with_ddm(
            &mut display,
            Arc::new(GefachClientState::default()),
            2,
            2,
            b"",
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let sa = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let sb = cb.log.compositor.as_ref().unwrap().create_surface(&cb.qh, ());
        let da =
            ca.log.ddm.as_ref().unwrap().get_data_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ());
        let db =
            cb.log.ddm.as_ref().unwrap().get_data_device(cb.log.seat.as_ref().unwrap(), &cb.qh, ());
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);

        let client_b_srv = state.data_device_state.data_devices[1].client().unwrap();
        let srv_sb: WlSurface =
            client_b_srv.object_from_protocol_id(&display.handle(), sb.id().protocol_id()).unwrap();

        // Drag 1: drop + finish on v2 -> no dnd_drop_performed, action, or dnd_finished
        let s1 = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        s1.offer("text/plain".into());
        let ser1 = next_serial();
        state.seat.pointer.buttons_down = 1;
        state.seat.pointer.grab_serial = Some(ser1);
        da.start_drag(Some(&s1), &sa, None, ser1);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((1.0, 2.0)))),
            1,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off1 = cb.log.dnd_enters.last().unwrap().3.clone().unwrap();
        let srv_off1: WlDataOffer = client_b_srv
            .object_from_protocol_id(&display.handle(), off1.id().protocol_id())
            .unwrap();
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(cb.log.dnd_drops, 1);
        assert_eq!(ca.log.dnd_drop_performed, 0);
        assert!(ca.log.source_actions_ev.is_empty());
        assert!(cb.log.offer_actions.is_empty());
        assert!(state.data_device_state.on_drag_finish(&srv_off1));
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.dnd_finished, 0);

        // Drag 2 dropped, then Drag 3 started while dropped -> no dnd_finished on v2
        let s2 = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        let ser2 = next_serial();
        state.seat.pointer.grab_serial = Some(ser2);
        da.start_drag(Some(&s2), &sa, None, ser2);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb.clone(), Point::from((1.0, 2.0)))),
            2,
            false,
            false,
        );
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        let s3 = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        let ser3 = next_serial();
        state.seat.pointer.grab_serial = Some(ser3);
        da.start_drag(Some(&s3), &sa, None, ser3);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.dnd_finished, 0);

        // Cancel drag 3 mid-grab -> no cancelled on v2
        state.data_device_state.cancel_drag(&display.handle());
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, 0);

        // Drag 4 dropped then offer destroyed -> no cancelled on v2
        let s4 = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        s4.offer("text/plain".into());
        let ser4 = next_serial();
        state.seat.pointer.grab_serial = Some(ser4);
        da.start_drag(Some(&s4), &sa, None, ser4);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        state.data_device_state.drag_motion(
            &display.handle(),
            Some((srv_sb, Point::from((1.0, 2.0)))),
            3,
            false,
            false,
        );
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        let off4 = cb.log.dnd_enters.last().unwrap().3.clone().unwrap();
        state.data_device_state.end_drag_grab(&display.handle(), false, false);
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        off4.destroy();
        pump(&mut display, &mut state, &mut [&mut ca, &mut cb]);
        assert_eq!(ca.log.cancelled_count, 0);

        drop((sa, sb, da, db, s1, off1, s2, s3, s4));
        drop((ca, cb));
        let _ = display.dispatch_clients(&mut state);
    }

    #[test]
    fn refresh_action_skips_a_dropped_drag_even_if_grabbing_stays_set() {
        let (mut display, mut state, _tmp) = make_state();
        let mut ca =
            TestClient::connect(&mut display, Arc::new(GefachClientState::default()), 2, b"");
        pump(&mut display, &mut state, &mut [&mut ca]);

        let sa = ca.log.compositor.as_ref().unwrap().create_surface(&ca.qh, ());
        let src = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        src.offer("text/plain".into());
        src.set_actions(CDndAction::Copy | CDndAction::Move);
        let da =
            ca.log.ddm.as_ref().unwrap().get_data_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ());
        pump(&mut display, &mut state, &mut [&mut ca]);

        let srv = state.data_device_state.data_devices[0].client().unwrap();
        let origin: WlSurface =
            srv.object_from_protocol_id(&display.handle(), sa.id().protocol_id()).unwrap();
        let source: WlDataSource =
            srv.object_from_protocol_id(&display.handle(), src.id().protocol_id()).unwrap();

        // `dropped || !grabbing || !dest` returns here.
        // Replacing the first `||` with `&&` keeps going and emits `action`,
        // because `(dropped && !grabbing)` is false while grabbing is still set.
        state.data_device_state.drag = Some(Drag {
            source: Some(source),
            icon: None,
            origin,
            local_only: false,
            source_actions: DND_COPY | DND_MOVE,
            dest_actions: DND_COPY | DND_MOVE,
            dest_actions_set: true,
            preferred: DND_MOVE,
            chosen: DND_NONE,
            action_sent: false,
            focus: None,
            grabbing: true,
            dropped: true,
        });
        state.data_device_state.refresh_action(false, false);
        pump(&mut display, &mut state, &mut [&mut ca]);
        assert!(
            ca.log.source_actions_ev.is_empty(),
            "dropped drag must not send action, got {:?}",
            ca.log.source_actions_ev
        );

        drop((sa, src, da));
        drop(ca);
        let _ = display.dispatch_clients(&mut state);
    }

    #[test]
    fn selection_send_and_cancel_report_whether_the_source_is_alive() {
        let (mut display, mut state, _tmp) = make_state();
        let mut ca = TestClient::connect(
            &mut display,
            Arc::new(GefachClientState::default()),
            2,
            b"payload",
        );
        pump(&mut display, &mut state, &mut [&mut ca]);

        let wl_src = ca.log.ddm.as_ref().unwrap().create_data_source(&ca.qh, ());
        let prim_src = ca.log.prim_mgr.as_ref().unwrap().create_source(&ca.qh, ());
        let wlr_src = ca.log.wlr_mgr.as_ref().unwrap().create_data_source(&ca.qh, ());
        let ext_src = ca.log.ext_mgr.as_ref().unwrap().create_data_source(&ca.qh, ());
        let _devs = (
            ca.log.ddm.as_ref().unwrap().get_data_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ()),
            ca.log.prim_mgr.as_ref().unwrap().get_device(ca.log.seat.as_ref().unwrap(), &ca.qh, ()),
            ca.log.wlr_mgr.as_ref().unwrap().get_data_device(
                ca.log.seat.as_ref().unwrap(),
                &ca.qh,
                (),
            ),
            ca.log.ext_mgr.as_ref().unwrap().get_data_device(
                ca.log.seat.as_ref().unwrap(),
                &ca.qh,
                (),
            ),
        );
        pump(&mut display, &mut state, &mut [&mut ca]);

        let srv = state.data_device_state.data_devices[0].client().unwrap();
        let dh = display.handle();
        let wl: WlDataSource = srv.object_from_protocol_id(&dh, wl_src.id().protocol_id()).unwrap();
        let prim: ZwpPrimarySelectionSourceV1 =
            srv.object_from_protocol_id(&dh, prim_src.id().protocol_id()).unwrap();
        let wlr: ZwlrDataControlSourceV1 =
            srv.object_from_protocol_id(&dh, wlr_src.id().protocol_id()).unwrap();
        let ext: ExtDataControlSourceV1 =
            srv.object_from_protocol_id(&dh, ext_src.id().protocol_id()).unwrap();
        let mimes = || Arc::new(Mutex::new(vec!["text/plain".into()]));
        let selections = [
            ActiveSelection::DataSource(wl, mimes()),
            ActiveSelection::PrimarySource(prim, mimes()),
            ActiveSelection::WlrSource(wlr, mimes()),
            ActiveSelection::ExtSource(ext, mimes()),
        ];

        for sel in &selections {
            let (_r, w) = make_pipe();
            assert!(sel.send("text/plain".into(), w));
            assert!(sel.cancel());
        }
        pump(&mut display, &mut state, &mut [&mut ca]);
        assert_eq!(ca.log.send_mimes.len(), 4);
        assert_eq!(ca.log.cancelled_count, 4);

        wl_src.destroy();
        prim_src.destroy();
        wlr_src.destroy();
        ext_src.destroy();
        pump(&mut display, &mut state, &mut [&mut ca]);
        for sel in &selections {
            let (_r, w) = make_pipe();
            assert!(!sel.send("text/plain".into(), w));
            assert!(!sel.cancel());
        }
        pump(&mut display, &mut state, &mut [&mut ca]);
        assert_eq!(ca.log.send_mimes.len(), 4);
        assert_eq!(ca.log.cancelled_count, 4);
        assert!(ca.conn.protocol_error().is_none());

        drop(_devs);
        drop((wl_src, prim_src, wlr_src, ext_src, selections, ca));
        let _ = display.dispatch_clients(&mut state);
    }
}
