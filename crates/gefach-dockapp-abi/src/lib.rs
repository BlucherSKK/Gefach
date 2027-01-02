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
//! Stable in-process C ABI and pixel helpers for `gefach-dockapp-*` modules.

pub mod canvas;
pub mod i18n;
pub mod pzdc;

use std::ffi::c_void;

pub const GEFACH_DOCKAPP_ABI_VERSION: u32 = 2;
pub const GEFACH_DOCKAPP_SYMBOL: &[u8] = b"gefach_dockapp_descriptor\0";

pub const DOCKAPP_POINTER_MOVE_GLOBAL: u32 = 0;
pub const DOCKAPP_POINTER_CLICK: u32 = 1;
pub const DOCKAPP_POINTER_SCROLL: u32 = 2;

pub const DOCKAPP_BUTTON_LEFT: u32 = 1;
pub const DOCKAPP_BUTTON_RIGHT: u32 = 2;
pub const DOCKAPP_BUTTON_MIDDLE: u32 = 3;

pub const DOCKAPP_JUSTIFY_LEFT: u32 = 0;
pub const DOCKAPP_JUSTIFY_CENTER: u32 = 1;
pub const DOCKAPP_JUSTIFY_RIGHT: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DockappRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl DockappRgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r,
            g,
            b,
            a,
        }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r,
            g,
            b,
            a: 255,
        }
    }

    pub const fn to_rgb24(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub const fn from_rgb24(v: u32, a: u8) -> Self {
        Self {
            r: ((v >> 16) & 0xff) as u8,
            g: ((v >> 8) & 0xff) as u8,
            b: (v & 0xff) as u8,
            a,
        }
    }

    pub fn lighten(self, delta: u8) -> Self {
        Self::new(
            self.r.saturating_add(delta),
            self.g.saturating_add(delta),
            self.b.saturating_add(delta),
            self.a,
        )
    }

    pub fn darken(self, delta: u8) -> Self {
        Self::new(
            self.r.saturating_sub(delta),
            self.g.saturating_sub(delta),
            self.b.saturating_sub(delta),
            self.a,
        )
    }

    pub fn luminance(self) -> u8 {
        ((u16::from(self.r) * 77 + u16::from(self.g) * 150 + u16::from(self.b) * 29) >> 8) as u8
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DockappStyle {
    pub bg_color: DockappRgba,
    pub font_color: DockappRgba,
    pub border_color: DockappRgba,
    pub font_size: f32,
    pub tile_size: u32,
}

impl Default for DockappStyle {
    fn default() -> Self {
        Self {
            bg_color: DockappRgba::rgb(0x2e, 0x34, 0x40),
            font_color: DockappRgba::rgb(0xec, 0xef, 0xf4),
            border_color: DockappRgba::rgb(0x5e, 0x81, 0xac),
            font_size: 10.0,
            tile_size: 64,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DockappParam {
    pub key_ptr: *const u8,
    pub key_len: usize,
    pub val_ptr: *const u8,
    pub val_len: usize,
}

impl DockappParam {
    /// # Safety
    /// Caller must ensure `key_ptr`/`key_len` describe valid UTF-8 bytes when non-null.
    pub unsafe fn key(&self) -> &str {
        if self.key_ptr.is_null() || self.key_len == 0 {
            return "";
        }
        let slice = unsafe { std::slice::from_raw_parts(self.key_ptr, self.key_len) };
        std::str::from_utf8(slice).unwrap_or("")
    }

    /// # Safety
    /// Caller must ensure `val_ptr`/`val_len` describe valid UTF-8 bytes when non-null.
    pub unsafe fn val(&self) -> &str {
        if self.val_ptr.is_null() || self.val_len == 0 {
            return "";
        }
        let slice = unsafe { std::slice::from_raw_parts(self.val_ptr, self.val_len) };
        std::str::from_utf8(slice).unwrap_or("")
    }
}

/// Look up a parameter value by case-insensitive key.
///
/// # Safety
/// Every `DockappParam` in `params` must have valid pointers and lengths.
pub unsafe fn find_param<'a>(params: &'a [DockappParam], key: &str) -> Option<&'a str> {
    for p in params {
        let k = unsafe { p.key() };
        if k.eq_ignore_ascii_case(key) {
            return Some(unsafe { p.val() });
        }
    }
    None
}

/// Parse a hex integer string (`0x14161A`, `#14161A`, or `14161A`) into a `u32`.
pub fn parse_hex_u32(raw: &str) -> Option<u32> {
    let s = raw.trim();
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .or_else(|| s.strip_prefix('#'))
        .unwrap_or(s);
    if hex.is_empty() || hex.len() > 8 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Compute `(bg_rgb24 + (offset & 0xFFFFFF)) & 0xFFFFFF`, wrapping overflow back to `0x000000`.
#[inline]
pub const fn add_hex_offset_wrap24(bg: DockappRgba, offset: u32) -> DockappRgba {
    let sum = bg.to_rgb24().wrapping_add(offset & 0x00ff_ffff) & 0x00ff_ffff;
    DockappRgba::from_rgb24(sum, bg.a)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct DockappPointerEvent {
    pub kind: u32,
    pub button: u32,
    pub local_x: f32,
    pub local_y: f32,
    pub global_x: f32,
    pub global_y: f32,
    pub tile_x: f32,
    pub tile_y: f32,
    pub tile_size: f32,
    pub scroll_y: f32,
}

pub type TaskOutputFn = extern "C" fn(out_ctx: *mut c_void, data_ptr: *const u8, data_len: usize);
pub type WorkerTaskFn =
    extern "C" fn(task_data: *mut c_void, out_ctx: *mut c_void, emit: TaskOutputFn);
pub type WorkerDropFn = extern "C" fn(task_data: *mut c_void);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HostApi {
    pub host_ctx: *mut c_void,
    pub submit_task: extern "C" fn(
        host_ctx: *mut c_void,
        task_id: u64,
        task_data: *mut c_void,
        run: WorkerTaskFn,
        drop_data: WorkerDropFn,
    ) -> bool,
    pub draw_text: extern "C" fn(
        host_ctx: *mut c_void,
        rgba_buf: *mut u8,
        buf_w: u32,
        buf_h: u32,
        text_ptr: *const u8,
        text_len: usize,
        x: f32,
        y: f32,
        max_w: f32,
        height: f32,
        px_size: f32,
        color: DockappRgba,
        justify: u32,
    ),
    pub lookup_icon: extern "C" fn(
        host_ctx: *mut c_void,
        name_ptr: *const u8,
        name_len: usize,
        size: u32,
        out_rgba: *mut u8,
    ) -> bool,
    pub request_redraw: extern "C" fn(host_ctx: *mut c_void),
}

impl HostApi {
    pub fn draw_text_str(
        &self,
        rgba_buf: &mut [u8],
        buf_w: u32,
        buf_h: u32,
        text: &str,
        x: f32,
        y: f32,
        max_w: f32,
        height: f32,
        px_size: f32,
        color: DockappRgba,
        justify: u32,
    ) {
        let need = (buf_w as usize).saturating_mul(buf_h as usize).saturating_mul(4);
        if rgba_buf.len() < need || text.is_empty() {
            return;
        }
        (self.draw_text)(
            self.host_ctx,
            rgba_buf.as_mut_ptr(),
            buf_w,
            buf_h,
            text.as_ptr(),
            text.len(),
            x,
            y,
            max_w,
            height,
            px_size,
            color,
            justify,
        );
    }

    pub fn lookup_icon_rgba(&self, name: &str, size: u32) -> Option<Vec<u8>> {
        if name.is_empty() || size == 0 || size > 256 {
            return None;
        }
        let need = (size as usize).checked_mul(size as usize)?.checked_mul(4)?;
        let mut out = vec![0u8; need];
        let ok =
            (self.lookup_icon)(self.host_ctx, name.as_ptr(), name.len(), size, out.as_mut_ptr());
        ok.then_some(out)
    }

    pub fn submit_boxed_task<T: Send + 'static, F>(&self, task_id: u64, work: F) -> bool
    where
        F: FnOnce(&mut dyn FnMut(&[u8])) + Send + 'static,
    {
        struct BoxedTask<F> {
            work: Option<F>,
        }
        extern "C" fn run_cb<F>(task_data: *mut c_void, out_ctx: *mut c_void, emit: TaskOutputFn)
        where
            F: FnOnce(&mut dyn FnMut(&[u8])) + Send + 'static,
        {
            if task_data.is_null() {
                return;
            }
            let boxed = unsafe { &mut *(task_data as *mut BoxedTask<F>) };
            if let Some(work) = boxed.work.take() {
                let mut emitter = |bytes: &[u8]| {
                    emit(out_ctx, bytes.as_ptr(), bytes.len());
                };
                work(&mut emitter);
            }
        }
        extern "C" fn drop_cb<F>(task_data: *mut c_void) {
            if !task_data.is_null() {
                unsafe {
                    drop(Box::from_raw(task_data as *mut BoxedTask<F>));
                }
            }
        }
        let raw = Box::into_raw(Box::new(BoxedTask {
            work: Some(work),
        })) as *mut c_void;
        (self.submit_task)(self.host_ctx, task_id, raw, run_cb::<F>, drop_cb::<F>)
    }
}

pub type DockappSetPzdcModeFn = extern "C" fn(
    instance: *mut c_void,
    active: bool,
    texture_ptr: *const u8,
    texture_width: u32,
    texture_height: u32,
    texture_stride: u32,
);

#[repr(C)]
pub struct DockappDescriptor {
    pub abi_version: u32,
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub version_ptr: *const u8,
    pub version_len: usize,
    pub tick_interval_ms: u32,
    pub create: extern "C" fn(
        host: HostApi,
        style: DockappStyle,
        params_ptr: *const DockappParam,
        params_len: usize,
    ) -> *mut c_void,
    pub destroy: extern "C" fn(instance: *mut c_void),
    pub update_style: extern "C" fn(instance: *mut c_void, style: DockappStyle),
    pub tick: extern "C" fn(instance: *mut c_void, now_ms: u64) -> bool,
    pub on_task_result: extern "C" fn(
        instance: *mut c_void,
        task_id: u64,
        data_ptr: *const u8,
        data_len: usize,
    ) -> bool,
    pub on_pointer: extern "C" fn(instance: *mut c_void, event: DockappPointerEvent) -> bool,
    pub render: extern "C" fn(instance: *mut c_void, out_rgba: *mut u8, width: u32, height: u32),
    pub set_pzdc_mode: DockappSetPzdcModeFn,
}

// Descriptor holds static pointers and pure function pointers.
unsafe impl Sync for DockappDescriptor {}

pub type DescriptorFn = extern "C" fn() -> *const DockappDescriptor;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_offset_wraps_around_24bit_rgb() {
        assert_eq!(
            add_hex_offset_wrap24(DockappRgba::new(0xff, 0xff, 0xfe, 0xee), 0x00_0001),
            DockappRgba::new(0xff, 0xff, 0xff, 0xee)
        );
        assert_eq!(
            add_hex_offset_wrap24(DockappRgba::new(0xff, 0xff, 0xff, 0xff), 0x00_0001),
            DockappRgba::new(0x00, 0x00, 0x00, 0xff)
        );
        assert_eq!(
            add_hex_offset_wrap24(DockappRgba::new(0xff, 0xff, 0xfe, 0xff), 0x00_0002),
            DockappRgba::new(0x00, 0x00, 0x00, 0xff)
        );
        assert_eq!(
            add_hex_offset_wrap24(DockappRgba::rgb(0x20, 0x20, 0x20), 0x10_1010),
            DockappRgba::rgb(0x30, 0x30, 0x30)
        );
        assert_eq!(
            add_hex_offset_wrap24(DockappRgba::rgb(0x20, 0x20, 0x20), 0xf0_f0f0),
            DockappRgba::rgb(0x11, 0x11, 0x10)
        );
        assert_eq!(
            add_hex_offset_wrap24(DockappRgba::rgb(0x3a, 0x5f, 0x9c), 0),
            DockappRgba::rgb(0x3a, 0x5f, 0x9c)
        );
    }

    #[test]
    fn parse_hex_u32_handles_prefixes_and_rejects_garbage() {
        assert_eq!(parse_hex_u32("0x14161A"), Some(0x14161a));
        assert_eq!(parse_hex_u32("#000001"), Some(1));
        assert_eq!(parse_hex_u32("f0eeea"), Some(0xf0eeea));
        assert_eq!(parse_hex_u32(""), None);
        assert_eq!(parse_hex_u32("xyz"), None);
        assert_eq!(parse_hex_u32("0x123456789"), None);
    }

    #[test]
    fn canvas_primitives_stay_within_bounds() {
        let mut buf = vec![0u8; 8 * 8 * 4];
        let mut c = canvas::Canvas::new(&mut buf, 8, 8);
        c.clear(DockappRgba::rgb(10, 20, 30));
        c.fill_rect(-5, -5, 20, 20, DockappRgba::rgb(40, 50, 60));
        c.fill_vgradient(0, 0, 8, 8, DockappRgba::rgb(0, 0, 0), DockappRgba::rgb(255, 255, 255));
        c.draw_bevel_inset(0, 0, 8, 8, DockappRgba::rgb(255, 255, 255), DockappRgba::rgb(0, 0, 0));
        c.draw_circle(4.0, 4.0, 3.0, 1.0, DockappRgba::rgb(255, 0, 0));
        c.fill_ellipse(4.0, 4.0, 2.0, 3.0, DockappRgba::rgb(0, 255, 0));
        c.draw_line(-2.0, -2.0, 12.0, 12.0, 1.0, DockappRgba::rgb(0, 0, 255));
        c.draw_7seg_digit(1, 1, 5, 6, 8, DockappRgba::rgb(255, 255, 0));
        assert!(buf.iter().any(|&b| b != 0));
    }
}
