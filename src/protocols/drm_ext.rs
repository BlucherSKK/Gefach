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
//! DRM-backed protocols: gamma, export-dmabuf, color management, syncobj, and DRM leases.
//! Syncobj and leases appear only after a DRM node is open. Leases list no connectors,
//! so the desktop CRTC is never handed to a client.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use drm::Device as DrmDevice;
use drm::buffer::Buffer as DrmBuffer;
use drm::control::{Device as ControlDevice, dumbbuffer::DumbBuffer, syncobj};
use drm_fourcc::DrmFourcc;
use gbm::BufferObject;
use wayland_protocols::wp::color_management::v1::server::{
    wp_color_management_output_v1::{self, WpColorManagementOutputV1},
    wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
    wp_color_management_surface_v1::{self, WpColorManagementSurfaceV1},
    wp_color_manager_v1::{self, WpColorManagerV1},
    wp_image_description_creator_icc_v1::{self, WpImageDescriptionCreatorIccV1},
    wp_image_description_creator_params_v1::{self, WpImageDescriptionCreatorParamsV1},
    wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
    wp_image_description_v1::{self, Cause, WpImageDescriptionV1},
};
use wayland_protocols::wp::drm_lease::v1::server::{
    wp_drm_lease_connector_v1::{self, WpDrmLeaseConnectorV1},
    wp_drm_lease_device_v1::{self, WpDrmLeaseDeviceV1},
    wp_drm_lease_request_v1::{self, WpDrmLeaseRequestV1},
    wp_drm_lease_v1::{self, WpDrmLeaseV1},
};
use wayland_protocols::wp::linux_drm_syncobj::v1::server::{
    wp_linux_drm_syncobj_manager_v1::{self, WpLinuxDrmSyncobjManagerV1},
    wp_linux_drm_syncobj_surface_v1::{self, WpLinuxDrmSyncobjSurfaceV1},
    wp_linux_drm_syncobj_timeline_v1::{self, WpLinuxDrmSyncobjTimelineV1},
};
use wayland_protocols_wlr::export_dmabuf::v1::server::{
    zwlr_export_dmabuf_frame_v1::{
        self, CancelReason, Flags as ExportFrameFlags, ZwlrExportDmabufFrameV1,
    },
    zwlr_export_dmabuf_manager_v1::{self, ZwlrExportDmabufManagerV1},
};
use wayland_protocols_wlr::gamma_control::v1::server::{
    zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_output::WlOutput;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::state::{GefachState, client_is_sandboxed};
use crate::wayland::output::OutputHandle;

struct DrmFd {
    file: File,
}

impl AsFd for DrmFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl DrmDevice for DrmFd {}
impl ControlDevice for DrmFd {}

struct ExportJob {
    frame: ZwlrExportDmabufFrameV1,
    output_name: String,
}

struct SyncSurface {
    surface: WlSurface,
    acquire: Option<(ObjectId, u64)>,
    release: Option<(ObjectId, u64)>,
}

#[derive(Default)]
struct Params {
    tf_set: bool,
    primaries_set: bool,
    tf_srgb: bool,
    primaries_srgb: bool,
    other: bool,
}

pub struct DrmExtState {
    card: Option<DrmFd>,
    node_path: Option<PathBuf>,
    timelines: HashMap<ObjectId, syncobj::Handle>,
    surfaces: Vec<SyncSurface>,
    releases: Vec<(syncobj::Handle, u64)>,
    exports: Vec<ExportJob>,
    /// Kept unset. Advertising this global makes Electron 45 stop listening
    /// for `wl_buffer.release`. See `attach_drm`.
    #[allow(dead_code)]
    syncobj_global: Option<GlobalId>,
    lease_global: Option<GlobalId>,
    /// `wp_image_description_info_v1.done` is a destructor. Sending it inside
    /// the `get_information` request removes the new id before wayland-backend
    /// installs its user data, and the compositor aborts. These are finished
    /// after `dispatch_clients` returns.
    pending_info_done: Vec<WpImageDescriptionInfoV1>,
}

impl DrmExtState {
    pub fn new(display: &DisplayHandle) -> Self {
        let _ = display.create_global::<GefachState, ZwlrGammaControlManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ZwlrExportDmabufManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, WpColorManagerV1, ()>(1, ());
        Self {
            card: None,
            node_path: None,
            timelines: HashMap::new(),
            surfaces: Vec::new(),
            releases: Vec::new(),
            exports: Vec::new(),
            syncobj_global: None,
            lease_global: None,
            pending_info_done: Vec::new(),
        }
    }

    pub fn finish_image_info(&mut self) {
        for info in self.pending_info_done.drain(..) {
            if info.is_alive() {
                info.done();
            }
        }
    }
}

/// Send queued `wp_image_description_info_v1.done` events. Call this after
/// `Display::dispatch_clients` and before `flush_clients`.
pub fn finish_image_info(state: &mut GefachState) {
    state.labwc.drm.finish_image_info();
}

/// Remember the DRM node and advertise an empty lease device.
///
/// `wp_linux_drm_syncobj_manager_v1` stays hidden. Electron 45 (Vesktop,
/// Chromium 156) picks syncobj for every dmabuf once this global exists, and
/// then does not listen for `wl_buffer.release`. A commit without an acquire
/// fence also has no release point, so that buffer never comes back. The pool
/// empties and the window stops painting; clicks and audio still run.
pub fn attach_drm(state: &mut GefachState, path: PathBuf, master: OwnedFd) {
    if state.labwc.drm.card.is_none() {
        state.labwc.drm.card = Some(DrmFd {
            file: File::from(master),
        });
    }
    state.labwc.drm.node_path = Some(path);
    let dh = state.display_handle.clone();
    if state.labwc.drm.lease_global.is_none() {
        state.labwc.drm.lease_global =
            Some(dh.create_global::<GefachState, WpDrmLeaseDeviceV1, ()>(1, ()));
    }
}

pub fn export_pending(state: &GefachState, output_name: &str) -> bool {
    state.labwc.drm.exports.iter().any(|job| job.output_name == output_name && job.frame.is_alive())
}

/// Wait for an acquire point recorded for this surface before its buffer is sampled.
pub fn wait_acquire(state: &mut GefachState, surface: &WlSurface) {
    let Some(slot) = state.labwc.drm.surfaces.iter_mut().find(|s| s.surface == *surface) else {
        return;
    };
    let Some((id, point)) = slot.acquire.take() else {
        return;
    };
    let Some(handle) = state.labwc.drm.timelines.get(&id).copied() else {
        return;
    };
    if let Some((id, point)) = slot.release.as_ref() {
        if let Some(rel) = state.labwc.drm.timelines.get(id).copied() {
            state.labwc.drm.releases.push((rel, *point));
        }
    }
    if let Some(card) = state.labwc.drm.card.as_ref() {
        let _ = card.syncobj_timeline_wait(&[handle], &[point], 100_000_000, true, true, true);
    }
}

pub fn signal_releases(state: &mut GefachState) {
    let pending = std::mem::take(&mut state.labwc.drm.releases);
    let Some(card) = state.labwc.drm.card.as_ref() else {
        return;
    };
    for (handle, point) in pending {
        let _ = card.syncobj_timeline_signal(&[handle], &[point]);
    }
}

struct DumbGuard<'a> {
    card: &'a DrmFd,
    buf: Option<DumbBuffer>,
}

