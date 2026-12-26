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
//! Direct `wl_shm`, `wl_shm_pool`, `wl_buffer`, and `wp_single_pixel_buffer_manager_v1` implementation.

use std::os::unix::io::{AsRawFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use wayland_protocols::wp::single_pixel_buffer::v1::server::wp_single_pixel_buffer_manager_v1::{
    self, WpSinglePixelBufferManagerV1,
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_buffer::{self, WlBuffer};
use wayland_server::protocol::wl_shm::{self, Format as ShmFormat, WlShm};
use wayland_server::protocol::wl_shm_pool::{self, WlShmPool};
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::state::GefachState;
use crate::wayland::dmabuf::DmabufData;

#[derive(Debug)]
pub struct ShmPoolMapping {
    ptr: NonNull<u8>,
    len: usize,
    fd: OwnedFd,
}

unsafe impl Send for ShmPoolMapping {}
unsafe impl Sync for ShmPoolMapping {}

impl ShmPoolMapping {
    pub fn new(fd: OwnedFd, size: usize) -> Option<Self> {
        if size == 0 {
            return None;
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return None;
        }
        Some(Self {
            ptr: NonNull::new(ptr.cast::<u8>())?,
            len: size,
            fd,
        })
    }

    pub fn resize(&mut self, new_size: usize) -> bool {
        if new_size <= self.len {
            return true;
        }
        let new_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                new_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                self.fd.as_raw_fd(),
                0,
            )
        };
        if new_ptr == libc::MAP_FAILED {
            return false;
        }
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast(), self.len);
        }
        let Some(nn) = NonNull::new(new_ptr.cast::<u8>()) else {
            return false;
        };
        self.ptr = nn;
        self.len = new_size;
        true
    }

    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    pub fn len(&self) -> usize {
        self.len
    }
}

impl Drop for ShmPoolMapping {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast(), self.len);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShmPoolData {
    pub mapping: Arc<Mutex<ShmPoolMapping>>,
}

#[derive(Debug, Clone)]
pub struct ShmBufferSpec {
    pub pool: Arc<Mutex<ShmPoolMapping>>,
    pub offset: i32,
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub format: ShmFormat,
}

#[derive(Debug, Clone)]
pub enum BufferData {
    Shm(ShmBufferSpec),
    SinglePixel {
        r: u32,
        g: u32,
        b: u32,
        a: u32,
    },
    Dmabuf(Arc<DmabufData>),
}

impl BufferData {
    pub fn dimensions(&self) -> (i32, i32) {
        match self {
            Self::Shm(s) => (s.width, s.height),
            Self::SinglePixel {
                ..
            } => (1, 1),
            Self::Dmabuf(d) => (d.width, d.height),
        }
    }
}

pub struct ShmState {
    _shm_global: GlobalId,
    _single_pixel_global: GlobalId,
}

impl ShmState {
    pub fn new(display: &DisplayHandle) -> Self {
        let shm_global = display.create_global::<GefachState, WlShm, ()>(2, ());
        let single_pixel_global =
            display.create_global::<GefachState, WpSinglePixelBufferManagerV1, ()>(1, ());
        Self {
            _shm_global: shm_global,
            _single_pixel_global: single_pixel_global,
        }
    }
}

/// Access a `wl_shm` buffer's pixels safely for reading.
pub fn with_shm_buffer_contents<R>(
    buffer: &WlBuffer,
    f: impl FnOnce(&[u8], &ShmBufferSpec) -> R,
) -> Option<R> {
    let BufferData::Shm(spec) = buffer.data::<BufferData>()? else {
        return None;
    };
    let guard = spec.pool.lock().ok()?;
    let offset = usize::try_from(spec.offset).ok()?;
    let height = usize::try_from(spec.height).ok()?;
    let stride = usize::try_from(spec.stride).ok()?;
    let needed = stride.checked_mul(height)?;
    let end = offset.checked_add(needed)?;
    if end > guard.len() || spec.width <= 0 || spec.height <= 0 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(guard.as_ptr().add(offset), needed) };
    Some(f(slice, spec))
}

