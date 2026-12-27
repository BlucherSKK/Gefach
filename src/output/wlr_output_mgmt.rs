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
//! Implementation of `zwlr_output_manager_v1` and `zwlr_output_power_manager_v1`
//! so `wlr-randr` and similar tools can inspect and live-reconfigure outputs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::types::Transform;
use crate::wayland::output::OutputHandle;
use wayland_protocols_wlr::output_management::v1::server::{
    zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};
use wayland_protocols_wlr::output_power_management::v1::server::{
    zwlr_output_power_manager_v1::{self, ZwlrOutputPowerManagerV1},
    zwlr_output_power_v1::{self, Mode as PowerMode, ZwlrOutputPowerV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_output::{Transform as WlTransform, WlOutput};
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::output::OutputModeInfo;
use crate::state::GefachState;

#[derive(Debug, Clone)]
pub struct PendingHeadConfig {
    pub output_name: String,
    pub enabled: bool,
    pub mode: Option<OutputModeInfo>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct WlrOutputConfigData {
    pub serial: u32,
    pub heads: Vec<Arc<Mutex<PendingHeadConfig>>>,
    pub finalized: bool,
}

#[derive(Debug, Clone)]
pub struct WlrOutputHeadData {
    pub output_name: String,
}

#[derive(Debug, Clone)]
pub struct WlrOutputModeData {
    pub output_name: String,
    pub mode: OutputModeInfo,
}

#[derive(Debug, Clone)]
pub struct WlrOutputConfigHeadData {
    pub config: Arc<Mutex<PendingHeadConfig>>,
}

#[derive(Debug, Clone)]
pub struct WlrOutputPowerData {
    pub output_name: String,
}

pub struct OutputManagementState {
    _manager_global: GlobalId,
    _power_global: GlobalId,
    pub serial: u32,
    pub managers: Vec<ManagerInstance>,
    pub power_objects: Vec<(ZwlrOutputPowerV1, String)>,
}

pub struct ManagerInstance {
    pub manager: ZwlrOutputManagerV1,
    pub heads: HashMap<String, (ZwlrOutputHeadV1, Vec<(OutputModeInfo, ZwlrOutputModeV1)>)>,
}

impl OutputManagementState {
    pub fn new(display: &DisplayHandle) -> Self {
        let manager_global = display.create_global::<GefachState, ZwlrOutputManagerV1, ()>(4, ());
        let power_global =
            display.create_global::<GefachState, ZwlrOutputPowerManagerV1, ()>(1, ());
        Self {
            _manager_global: manager_global,
            _power_global: power_global,
            serial: 1,
            managers: Vec::new(),
            power_objects: Vec::new(),
        }
    }
}

pub fn to_wl_transform(t: Transform) -> WlTransform {
    match t {
        Transform::Normal => WlTransform::Normal,
        Transform::_90 => WlTransform::_90,
        Transform::_180 => WlTransform::_180,
        Transform::_270 => WlTransform::_270,
        Transform::Flipped => WlTransform::Flipped,
        Transform::Flipped90 => WlTransform::Flipped90,
        Transform::Flipped180 => WlTransform::Flipped180,
        Transform::Flipped270 => WlTransform::Flipped270,
    }
}

pub fn from_wl_transform(t: WlTransform) -> Transform {
    match t {
        WlTransform::Normal => Transform::Normal,
        WlTransform::_90 => Transform::_90,
        WlTransform::_180 => Transform::_180,
        WlTransform::_270 => Transform::_270,
        WlTransform::Flipped => Transform::Flipped,
        WlTransform::Flipped90 => Transform::Flipped90,
        WlTransform::Flipped180 => Transform::Flipped180,
        WlTransform::Flipped270 => Transform::Flipped270,
        _ => Transform::Normal,
    }
}

/// Broadcast current output topology to all connected `zwlr_output_manager_v1` clients.
pub fn notify_output_managers(state: &mut GefachState) {
    state.output_mgmt.serial = state.output_mgmt.serial.wrapping_add(1).max(1);
    let serial = state.output_mgmt.serial;

    let snapshots: Vec<_> = state
        .outputs
        .iter()
        .map(|o| {
            (
                o.name.clone(),
                o.description.clone(),
                o.physical_size,
                o.enabled,
                o.position,
                o.transform,
                o.scale,
                o.current_mode,
                o.available_modes.clone(),
            )
        })
        .collect();

    state.output_mgmt.managers.retain(|inst| inst.manager.is_alive());

    let manager_handles: Vec<ZwlrOutputManagerV1> =
        state.output_mgmt.managers.iter().map(|m| m.manager.clone()).collect();

    for manager in manager_handles {
        let Some(client) = manager.client() else {
            continue;
        };
        let mut heads_map =
            match state.output_mgmt.managers.iter_mut().find(|m| m.manager == manager) {
                Some(inst) => std::mem::take(&mut inst.heads),
                None => continue,
            };

        heads_map.retain(|name, (head, modes)| {
            let exists = snapshots.iter().any(|s| &s.0 == name);
            if !exists {
                for (_, m) in modes.iter() {
                    m.finished();
                }
                head.finished();
            }
            exists
        });

        for (name, desc, phys, enabled, pos, transform, scale, current_mode, avail_modes) in
            &snapshots
        {
            let entry = heads_map.entry(name.clone()).or_insert_with(|| {
                let head = client
                    .create_resource::<ZwlrOutputHeadV1, _, GefachState>(
                        &state.display_handle,
                        manager.version(),
                        WlrOutputHeadData {
                            output_name: name.clone(),
                        },
                    )
                    .expect("create zwlr_output_head_v1");
                manager.head(&head);
                head.name(name.clone());
                head.description(desc.clone());
                head.physical_size(phys.0, phys.1);
                if head.version() >= 2 {
                    head.make("gefach".to_string());
                    head.model(name.clone());
                }

                let mut mode_objs = Vec::new();
                for mode_info in avail_modes {
                    let mode_obj = client
                        .create_resource::<ZwlrOutputModeV1, _, GefachState>(
                            &state.display_handle,
                            manager.version(),
                            WlrOutputModeData {
                                output_name: name.clone(),
                                mode: *mode_info,
                            },
                        )
                        .expect("create zwlr_output_mode_v1");
                    head.mode(&mode_obj);
                    mode_obj.size(mode_info.width, mode_info.height);
                    mode_obj.refresh(mode_info.refresh_mhz);
                    if mode_info.preferred {
                        mode_obj.preferred();
                    }
                    mode_objs.push((*mode_info, mode_obj));
                }
                (head, mode_objs)
            });

            let (head, mode_objs) = entry;
            head.enabled(if *enabled {
                1
            } else {
                0
            });
            if *enabled {
                if let Some(cm) = current_mode {
                    if let Some((_, mode_obj)) = mode_objs.iter().find(|(mi, _)| {
                        mi.width == cm.width
                            && mi.height == cm.height
                            && (mi.refresh_mhz - cm.refresh_mhz).abs() <= 500
                    }) {
                        head.current_mode(mode_obj);
                    }
                }
                head.position(pos.x, pos.y);
                head.transform(to_wl_transform(*transform));
                head.scale(*scale);
            }
        }

        if let Some(inst) = state.output_mgmt.managers.iter_mut().find(|m| m.manager == manager) {
            inst.heads = heads_map;
        }
        manager.done(serial);
    }
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for GefachState {
    fn bind(
        state: &mut Self,
        handle: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        let mut heads_map = HashMap::new();
        let serial = state.output_mgmt.serial;

        for out in &state.outputs {
            let head = client
                .create_resource::<ZwlrOutputHeadV1, _, GefachState>(
                    handle,
                    manager.version(),
                    WlrOutputHeadData {
                        output_name: out.name.clone(),
                    },
                )
                .expect("create head on bind");
            manager.head(&head);
            head.name(out.name.clone());
            head.description(out.description.clone());
            head.physical_size(out.physical_size.0, out.physical_size.1);
            if head.version() >= 2 {
                head.make("gefach".to_string());
                head.model(out.name.clone());
            }

            let mut mode_objs = Vec::new();
            for mode_info in &out.available_modes {
                let mode_obj = client
                    .create_resource::<ZwlrOutputModeV1, _, GefachState>(
                        handle,
                        manager.version(),
                        WlrOutputModeData {
                            output_name: out.name.clone(),
                            mode: *mode_info,
                        },
                    )
                    .expect("create mode on bind");
                head.mode(&mode_obj);
                mode_obj.size(mode_info.width, mode_info.height);
                mode_obj.refresh(mode_info.refresh_mhz);
                if mode_info.preferred {
                    mode_obj.preferred();
                }
                mode_objs.push((*mode_info, mode_obj));
            }

            head.enabled(if out.enabled {
                1
            } else {
                0
            });
            if out.enabled {
                if let Some(cm) = out.current_mode {
                    if let Some((_, mode_obj)) = mode_objs.iter().find(|(mi, _)| {
                        mi.width == cm.width
                            && mi.height == cm.height
                            && (mi.refresh_mhz - cm.refresh_mhz).abs() <= 500
                    }) {
                        head.current_mode(mode_obj);
                    }
                }
                head.position(out.position.x, out.position.y);
                head.transform(to_wl_transform(out.transform));
                head.scale(out.scale);
            }

            heads_map.insert(out.name.clone(), (head, mode_objs));
        }

        state.output_mgmt.managers.push(ManagerInstance {
            manager: manager.clone(),
            heads: heads_map,
        });
        manager.done(serial);
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration {
                id,
                serial,
            } => {
                data_init.init(
                    id,
                    Mutex::new(WlrOutputConfigData {
                        serial,
                        heads: Vec::new(),
                        finalized: false,
                    }),
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                state.output_mgmt.managers.retain(|inst| inst.manager != *resource);
                resource.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputHeadV1, WlrOutputHeadData> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwlrOutputHeadV1,
        _request: zwlr_output_head_v1::Request,
        _data: &WlrOutputHeadData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputModeV1, WlrOutputModeData> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _data: &WlrOutputModeData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, Mutex<WlrOutputConfigData>> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &Mutex<WlrOutputConfigData>,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_configuration_v1::Request::EnableHead {
                id,
                head,
            } => {
                let output_name = head
                    .data::<WlrOutputHeadData>()
                    .map(|d| d.output_name.clone())
                    .unwrap_or_default();
                let entry = Arc::new(Mutex::new(PendingHeadConfig {
                    output_name,
                    enabled: true,
                    mode: None,
                    position: None,
                    transform: None,
                    scale: None,
                }));
                if let Ok(mut g) = data.lock() {
                    g.heads.push(Arc::clone(&entry));
                }
                data_init.init(
                    id,
                    WlrOutputConfigHeadData {
                        config: entry,
                    },
                );
            }
            zwlr_output_configuration_v1::Request::DisableHead {
                head,
            } => {
                if let Some(hd) = head.data::<WlrOutputHeadData>() {
                    if let Ok(mut g) = data.lock() {
                        g.heads.push(Arc::new(Mutex::new(PendingHeadConfig {
                            output_name: hd.output_name.clone(),
                            enabled: false,
                            mode: None,
                            position: None,
                            transform: None,
                            scale: None,
                        })));
                    }
                }
            }
            zwlr_output_configuration_v1::Request::Apply => {
                let (serial, raw_heads) = match data.lock() {
                    Ok(mut g) => {
                        g.finalized = true;
                        (g.serial, std::mem::take(&mut g.heads))
                    }
                    Err(_) => {
                        resource.failed();
                        return;
                    }
                };
                if serial != state.output_mgmt.serial {
                    resource.cancelled();
                    return;
                }
                let heads: Vec<PendingHeadConfig> = raw_heads
                    .into_iter()
                    .filter_map(|arc| arc.lock().ok().map(|c| c.clone()))
                    .collect();
                if state.apply_output_configuration(heads) {
                    resource.succeeded();
                } else {
                    resource.failed();
                }
            }
            zwlr_output_configuration_v1::Request::Test => {
                let serial = data.lock().map(|g| g.serial).unwrap_or(0);
                if serial != state.output_mgmt.serial {
                    resource.cancelled();
                } else {
                    resource.succeeded();
                }
            }
            zwlr_output_configuration_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, WlrOutputConfigHeadData> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        data: &WlrOutputConfigHeadData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let Ok(mut cfg) = data.config.lock() else {
            return;
        };
        match request {
            zwlr_output_configuration_head_v1::Request::SetMode {
                mode,
            } => {
                if let Some(md) = mode.data::<WlrOutputModeData>() {
                    cfg.mode = Some(md.mode);
                }
            }
            zwlr_output_configuration_head_v1::Request::SetCustomMode {
                width,
                height,
                refresh,
            } => {
                cfg.mode = Some(OutputModeInfo {
                    width,
                    height,
                    refresh_mhz: if refresh > 0 {
                        refresh
                    } else {
                        60_000
                    },
                    preferred: false,
                });
            }
            zwlr_output_configuration_head_v1::Request::SetPosition {
                x,
                y,
            } => {
                cfg.position = Some((x, y));
            }
            zwlr_output_configuration_head_v1::Request::SetTransform {
                transform,
            } => {
                if let WEnum::Value(tr) = transform {
                    cfg.transform = Some(from_wl_transform(tr));
                }
            }
            zwlr_output_configuration_head_v1::Request::SetScale {
                scale,
            } => {
                if scale > 0.1 {
                    cfg.scale = Some(scale);
                }
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<ZwlrOutputPowerManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputPowerManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrOutputPowerManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwlrOutputPowerManagerV1,
        request: zwlr_output_power_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_power_manager_v1::Request::GetOutputPower {
                id,
                output,
            } => {
                let name =
                    OutputHandle::from_resource(&output).map(|o| o.name()).unwrap_or_default();
                let power_on = state
                    .outputs
                    .iter()
                    .find(|o| o.name == name)
                    .map(|o| o.power_on)
                    .unwrap_or(true);
                let obj = data_init.init(
                    id,
                    WlrOutputPowerData {
                        output_name: name.clone(),
                    },
                );
                obj.mode(if power_on {
                    PowerMode::On
                } else {
                    PowerMode::Off
                });
                state.output_mgmt.power_objects.push((obj, name));
            }
            zwlr_output_power_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, WlrOutputPowerData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwlrOutputPowerV1,
        request: zwlr_output_power_v1::Request,
        data: &WlrOutputPowerData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_power_v1::Request::SetMode {
                mode,
            } => {
                let on = matches!(mode, WEnum::Value(PowerMode::On));
                if let Some(out) = state.outputs.iter_mut().find(|o| o.name == data.output_name) {
                    out.power_on = on;
                    resource.mode(if on {
                        PowerMode::On
                    } else {
                        PowerMode::Off
                    });
                } else {
                    resource.failed();
                }
            }
            zwlr_output_power_v1::Request::Destroy => {
                state.output_mgmt.power_objects.retain(|(obj, _)| obj != resource);
            }
            _ => {}
        }
    }
}

#[allow(dead_code)]
fn _keep_wl_output(_: WlOutput) {}