impl Drop for DumbGuard<'_> {
    fn drop(&mut self) {
        if let Some(buf) = self.buf.take() {
            let _ = self.card.destroy_dumb_buffer(buf);
        }
    }
}

pub struct ExportedDmabufPlane {
    pub fd: OwnedFd,
    pub size: u32,
    pub offset: u32,
    pub stride: u32,
    pub plane_index: u32,
}

pub struct ExportedDmabuf {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub modifier: u64,
    pub transient: bool,
    pub planes: Vec<ExportedDmabufPlane>,
}

fn dmabuf_fd_size(fd: BorrowedFd<'_>, fallback: u32) -> u32 {
    unsafe {
        let end = libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END);
        if end > 0 {
            let _ = libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_SET);
            u32::try_from(end).unwrap_or(fallback)
        } else {
            fallback
        }
    }
}

fn export_gbm_bo(bo: &BufferObject<()>) -> Option<ExportedDmabuf> {
    let width = bo.width();
    let height = bo.height();
    if width == 0 || height == 0 {
        return None;
    }
    let format = bo.format() as u32;
    let modifier = u64::from(bo.modifier());
    let raw_planes = bo.plane_count();
    let mut planes = Vec::new();
    if raw_planes == 0 || raw_planes > 4 {
        let stride = bo.stride();
        if stride == 0 {
            return None;
        }
        let fd = bo.fd().ok()?;
        let size = dmabuf_fd_size(fd.as_fd(), stride.saturating_mul(height));
        planes.push(ExportedDmabufPlane {
            fd,
            size,
            offset: 0,
            stride,
            plane_index: 0,
        });
    } else {
        for plane_idx in 0..raw_planes {
            let fd = if raw_planes == 1 {
                bo.fd_for_plane(0).or_else(|_| bo.fd()).ok()?
            } else {
                bo.fd_for_plane(plane_idx as i32).ok()?
            };
            let stride = {
                let s = bo.stride_for_plane(plane_idx as i32);
                if s == 0 && plane_idx == 0 {
                    bo.stride()
                } else {
                    s
                }
            };
            if stride == 0 {
                return None;
            }
            let offset = bo.offset(plane_idx as i32);
            let size = dmabuf_fd_size(fd.as_fd(), stride.saturating_mul(height));
            planes.push(ExportedDmabufPlane {
                fd,
                size,
                offset,
                stride,
                plane_index: plane_idx,
            });
        }
    }
    Some(ExportedDmabuf {
        width,
        height,
        format,
        modifier,
        transient: true,
        planes,
    })
}

