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
//! Direct `zwp_linux_dmabuf_v1` implementation for zero-copy GPU client buffers.

use std::io::{Seek, SeekFrom, Write};
use std::os::unix::io::{AsFd, AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

use wayland_protocols::wp::linux_dmabuf::zv1::server::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::GefachState;
use crate::wayland::shm::BufferData;

#[derive(Debug)]
pub struct DmabufPlane {
    pub fd: OwnedFd,
    pub plane_idx: u32,
    pub offset: u32,
    pub stride: u32,
    pub modifier: u64,
}

impl DmabufPlane {
    pub fn raw_fd(&self) -> i32 {
        self.fd.as_raw_fd()
    }
}

#[derive(Debug)]
pub struct DmabufData {
    pub width: i32,
    pub height: i32,
    pub format: u32,
    pub flags: u32,
    pub planes: Vec<DmabufPlane>,
}

#[derive(Debug, Default)]
pub struct DmabufParamsState {
    pub planes: Vec<DmabufPlane>,
    pub used: bool,
}

#[derive(Debug, Clone)]
pub struct DmabufFormatEntry {
    pub format: u32,
    pub modifier: u64,
}

/// Pack `DmabufFormatEntry` values into the `zwp_linux_dmabuf_feedback_v1` format table
/// (16 bytes per entry: `u32 format`, `u32 pad = 0`, `u64 modifier`) and `u16` tranche indices.
pub fn build_feedback_format_table(formats: &[DmabufFormatEntry]) -> (Vec<u8>, Vec<u8>) {
    let count = formats.len().min(u16::MAX as usize);
    let mut table = Vec::with_capacity(count * 16);
    let mut indices = Vec::with_capacity(count * 2);
    for (i, entry) in formats.iter().take(count).enumerate() {
        table.extend_from_slice(&entry.format.to_ne_bytes());
        table.extend_from_slice(&0u32.to_ne_bytes());
        table.extend_from_slice(&entry.modifier.to_ne_bytes());
        indices.extend_from_slice(&(i as u16).to_ne_bytes());
    }
    (table, indices)
}

pub struct DmabufState {
    _global: GlobalId,
    pub formats: Vec<DmabufFormatEntry>,
    pub main_device: u64,
}

impl DmabufState {
    pub fn new(display: &DisplayHandle, formats: Vec<DmabufFormatEntry>, main_device: u64) -> Self {
        // Advertise v4 (dmabuf feedback with main_device + format_table) when we have a real
        // DRM device ID so xdg-desktop-portal-wlr 0.8.4+ initializes GBM instead of crashing.
        let version = if main_device != 0 {
            4
        } else {
            3
        };
        let global = display.create_global::<GefachState, ZwpLinuxDmabufV1, ()>(version, ());
        Self {
            _global: global,
            formats,
            main_device,
        }
    }

    pub fn send_feedback(&self, fb: &ZwpLinuxDmabufFeedbackV1) {
        if self.main_device == 0 {
            fb.done();
            return;
        }
        let (table, indices) = build_feedback_format_table(&self.formats);
        if !table.is_empty() {
            if let Ok(mut file) = tempfile::tempfile() {
                if file.write_all(&table).is_ok()
                    && file.flush().is_ok()
                    && file.seek(SeekFrom::Start(0)).is_ok()
                {
                    fb.format_table(file.as_fd(), table.len() as u32);
                }
            }
        }
        let dev_bytes = self.main_device.to_ne_bytes().to_vec();
        fb.main_device(dev_bytes.clone());
        if !indices.is_empty() {
            fb.tranche_target_device(dev_bytes);
            fb.tranche_flags(zwp_linux_dmabuf_feedback_v1::TrancheFlags::empty());
            fb.tranche_formats(indices);
            fb.tranche_done();
        }
        fb.done();
    }
}

impl GlobalDispatch<ZwpLinuxDmabufV1, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpLinuxDmabufV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let dmabuf = data_init.init(resource, ());
        if dmabuf.version() < 4 {
            if let Some(ref ds) = state.dmabuf_state {
                let mut seen_formats = Vec::new();
                for entry in &ds.formats {
                    if !seen_formats.contains(&entry.format) {
                        dmabuf.format(entry.format);
                        seen_formats.push(entry.format);
                    }
                    if dmabuf.version() >= 3 {
                        let mod_hi = (entry.modifier >> 32) as u32;
                        let mod_lo = (entry.modifier & 0xffff_ffff) as u32;
                        dmabuf.modifier(entry.format, mod_hi, mod_lo);
                    }
                }
            }
        }
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwpLinuxDmabufV1,
        request: zwp_linux_dmabuf_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_linux_dmabuf_v1::Request::CreateParams {
                params_id,
            } => {
                data_init.init(params_id, Arc::new(Mutex::new(DmabufParamsState::default())));
            }
            zwp_linux_dmabuf_v1::Request::GetDefaultFeedback {
                id,
            } => {
                let fb = data_init.init(id, ());
                if let Some(ref ds) = state.dmabuf_state {
                    ds.send_feedback(&fb);
                } else {
                    fb.done();
                }
            }
            zwp_linux_dmabuf_v1::Request::GetSurfaceFeedback {
                id,
                ..
            } => {
                let fb = data_init.init(id, ());
                if let Some(ref ds) = state.dmabuf_state {
                    ds.send_feedback(&fb);
                } else {
                    fb.done();
                }
            }
            zwp_linux_dmabuf_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwpLinuxDmabufFeedbackV1,
        request: zwp_linux_dmabuf_feedback_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let _ = request;
    }
}

