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

/// A client `wl_shm_pool` kept as an fd. The bytes are mapped only while a
/// buffer is copied into a texture or a screencopy target, then unmapped.
#[derive(Debug)]
pub struct ShmPoolMapping {
    fd: OwnedFd,
    len: usize,
}

impl ShmPoolMapping {
    pub fn new(fd: OwnedFd, size: usize) -> Option<Self> {
        if size == 0 {
            return None;
        }
        let file_len = file_len(fd.as_raw_fd())?;
        if file_len < size as u64 {
            return None;
        }
        // A write-sealed memfd rejects `PROT_WRITE`. Probe with read-only so
        // `create_pool` still fails on a bad fd, then drop the mapping.
        let probe = page_size().min(size);
        drop(map_file_range(fd.as_raw_fd(), 0, probe, libc::PROT_READ)?);
        Some(Self {
            fd,
            len: size,
        })
    }

    pub fn resize(&mut self, new_size: usize) -> bool {
        if new_size <= self.len {
            return true;
        }
        let Some(file_len) = file_len(self.fd.as_raw_fd()) else {
            return false;
        };
        if file_len < new_size as u64 {
            return false;
        }
        self.len = new_size;
        true
    }

    pub fn len(&self) -> usize {
        self.len
    }
}

fn page_size() -> usize {
    static PAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let cached = PAGE.load(std::sync::atomic::Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let n = if n > 0 {
        n as usize
    } else {
        4096
    };
    PAGE.store(n, std::sync::atomic::Ordering::Relaxed);
    n
}

fn file_len(fd: i32) -> Option<u64> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_size < 0 {
        return None;
    }
    Some(st.st_size as u64)
}

struct MappedRange {
    ptr: *mut libc::c_void,
    len: usize,
    delta: usize,
}

impl Drop for MappedRange {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr, self.len);
        }
    }
}

impl MappedRange {
    fn bytes(&self, needed: usize) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr.cast::<u8>().add(self.delta), needed) }
    }

    fn bytes_mut(&mut self, needed: usize) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr.cast::<u8>().add(self.delta), needed) }
    }
}

/// Map `[offset, offset + len)` of `fd`. The kernel requires a page-aligned
/// offset, so the mapping starts on the previous page and `delta` skips the pad.
fn map_file_range(fd: i32, offset: usize, len: usize, prot: i32) -> Option<MappedRange> {
    if len == 0 {
        return None;
    }
    let page = page_size();
    let aligned = offset & !(page - 1);
    let delta = offset - aligned;
    let map_len = delta.checked_add(len)?;
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            map_len,
            prot,
            libc::MAP_SHARED,
            fd,
            aligned as libc::off_t,
        )
    };
    if ptr == libc::MAP_FAILED {
        return None;
    }
    Some(MappedRange {
        ptr,
        len: map_len,
        delta,
    })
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
    let mapped = map_file_range(guard.fd.as_raw_fd(), offset, needed, libc::PROT_READ)?;
    let out = f(mapped.bytes(needed), spec);
    drop(mapped);
    Some(out)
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
    let mut mapped =
        map_file_range(guard.fd.as_raw_fd(), offset, needed, libc::PROT_READ | libc::PROT_WRITE)?;
    let out = f(mapped.bytes_mut(needed), spec);
    drop(mapped);
    Some(out)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_span_is_page_aligned() {
        let page = 4096usize;
        let offset = page + 128;
        let len = 64;
        let aligned = offset & !(page - 1);
        assert_eq!(aligned, page);
        assert_eq!(offset - aligned + len, 192);
    }

    #[test]
    fn write_sealed_pool_stays_readable() {
        let fd = rustix::fs::memfd_create(
            c"gefach-shm-test",
            rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
        )
        .unwrap();
        let raw = fd.as_raw_fd();
        assert_eq!(unsafe { libc::ftruncate(raw, 8192) }, 0);
        {
            let mut mapped =
                map_file_range(raw, 0, 8192, libc::PROT_READ | libc::PROT_WRITE).unwrap();
            mapped.bytes_mut(8192).fill(0x5a);
        }
        rustix::fs::fcntl_add_seals(
            &fd,
            rustix::fs::SealFlags::SHRINK
                | rustix::fs::SealFlags::GROW
                | rustix::fs::SealFlags::WRITE
                | rustix::fs::SealFlags::SEAL,
        )
        .unwrap();
        assert!(map_file_range(raw, 100, 16, libc::PROT_READ | libc::PROT_WRITE).is_none());
        let pool = ShmPoolMapping::new(fd, 8192).unwrap();
        let view = map_file_range(pool.fd.as_raw_fd(), 4000, 32, libc::PROT_READ).unwrap();
        assert!(view.bytes(32).iter().all(|b| *b == 0x5a));
    }
}
