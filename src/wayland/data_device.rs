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
const DND_MASK: u32 = DND_COPY | DND_MOVE | DND_ASK;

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

    pub(crate) fn send(&self, mime: String, fd: std::os::unix::io::OwnedFd) {
        match self {
            Self::DataSource(s, _) if s.is_alive() => {
                s.target(Some(mime.clone()));
                s.send(mime, fd.as_fd());
            }
            Self::WlrSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::ExtSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::PrimarySource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::X11 {
                bridge,
                primary,
                ..
            } => bridge.transfer(*primary, mime, fd),
            _ => {}
        }
    }

    fn cancel(&self) {
        match self {
            Self::DataSource(s, _) if s.is_alive() => s.cancelled(),
            Self::WlrSource(s, _) if s.is_alive() => s.cancelled(),
            Self::ExtSource(s, _) if s.is_alive() => s.cancelled(),
            Self::PrimarySource(s, _) if s.is_alive() => s.cancelled(),
            Self::X11 {
                ..
            } => {}
            _ => {}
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
    use super::{DND_ASK, DND_COPY, DND_MOVE, choose_dnd_action};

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
    }
}