impl Dispatch<ZwpLinuxBufferParamsV1, Arc<Mutex<DmabufParamsState>>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &ZwpLinuxBufferParamsV1,
        request: zwp_linux_buffer_params_v1::Request,
        data: &Arc<Mutex<DmabufParamsState>>,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_linux_buffer_params_v1::Request::Add {
                fd,
                plane_idx,
                offset,
                stride,
                modifier_hi,
                modifier_lo,
            } => {
                let mut params = data.lock().unwrap();
                if params.used {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::AlreadyUsed,
                        "dmabuf params already used",
                    );
                    return;
                }
                if plane_idx >= 4 {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::PlaneIdx,
                        "plane_idx out of bounds",
                    );
                    return;
                }
                if params.planes.iter().any(|p| p.plane_idx == plane_idx) {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::PlaneSet,
                        "plane already set",
                    );
                    return;
                }
                let modifier = ((modifier_hi as u64) << 32) | (modifier_lo as u64);
                params.planes.push(DmabufPlane {
                    fd,
                    plane_idx,
                    offset,
                    stride,
                    modifier,
                });
            }
            zwp_linux_buffer_params_v1::Request::Create {
                width,
                height,
                format,
                flags,
            } => {
                let mut params = data.lock().unwrap();
                if params.used {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::AlreadyUsed,
                        "dmabuf params already used",
                    );
                    return;
                }
                params.used = true;
                if width <= 0 || height <= 0 || params.planes.is_empty() {
                    resource.failed();
                    return;
                }
                // Without a client-provided WlBuffer New<>, create cannot return a handle.
                // Clients preferring immediate buffers use create_immed (v2+); signal failed otherwise.
                let _ = (format, flags);
                resource.failed();
            }
            zwp_linux_buffer_params_v1::Request::CreateImmed {
                buffer_id,
                width,
                height,
                format,
                flags,
            } => {
                let mut params = data.lock().unwrap();
                if params.used {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::AlreadyUsed,
                        "dmabuf params already used",
                    );
                    return;
                }
                params.used = true;
                if width <= 0 || height <= 0 || params.planes.is_empty() {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::InvalidDimensions,
                        "invalid dmabuf dimensions or missing planes",
                    );
                    return;
                }
                let mut planes = std::mem::take(&mut params.planes);
                planes.sort_by_key(|p| p.plane_idx);
                let dmabuf = Arc::new(DmabufData {
                    width,
                    height,
                    format,
                    flags: flags.into(),
                    planes,
                });
                data_init.init(buffer_id, BufferData::Dmabuf(dmabuf));
            }
            zwp_linux_buffer_params_v1::Request::Destroy => {}
            _ => {}
        }
    }
}