fn send_exported_dmabuf(frame: &ZwlrExportDmabufFrameV1, exported: &ExportedDmabuf) {
    let flags = if exported.transient {
        WEnum::Value(ExportFrameFlags::Transient)
    } else {
        WEnum::Unknown(0)
    };
    let _ = frame.send_event(zwlr_export_dmabuf_frame_v1::Event::Frame {
        width: exported.width,
        height: exported.height,
        offset_x: 0,
        offset_y: 0,
        buffer_flags: 0,
        flags,
        format: exported.format,
        mod_high: (exported.modifier >> 32) as u32,
        mod_low: (exported.modifier & 0xffff_ffff) as u32,
        num_objects: exported.planes.len() as u32,
    });
    for (idx, p) in exported.planes.iter().enumerate() {
        frame.object(idx as u32, p.fd.as_fd(), p.size, p.offset, p.stride, p.plane_index);
    }
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    frame.ready((now.as_secs() >> 32) as u32, now.as_secs() as u32, now.subsec_nanos());
}

pub fn finish_exports_with_dmabuf(
    state: &mut GefachState,
    output_name: &str,
    exported: Option<&ExportedDmabuf>,
) {
    let mut keep = Vec::new();
    let mut take = Vec::new();
    for job in state.labwc.drm.exports.drain(..) {
        if job.output_name == output_name {
            take.push(job);
        } else {
            keep.push(job);
        }
    }
    state.labwc.drm.exports = keep;
    for job in take {
        if !job.frame.is_alive() {
            continue;
        }
        if let Some(exp) = exported {
            send_exported_dmabuf(&job.frame, exp);
        } else {
            job.frame.cancel(CancelReason::Temporary);
        }
    }
}

pub fn finish_exports_from_gbm(
    state: &mut GefachState,
    output_name: &str,
    bo: &BufferObject<()>,
) -> bool {
    if !export_pending(state, output_name) {
        state.labwc.drm.exports.retain(|j| j.output_name != output_name || j.frame.is_alive());
        return true;
    }
    let exported = export_gbm_bo(bo);
    finish_exports_with_dmabuf(state, output_name, exported.as_ref());
    exported.is_some()
}

pub fn finish_exports(
    state: &mut GefachState,
    output_name: &str,
    pixels: Option<&[u8]>,
    width: u32,
    height: u32,
) {
    let mut keep = Vec::new();
    let mut take = Vec::new();
    for job in state.labwc.drm.exports.drain(..) {
        if job.output_name == output_name {
            take.push(job);
        } else {
            keep.push(job);
        }
    }
    state.labwc.drm.exports = keep;
    for job in take {
        if !job.frame.is_alive() {
            continue;
        }
        let sent = pixels.and_then(|px| send_dmabuf(state, &job.frame, px, width, height));
        if sent.is_none() {
            job.frame.cancel(CancelReason::Temporary);
        }
    }
}

