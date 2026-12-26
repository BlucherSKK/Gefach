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
            Self::DataSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::WlrSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::ExtSource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            Self::PrimarySource(s, _) if s.is_alive() => s.send(mime, fd.as_fd()),
            _ => {}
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
            state.data_device_state.clipboard = source.map(|s| {
                let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                ActiveSelection::DataSource(s, m)
            });
        }
    }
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
        if let wl_data_offer::Request::Receive {
            mime_type,
            fd,
        } = request
        {
            if let Some(sel) = data {
                let _ = sel.mime_types();
                sel.send(mime_type, fd);
            }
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
            state.data_device_state.primary = source.map(|s| {
                let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                ActiveSelection::PrimarySource(s, m)
            });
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
                state.data_device_state.clipboard = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::WlrSource(s, m)
                });
            }
            zwlr_data_control_device_v1::Request::SetPrimarySelection {
                source,
            } => {
                state.data_device_state.primary = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::WlrSource(s, m)
                });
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
                state.data_device_state.clipboard = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::ExtSource(s, m)
                });
            }
            ext_data_control_device_v1::Request::SetPrimarySelection {
                source,
            } => {
                state.data_device_state.primary = source.map(|s| {
                    let m = s.data::<SourceMimes>().map(|d| d.mimes.clone()).unwrap_or_default();
                    ActiveSelection::ExtSource(s, m)
                });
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