/// Access a `wl_shm` buffer's pixels safely for writing (e.g. `zwlr_screencopy_frame_v1`).
pub fn with_shm_buffer_contents_mut<R>(
    buffer: &WlBuffer,
    f: impl FnOnce(&mut [u8], &ShmBufferSpec) -> R,
) -> Option<R> {
    let BufferData::Shm(spec) = buffer.data::<BufferData>()? else {
        return None;
    };
    let guard = spec.pool.lock().ok()?;
    let offset = usize::try_from(spec.offset).ok()?;
    let height = usize::try_from(spec.height).ok()?;
    let stride = usize::try_from(spec.stride).ok()?;
    let needed = stride.checked_mul(height)?;
    let end = offset.checked_add(needed)?;
    if end > guard.len() || spec.width <= 0 || spec.height <= 0 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(guard.as_ptr().add(offset), needed) };
    Some(f(slice, spec))
}

impl GlobalDispatch<WlShm, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlShm>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let shm = data_init.init(resource, ());
        shm.format(ShmFormat::Argb8888);
        shm.format(ShmFormat::Xrgb8888);
        shm.format(ShmFormat::Abgr8888);
        shm.format(ShmFormat::Xbgr8888);
    }
}

impl Dispatch<WlShm, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &WlShm,
        request: wl_shm::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_shm::Request::CreatePool {
                id,
                fd,
                size,
            } => {
                let Ok(len) = usize::try_from(size) else {
                    resource.post_error(wl_shm::Error::InvalidFd, "negative shm pool size");
                    return;
                };
                let Some(mapping) = ShmPoolMapping::new(fd, len) else {
                    resource.post_error(wl_shm::Error::InvalidFd, "mmap failed for shm pool");
                    return;
                };
                data_init.init(
                    id,
                    ShmPoolData {
                        mapping: Arc::new(Mutex::new(mapping)),
                    },
                );
            }
            wl_shm::Request::Release => {}
            _ => {}
        }
    }
}

impl Dispatch<WlShmPool, ShmPoolData> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &WlShmPool,
        request: wl_shm_pool::Request,
        data: &ShmPoolData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_shm_pool::Request::CreateBuffer {
                id,
                offset,
                width,
                height,
                stride,
                format,
            } => {
                let fmt = match format {
                    WEnum::Value(f) => f,
                    WEnum::Unknown(_) => {
                        resource.post_error(wl_shm::Error::InvalidFormat, "unknown shm format");
                        return;
                    }
                };
                if width <= 0 || height <= 0 || stride < width * 4 || offset < 0 {
                    resource
                        .post_error(wl_shm::Error::InvalidStride, "invalid shm buffer dimensions");
                    return;
                }
                let pool_len = data.mapping.lock().map(|m| m.len()).unwrap_or(0);
                let needed = (offset as usize)
                    .saturating_add((stride as usize).saturating_mul(height as usize));
                if needed > pool_len {
                    resource.post_error(wl_shm::Error::InvalidStride, "shm buffer exceeds pool");
                    return;
                }
                data_init.init(
                    id,
                    BufferData::Shm(ShmBufferSpec {
                        pool: data.mapping.clone(),
                        offset,
                        width,
                        height,
                        stride,
                        format: fmt,
                    }),
                );
            }
            wl_shm_pool::Request::Resize {
                size,
            } => {
                if let Ok(new_len) = usize::try_from(size) {
                    if let Ok(mut guard) = data.mapping.lock() {
                        if !guard.resize(new_len) {
                            resource.post_error(wl_shm::Error::InvalidFd, "shm pool resize failed");
                        }
                    }
                }
            }
            wl_shm_pool::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, BufferData> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlBuffer,
        request: wl_buffer::Request,
        _data: &BufferData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_buffer::Request::Destroy = request {}
    }
}

impl GlobalDispatch<WpSinglePixelBufferManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpSinglePixelBufferManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpSinglePixelBufferManagerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WpSinglePixelBufferManagerV1,
        request: wp_single_pixel_buffer_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_single_pixel_buffer_manager_v1::Request::CreateU32RgbaBuffer {
            id,
            r,
            g,
            b,
            a,
        } = request
        {
            data_init.init(
                id,
                BufferData::SinglePixel {
                    r,
                    g,
                    b,
                    a,
                },
            );
        }
    }
}