fn send_dmabuf(
    state: &GefachState,
    frame: &ZwlrExportDmabufFrameV1,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Option<()> {
    let card = state.labwc.drm.card.as_ref()?;
    let dumb =
        card.create_dumb_buffer((width.max(1), height.max(1)), DrmFourcc::Xrgb8888, 32).ok()?;
    let mut guard = DumbGuard {
        card,
        buf: Some(dumb),
    };
    let dumb_ref = guard.buf.as_mut()?;
    let pitch = DrmBuffer::pitch(dumb_ref) as usize;
    let row = (width as usize) * 4;
    {
        let mut map = card.map_dumb_buffer(dumb_ref).ok()?;
        for y in 0..height as usize {
            let src = y * row;
            let dst = y * pitch;
            if src + row <= pixels.len() && dst + row <= map.len() {
                map[dst..dst + row].copy_from_slice(&pixels[src..src + row]);
            }
        }
    }
    let prime = card.buffer_to_prime_fd(DrmBuffer::handle(dumb_ref), 0x80002).ok()?;
    let stride = DrmBuffer::pitch(dumb_ref);
    let bytes = stride.saturating_mul(height);
    // Immediately destroy the compositor's GEM handle; `prime` holds a dma-buf ref until closed.
    drop(guard);
    // Zero is a valid flags value and is not one of the named entries.
    let _ = frame.send_event(zwlr_export_dmabuf_frame_v1::Event::Frame {
        width,
        height,
        offset_x: 0,
        offset_y: 0,
        buffer_flags: 0,
        flags: WEnum::Unknown(0),
        format: DrmFourcc::Xrgb8888 as u32,
        mod_high: 0,
        mod_low: 0,
        num_objects: 1,
    });
    frame.object(0, prime.as_fd(), bytes, 0, stride, 0);
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    frame.ready((now.as_secs() >> 32) as u32, now.as_secs() as u32, now.subsec_nanos());
    Some(())
}

fn read_gamma(fd: OwnedFd) -> Option<(Vec<u16>, Vec<u16>, Vec<u16>)> {
    let mut file = File::from(fd);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    if bytes.len() < 6 || bytes.len() % 6 != 0 {
        return None;
    }
    let vals: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
    let n = vals.len() / 3;
    Some((vals[..n].to_vec(), vals[n..2 * n].to_vec(), vals[2 * n..].to_vec()))
}

fn output_of(state: &GefachState, wl: &WlOutput) -> Option<usize> {
    let client = wl.client()?;
    state.outputs.iter().position(|o| o.output.resource_for_client(&client).as_ref() == Some(wl))
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrGammaControlManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let zwlr_gamma_control_manager_v1::Request::GetGammaControl {
            id,
            output,
        } = request
        else {
            return;
        };
        let gamma = data_init.init(id, output.clone());
        let size =
            output_of(state, &output).and_then(|i| Some(state.outputs[i].gamma_size)).unwrap_or(0);
        if size == 0 {
            gamma.failed();
        } else {
            gamma.gamma_size(size);
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, WlOutput> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        output: &WlOutput,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let zwlr_gamma_control_v1::Request::SetGamma {
            fd,
        } = request
        else {
            return;
        };
        let Some(idx) = output_of(state, output) else {
            resource.failed();
            return;
        };
        let size = state.outputs[idx].gamma_size as usize;
        let Some((r, g, b)) = read_gamma(fd) else {
            resource.failed();
            return;
        };
        if size == 0 || r.len() < size || g.len() < size || b.len() < size {
            resource.failed();
            return;
        }
        state.outputs[idx].gamma_ramp =
            Some((r[..size].to_vec(), g[..size].to_vec(), b[..size].to_vec()));
        state.outputs[idx].gamma_dirty = true;
        state.mark_output_dirty(idx);
    }
}

impl GlobalDispatch<ZwlrExportDmabufManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrExportDmabufManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrExportDmabufManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrExportDmabufManagerV1,
        request: zwlr_export_dmabuf_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let zwlr_export_dmabuf_manager_v1::Request::CaptureOutput {
            frame,
            output,
            ..
        } = request
        else {
            return;
        };
        let output_name =
            OutputHandle::from_resource(&output).map(|h| h.name()).unwrap_or_default();
        let frame = data_init.init(frame, ());
        if output_name.is_empty() {
            frame.cancel(CancelReason::Permanent);
            return;
        }
        state.mark_output_named_dirty(&output_name);
        state.labwc.drm.exports.push(ExportJob {
            frame,
            output_name,
        });
    }
}

impl Dispatch<ZwlrExportDmabufFrameV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwlrExportDmabufFrameV1,
        _: zwlr_export_dmabuf_frame_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        state.labwc.drm.exports.retain(|j| j.frame != *resource);
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &ZwlrExportDmabufFrameV1,
        _: &(),
    ) {
        state.labwc.drm.exports.retain(|j| j.frame != *resource);
    }
}

fn advertise_color(mgr: &WpColorManagerV1) {
    use wp_color_manager_v1::{Primaries, RenderIntent, TransferFunction};
    mgr.supported_intent(RenderIntent::Perceptual);
    mgr.supported_tf_named(TransferFunction::Srgb);
    mgr.supported_primaries_named(Primaries::Srgb);
    mgr.done();
}

