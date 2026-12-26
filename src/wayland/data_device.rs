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

use std::os::unix::io::AsFd;
use std::sync::{Arc, Mutex};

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
use wayland_server::protocol::wl_data_device_manager::{self, WlDataDeviceManager};
use wayland_server::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_server::protocol::wl_data_source::{self, WlDataSource};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::GefachState;

#[derive(Debug, Clone, Default)]
pub struct SourceMimes {
    pub mimes: Arc<Mutex<Vec<String>>>,
}

#[derive(Debug, Clone)]
pub enum ActiveSelection {
    DataSource(WlDataSource, Arc<Mutex<Vec<String>>>),
    WlrSource(ZwlrDataControlSourceV1, Arc<Mutex<Vec<String>>>),
    ExtSource(ExtDataControlSourceV1, Arc<Mutex<Vec<String>>>),
    PrimarySource(ZwpPrimarySelectionSourceV1, Arc<Mutex<Vec<String>>>),
}

impl ActiveSelection {
    fn mime_types(&self) -> Vec<String> {
        let m = match self {
            Self::DataSource(_, m)
            | Self::WlrSource(_, m)
            | Self::ExtSource(_, m)
            | Self::PrimarySource(_, m) => m,
        };
        m.lock().unwrap().clone()
    }

    fn send(&self, mime: String, fd: std::os::unix::io::OwnedFd) {
        match self {
            Self::DataSource(s, _) if s.is_alive() => {
                s.target(Some(mime.clone()));
                s.send(mime, fd.as_fd());
            }
            Self::WlrSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::ExtSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::PrimarySource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            _ => {}
        }
    }

    fn cancel(&self) {
        match self {
            Self::DataSource(s, _) if s.is_alive() => s.cancelled(),
            Self::WlrSource(s, _) if s.is_alive() => s.cancelled(),
            Self::ExtSource(s, _) if s.is_alive() => s.cancelled(),
            Self::PrimarySource(s, _) if s.is_alive() => s.cancelled(),
            _ => {}
        }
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

pub struct DataDeviceState {
    _ddm_global: GlobalId,
    _primary_global: GlobalId,
    _wlr_dc_global: GlobalId,
    _ext_dc_global: GlobalId,
    pub clipboard: Option<ActiveSelection>,
    pub primary: Option<ActiveSelection>,
    pub data_devices: Vec<WlDataDevice>,
    pub primary_devices: Vec<ZwpPrimarySelectionDeviceV1>,
    pub wlr_devices: Vec<ZwlrDataControlDeviceV1>,
    pub ext_devices: Vec<ExtDataControlDeviceV1>,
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
            clipboard: None,
            primary: None,
            data_devices: Vec::new(),
            primary_devices: Vec::new(),
            wlr_devices: Vec::new(),
            ext_devices: Vec::new(),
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
    let Ok(offer) = client.create_resource::<WlDataOffer, Option<ActiveSelection>, GefachState>(
        dh,
        dev.version(),
        Some(sel.clone()),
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
        _state: &mut Self,
        _client: &Client,
        _resource: &WlDataSource,
        request: wl_data_source::Request,
        data: &SourceMimes,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_data_source::Request::Offer {
            mime_type,
        } = request
        {
            data.mimes.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<WlDataDevice, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &WlDataDevice,
        request: wl_data_device::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_data_device::Request::SetSelection {
            source,
            ..
        } = request
        {
            let next = source.map(|s| {
                let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                ActiveSelection::DataSource(s, m)
            });
            let focus = keyboard_focus_client(state);
            let dh = state.display_handle.clone();
            state.data_device_state.set_clipboard(&dh, next, focus.as_ref());
        }
    }
}

fn keyboard_focus_client(state: &GefachState) -> Option<Client> {
    state.seat.keyboard.focused_surface().and_then(|surface| surface.client())
}

impl Dispatch<WlDataOffer, Option<ActiveSelection>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlDataOffer,
        request: wl_data_offer::Request,
        data: &Option<ActiveSelection>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_data_offer::Request::Receive {
                mime_type,
                fd,
            } => {
                if let Some(sel) = data {
                    sel.send(mime_type, fd);
                }
            }
            wl_data_offer::Request::Accept {
                mime_type,
                ..
            } => {
                if let Some(ActiveSelection::DataSource(src, _)) = data {
                    if src.is_alive() {
                        src.target(mime_type);
                    }
                }
            }
            _ => {}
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