fn fail_description(desc: &WpImageDescriptionV1, msg: &str) {
    desc.failed(Cause::Unsupported, msg.to_string());
}

impl GlobalDispatch<WpColorManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpColorManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let mgr = data_init.init(resource, ());
        advertise_color(&mgr);
    }
}

impl Dispatch<WpColorManagerV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpColorManagerV1,
        request: wp_color_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_color_manager_v1::Request::Destroy => {}
            wp_color_manager_v1::Request::GetOutput {
                id,
                ..
            } => {
                data_init.init(id, ());
            }
            wp_color_manager_v1::Request::GetSurface {
                id,
                ..
            } => {
                data_init.init(id, ());
            }
            wp_color_manager_v1::Request::GetSurfaceFeedback {
                id,
                ..
            } => {
                data_init.init(id, ());
            }
            wp_color_manager_v1::Request::CreateIccCreator {
                obj,
            } => {
                data_init.init(obj, Arc::new(Mutex::new(false)));
            }
            wp_color_manager_v1::Request::CreateParametricCreator {
                obj,
            } => {
                data_init.init(obj, Arc::new(Mutex::new(Params::default())));
            }
            wp_color_manager_v1::Request::CreateWindowsScrgb {
                image_description,
            }
            | wp_color_manager_v1::Request::CreateWindowsBt2100 {
                image_description,
            } => {
                let desc = data_init.init(image_description, false);
                fail_description(&desc, "HDR image descriptions are not applied");
            }
            _ => {
                let _ = resource;
            }
        }
    }
}

impl Dispatch<WpColorManagementOutputV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpColorManagementOutputV1,
        request: wp_color_management_output_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_color_management_output_v1::Request::GetImageDescription {
            image_description,
            ..
        } = request
        {
            let desc = data_init.init(image_description, true);
            desc.ready(1);
        }
    }
}

impl Dispatch<WpColorManagementSurfaceV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpColorManagementSurfaceV1,
        _: wp_color_management_surface_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpColorManagementSurfaceFeedbackV1,
        request: wp_color_management_surface_feedback_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_color_management_surface_feedback_v1::Request::GetPreferred {
                image_description,
            } => {
                let desc = data_init.init(image_description, true);
                desc.ready(1);
            }
            wp_color_management_surface_feedback_v1::Request::GetPreferredParametric {
                image_description,
            } => {
                let desc = data_init.init(image_description, false);
                fail_description(&desc, "parametric feedback is not provided");
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionV1, bool> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &WpImageDescriptionV1,
        request: wp_image_description_v1::Request,
        ready: &bool,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_image_description_v1::Request::Destroy => {}
            wp_image_description_v1::Request::GetInformation {
                information,
            } => {
                if !*ready {
                    resource.post_error(
                        wp_image_description_v1::Error::NoInformation,
                        "no information",
                    );
                    return;
                }
                let info = data_init.init(information, ());
                state.labwc.drm.pending_info_done.push(info);
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpImageDescriptionInfoV1,
        _: wp_image_description_info_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<WpImageDescriptionCreatorIccV1, Arc<Mutex<bool>>> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpImageDescriptionCreatorIccV1,
        request: wp_image_description_creator_icc_v1::Request,
        data: &Arc<Mutex<bool>>,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_image_description_creator_icc_v1::Request::SetIccFile {
                ..
            } => {
                *data.lock().unwrap() = true;
            }
            wp_image_description_creator_icc_v1::Request::Create {
                image_description,
            } => {
                if !*data.lock().unwrap() {
                    resource.post_error(
                        wp_image_description_creator_icc_v1::Error::IncompleteSet,
                        "icc file missing",
                    );
                    return;
                }
                let desc = data_init.init(image_description, false);
                fail_description(&desc, "ICC profiles are not applied");
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, Arc<Mutex<Params>>> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpImageDescriptionCreatorParamsV1,
        request: wp_image_description_creator_params_v1::Request,
        data: &Arc<Mutex<Params>>,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_color_manager_v1::{Primaries, TransferFunction};
        let mut params = data.lock().unwrap();
        match request {
            wp_image_description_creator_params_v1::Request::SetTfNamed {
                tf,
            } => {
                params.tf_set = true;
                params.tf_srgb = matches!(tf, WEnum::Value(TransferFunction::Srgb));
            }
            wp_image_description_creator_params_v1::Request::SetPrimariesNamed {
                primaries,
            } => {
                params.primaries_set = true;
                params.primaries_srgb = matches!(primaries, WEnum::Value(Primaries::Srgb));
            }
            wp_image_description_creator_params_v1::Request::SetTfPower {
                ..
            } => {
                params.tf_set = true;
                params.tf_srgb = false;
            }
            wp_image_description_creator_params_v1::Request::Create {
                image_description,
            } => {
                if !params.tf_set || !params.primaries_set {
                    resource.post_error(
                        wp_image_description_creator_params_v1::Error::IncompleteSet,
                        "tf and primaries are required",
                    );
                    return;
                }
                let desc = data_init.init(image_description, false);
                if params.tf_srgb && params.primaries_srgb && !params.other {
                    desc.ready(1);
                } else {
                    fail_description(&desc, "only sRGB perceptual descriptions are accepted");
                }
            }
            _ => params.other = true,
        }
    }
}

impl GlobalDispatch<WpLinuxDrmSyncobjManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpLinuxDrmSyncobjManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpLinuxDrmSyncobjManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpLinuxDrmSyncobjManagerV1,
        request: wp_linux_drm_syncobj_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_linux_drm_syncobj_manager_v1::Request::Destroy => {}
            wp_linux_drm_syncobj_manager_v1::Request::GetSurface {
                id,
                surface,
            } => {
                let surf = data_init.init(id, surface.clone());
                state.labwc.drm.surfaces.push(SyncSurface {
                    surface,
                    acquire: None,
                    release: None,
                });
                let _ = surf;
            }
            wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline {
                id,
                fd,
            } => {
                let timeline = data_init.init(id, 0u32);
                let id = timeline.id();
                if let Some(card) = state.labwc.drm.card.as_ref() {
                    if let Ok(handle) = card.fd_to_syncobj(fd.as_fd(), false) {
                        state.labwc.drm.timelines.insert(id, handle);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpLinuxDrmSyncobjTimelineV1, u32> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &WpLinuxDrmSyncobjTimelineV1,
        _: wp_linux_drm_syncobj_timeline_v1::Request,
        _: &u32,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        drop_timeline(state, resource.id());
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &WpLinuxDrmSyncobjTimelineV1,
        _: &u32,
    ) {
        drop_timeline(state, resource.id());
    }
}

fn drop_timeline(state: &mut GefachState, id: ObjectId) {
    let Some(handle) = state.labwc.drm.timelines.remove(&id) else {
        return;
    };
    if let Some(card) = state.labwc.drm.card.as_ref() {
        let _ = card.destroy_syncobj(handle);
    }
    for slot in &mut state.labwc.drm.surfaces {
        if slot.acquire.as_ref().is_some_and(|(timeline, _)| *timeline == id) {
            slot.acquire = None;
        }
        if slot.release.as_ref().is_some_and(|(timeline, _)| *timeline == id) {
            slot.release = None;
        }
    }
}

impl Dispatch<WpLinuxDrmSyncobjSurfaceV1, WlSurface> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpLinuxDrmSyncobjSurfaceV1,
        request: wp_linux_drm_syncobj_surface_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let Some(slot) = state.labwc.drm.surfaces.iter_mut().find(|s| s.surface == *surface) else {
            return;
        };
        match request {
            wp_linux_drm_syncobj_surface_v1::Request::SetAcquirePoint {
                timeline,
                point_hi,
                point_lo,
            } => {
                let point = ((point_hi as u64) << 32) | u64::from(point_lo);
                slot.acquire = Some((timeline.id(), point));
            }
            wp_linux_drm_syncobj_surface_v1::Request::SetReleasePoint {
                timeline,
                point_hi,
                point_lo,
            } => {
                let point = ((point_hi as u64) << 32) | u64::from(point_lo);
                slot.release = Some((timeline.id(), point));
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<WpDrmLeaseDeviceV1, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpDrmLeaseDeviceV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let dev = data_init.init(resource, ());
        if let Some(path) = state.labwc.drm.node_path.clone() {
            if let Ok(file) = File::options().read(true).write(true).open(&path) {
                dev.drm_fd(file.as_fd());
            }
        }
        dev.done();
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<WpDrmLeaseDeviceV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpDrmLeaseDeviceV1,
        request: wp_drm_lease_device_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_drm_lease_device_v1::Request::CreateLeaseRequest {
                id,
            } => {
                data_init.init(id, ());
            }
            wp_drm_lease_device_v1::Request::Release => resource.released(),
            _ => {}
        }
    }
}

impl Dispatch<WpDrmLeaseConnectorV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpDrmLeaseConnectorV1,
        _: wp_drm_lease_connector_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<WpDrmLeaseRequestV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpDrmLeaseRequestV1,
        request: wp_drm_lease_request_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_drm_lease_request_v1::Request::RequestConnector {
                ..
            } => {}
            wp_drm_lease_request_v1::Request::Submit {
                id,
            } => {
                let lease = data_init.init(id, ());
                lease.finished();
                let _ = resource;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpDrmLeaseV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpDrmLeaseV1,
        _: wp_drm_lease_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use rustix::fs::{MemfdFlags, memfd_create};
    use wayland_client::protocol::{wl_output, wl_registry};
    use wayland_client::{Connection, Dispatch as ClientDispatch, QueueHandle};
    use wayland_protocols_wlr::export_dmabuf::v1::client::{
        zwlr_export_dmabuf_frame_v1::{
            self as cli_frame, ZwlrExportDmabufFrameV1 as CliExportFrame,
        },
        zwlr_export_dmabuf_manager_v1::ZwlrExportDmabufManagerV1 as CliExportMgr,
    };
    use wayland_server::Display;

    use crate::output::{OutputModeInfo, OutputState};
    use crate::state::GefachClientState;
    use crate::types::{Point, Subpixel, Transform};

    #[test]
    fn dmabuf_fd_size_reads_file_length_and_rewinds() {
        let fd = memfd_create(c"gefach-dmabuf-size", MemfdFlags::CLOEXEC).unwrap();
        let file = File::from(fd);
        file.set_len(16384).unwrap();
        assert_eq!(dmabuf_fd_size(file.as_fd(), 999), 16384);
        let pos = unsafe { libc::lseek(file.as_raw_fd(), 0, libc::SEEK_CUR) };
        assert_eq!(pos, 0);
    }

    #[derive(Default)]
    struct ExportClient {
        mgr: Option<CliExportMgr>,
        outputs: Vec<wl_output::WlOutput>,
        frames: Vec<(u32, u32, u32, u32, u32, WEnum<cli_frame::Flags>, u32)>,
        objects: Vec<(u32, u32, u32, u32, u32)>,
        ready_count: usize,
        cancels: Vec<WEnum<cli_frame::CancelReason>>,
    }

    impl ClientDispatch<wl_registry::WlRegistry, ()> for ExportClient {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                if interface == "zwlr_export_dmabuf_manager_v1" {
                    state.mgr = Some(reg.bind(name, version.min(1), qh, ()));
                } else if interface == "wl_output" {
                    state.outputs.push(reg.bind(name, version.min(4), qh, ()));
                }
            }
        }
    }

    impl ClientDispatch<CliExportMgr, ()> for ExportClient {
        fn event(
            _: &mut Self,
            _: &CliExportMgr,
            _: wayland_protocols_wlr::export_dmabuf::v1::client::zwlr_export_dmabuf_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl ClientDispatch<wl_output::WlOutput, ()> for ExportClient {
        fn event(
            _: &mut Self,
            _: &wl_output::WlOutput,
            _: wl_output::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl ClientDispatch<CliExportFrame, ()> for ExportClient {
        fn event(
            state: &mut Self,
            _: &CliExportFrame,
            event: cli_frame::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                cli_frame::Event::Frame {
                    width,
                    height,
                    flags,
                    format,
                    mod_high,
                    mod_low,
                    num_objects,
                    ..
                } => state.frames.push((
                    width,
                    height,
                    format,
                    mod_high,
                    mod_low,
                    flags,
                    num_objects,
                )),
                cli_frame::Event::Object {
                    index,
                    fd: _,
                    size,
                    offset,
                    stride,
                    plane_index,
                } => state.objects.push((index, size, offset, stride, plane_index)),
                cli_frame::Event::Ready {
                    ..
                } => state.ready_count += 1,
                cli_frame::Event::Cancel {
                    reason,
                } => state.cancels.push(reason),
                _ => {}
            }
        }
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        queue: &mut wayland_client::EventQueue<ExportClient>,
        cli: &mut ExportClient,
    ) {
        for _ in 0..4 {
            let _ = conn.flush();
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();
            let _ = queue.dispatch_pending(cli);
            if let Some(guard) = queue.prepare_read() {
                let _ = guard.read();
            }
            let _ = queue.dispatch_pending(cli);
        }
    }

    #[test]
    fn export_dmabuf_capture_marks_only_target_output_dirty_and_emits_transient_planes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut display: Display<GefachState> = Display::new().unwrap();
        let mut state = GefachState::new(
            display.handle(),
            "export-test".into(),
            None,
            Some(tmp.path().to_path_buf()),
            false,
        );
        let mode = OutputModeInfo {
            width: 800,
            height: 600,
            refresh_mhz: 60_000,
            preferred: true,
        };
        for (name, x) in [("DP-2", 0), ("HDMI-A-1", 800)] {
            state.outputs.push(OutputState::new(
                &display.handle(),
                name.into(),
                name.into(),
                (300, 200),
                Subpixel::Unknown,
                vec![mode],
                mode,
                Point::new(x, 0),
                Transform::Normal,
                1.0,
                state.outputs.is_empty(),
            ));
        }
        let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
        srv_sock.set_nonblocking(true).unwrap();
        cli_sock.set_nonblocking(true).unwrap();
        display.handle().insert_client(srv_sock, Arc::new(GefachClientState::default())).unwrap();

        let conn = Connection::from_socket(cli_sock).unwrap();
        let mut queue = conn.new_event_queue::<ExportClient>();
        let qh = queue.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut cli = ExportClient::default();
        pump(&mut display, &mut state, &conn, &mut queue, &mut cli);

        let mgr = cli.mgr.clone().expect("export dmabuf manager");
        let dp2 = cli.outputs[0].clone();

        state.clear_output_redraw(0);
        state.clear_output_redraw(1);
        let f1 = mgr.capture_output(0, &dp2, &qh, ());
        pump(&mut display, &mut state, &conn, &mut queue, &mut cli);

        assert!(state.output_needs_redraw(0));
        assert!(!state.output_needs_redraw(1));
        assert!(export_pending(&state, "DP-2"));
        assert!(!export_pending(&state, "HDMI-A-1"));

        let fd0 = memfd_create(c"p0", MemfdFlags::CLOEXEC).unwrap();
        let fd1 = memfd_create(c"p1", MemfdFlags::CLOEXEC).unwrap();
        File::from(fd0.try_clone().unwrap()).set_len(8192).unwrap();
        File::from(fd1.try_clone().unwrap()).set_len(1024).unwrap();
        let modifier = 0x0200_0000_0000_1861u64;
        let exported = ExportedDmabuf {
            width: 800,
            height: 600,
            format: DrmFourcc::Xrgb8888 as u32,
            modifier,
            transient: true,
            planes: vec![
                ExportedDmabufPlane {
                    fd: fd0,
                    size: 8192,
                    offset: 0,
                    stride: 3200,
                    plane_index: 0,
                },
                ExportedDmabufPlane {
                    fd: fd1,
                    size: 1024,
                    offset: 8192,
                    stride: 256,
                    plane_index: 1,
                },
            ],
        };
        finish_exports_with_dmabuf(&mut state, "DP-2", Some(&exported));
        pump(&mut display, &mut state, &conn, &mut queue, &mut cli);

        assert_eq!(
            cli.frames,
            vec![(
                800,
                600,
                DrmFourcc::Xrgb8888 as u32,
                (modifier >> 32) as u32,
                (modifier & 0xffff_ffff) as u32,
                WEnum::Value(cli_frame::Flags::Transient),
                2,
            )]
        );
        assert_eq!(cli.objects, vec![(0, 8192, 0, 3200, 0), (1, 1024, 8192, 256, 1)]);
        assert_eq!(cli.ready_count, 1);
        assert!(!export_pending(&state, "DP-2"));
        f1.destroy();

        // Cancel path emits CancelReason::Temporary.
        let f2 = mgr.capture_output(0, &dp2, &qh, ());
        pump(&mut display, &mut state, &conn, &mut queue, &mut cli);
        finish_exports_with_dmabuf(&mut state, "DP-2", None);
        pump(&mut display, &mut state, &conn, &mut queue, &mut cli);
        assert_eq!(cli.cancels, vec![WEnum::Value(cli_frame::CancelReason::Temporary)]);
        f2.destroy();

        // Abrupt client disconnect removes pending export via Dispatch::destroyed.
        let _f3 = mgr.capture_output(0, &dp2, &qh, ());
        pump(&mut display, &mut state, &conn, &mut queue, &mut cli);
        assert!(export_pending(&state, "DP-2"));
        drop(_f3);
        drop(mgr);
        drop(dp2);
        cli.mgr = None;
        cli.outputs.clear();
        drop(queue);
        unsafe {
            libc::shutdown(std::os::fd::AsFd::as_fd(&conn).as_raw_fd(), libc::SHUT_RDWR);
        }
        drop(conn);
        let _ = display.dispatch_clients(&mut state);
        assert!(!export_pending(&state, "DP-2"));
    }
}
