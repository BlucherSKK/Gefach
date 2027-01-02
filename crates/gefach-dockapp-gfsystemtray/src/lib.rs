// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfsystemtray` — `wmsystemtray`-style SNI tray.
//!
//! The tile uses the same flat `dockapp.bg` and inset bevel as the other dockapps.
//! At most four icons are drawn, in a 2×2 grid from the top left; the rest are clipped.
//! Icons follow Waybar's tray: theme name (and `IconThemePath`), then `IconPixmap`.

mod sni;

use gefach_dockapp_abi::pzdc::PzdcState;
use std::ffi::c_void;
use std::process::Command;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::i18n;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_BUTTON_MIDDLE, DOCKAPP_BUTTON_RIGHT, DOCKAPP_JUSTIFY_CENTER,
    DOCKAPP_POINTER_CLICK, DockappDescriptor, DockappParam, DockappPointerEvent, DockappStyle,
    GEFACH_DOCKAPP_ABI_VERSION, HostApi, find_param,
};
use sni::{
    Raster, TrayEntry, decode_poll, encode_items, encode_watcher_failure, query_sni_items,
    scale_nearest, shown_entries, slot_at, slot_rect,
};

const MOD_NAME: &[u8] = b"gfsystemtray";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};

const TASK_POLL_SNI: u64 = 1;
const TASK_ACTIVATE: u64 = 2;

struct GfSystemTray {
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    lang: &'static str,
    items: Vec<TrayEntry>,
    dummy: bool,
    in_flight: bool,
}

impl GfSystemTray {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let font = self.style.font_color;
        let previous = self.items.clone();
        let ok = if self.dummy {
            self.host.submit_boxed_task::<(), _>(TASK_POLL_SNI, |emit| {
                emit(&encode_items(&[]));
            })
        } else {
            self.host.submit_boxed_task::<(), _>(TASK_POLL_SNI, move |emit| {
                match query_sni_items(font, &previous) {
                    Some(items) => emit(&encode_items(&items)),
                    None => emit(&encode_watcher_failure()),
                }
            })
        };
        if !ok {
            self.in_flight = false;
        }
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let _lang = i18n::phrases(self.lang).id;
        let bg = self.style.bg_color;
        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let shown = shown_entries(&self.items);
        let mut letters: Vec<(i32, i32, i32, String)> = Vec::new();
        for (slot, entry) in shown.iter().enumerate() {
            let Some((sx, sy, cell)) = slot_rect(wi.min(hi), slot) else {
                continue;
            };
            let icon_px = (cell - 2).max(4) as u32;
            let origin_x = sx + (cell - icon_px as i32) / 2;
            let origin_y = sy + (cell - icon_px as i32) / 2;
            if let Some(rgba) = self.icon_rgba(entry, icon_px) {
                c.blit_rgba(&rgba, icon_px, icon_px, origin_x, origin_y);
            } else {
                let ch = entry
                    .title
                    .chars()
                    .next()
                    .map(|ch| ch.to_ascii_uppercase().to_string())
                    .unwrap_or_else(|| "?".to_string());
                letters.push((origin_x, origin_y, icon_px as i32, ch));
            }
        }
        drop(c);

        let fg = self.style.font_color;
        for (x, y, size, label) in letters {
            self.host.draw_text_str(
                buf,
                w,
                h,
                &label,
                x as f32,
                y as f32,
                size as f32,
                size as f32,
                (size as f32 * 0.7).clamp(6.0, 28.0),
                fg,
                DOCKAPP_JUSTIFY_CENTER,
            );
        }
    }

    fn icon_rgba(&self, entry: &TrayEntry, size: u32) -> Option<Vec<u8>> {
        let base = if !entry.icon_name.is_empty() {
            self.host.lookup_icon_rgba(&entry.icon_name, size)
        } else {
            None
        };
        let mut base = base.or_else(|| scale_raster(&entry.pixmap, size));
        if base.is_none() {
            base = self.host.lookup_icon_rgba("image-missing", size);
        }
        let mut base = base?;
        if let Some(overlay) = self.overlay_rgba(entry, (size / 2).max(1)) {
            blit_corner(&mut base, size, &overlay);
        }
        Some(base)
    }

    fn overlay_rgba(&self, entry: &TrayEntry, size: u32) -> Option<Vec<u8>> {
        if !entry.overlay_name.is_empty() {
            if let Some(rgba) = self.host.lookup_icon_rgba(&entry.overlay_name, size) {
                return Some(rgba);
            }
        }
        scale_raster(&entry.overlay, size)
    }
}

fn scale_raster(raster: &Raster, size: u32) -> Option<Vec<u8>> {
    if raster.is_empty() || size == 0 {
        return None;
    }
    Some(scale_nearest(&raster.rgba, raster.w, raster.h, size, size))
}

fn blit_corner(dst: &mut [u8], dst_side: u32, src: &[u8]) {
    let side = dst_side as usize;
    let src_side = (src.len() / 4).isqrt();
    if src_side == 0 || dst.len() < side * side * 4 {
        return;
    }
    let ox = side.saturating_sub(src_side);
    let oy = side.saturating_sub(src_side);
    for y in 0..src_side {
        for x in 0..src_side {
            if ox + x >= side || oy + y >= side {
                continue;
            }
            let si = (y * src_side + x) * 4;
            let di = ((oy + y) * side + (ox + x)) * 4;
            let sa = src[si + 3] as u32;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            } else {
                let inv = 255 - sa;
                for c in 0..3 {
                    dst[di + c] = (src[si + c] as u32 + (dst[di + c] as u32 * inv + 127) / 255)
                        .min(255) as u8;
                }
                dst[di + 3] = (sa + (dst[di + 3] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

extern "C" fn create(
    host: HostApi,
    style: DockappStyle,
    params_ptr: *const DockappParam,
    params_len: usize,
) -> *mut c_void {
    let params = if params_ptr.is_null() || params_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(params_ptr, params_len) }
    };
    let dummy = unsafe { find_param(params, "backend") }
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("dummy"));
    let mut inst = Box::new(GfSystemTray {
        pzdc: PzdcState::new(),
        host,
        style,
        lang: unsafe { i18n::lang_from_params(params) },
        items: Vec::new(),
        dummy,
        in_flight: false,
    });
    inst.submit_poll();
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfSystemTray));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            (*(instance as *mut GfSystemTray)).style = style;
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfSystemTray) };
    inst.submit_poll();
    false
}

extern "C" fn on_task_result(
    instance: *mut c_void,
    task_id: u64,
    data_ptr: *const u8,
    data_len: usize,
) -> bool {
    if instance.is_null() || task_id != TASK_POLL_SNI {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfSystemTray) };
    inst.in_flight = false;
    let bytes = if data_ptr.is_null() || data_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data_ptr, data_len) }
    };
    // A failed watcher read, or a truncated payload, must not clear live icons.
    let Some(next) = decode_poll(bytes) else {
        return false;
    };
    if next != inst.items {
        inst.items = next;
        true
    } else {
        false
    }
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() || event.kind != DOCKAPP_POINTER_CLICK {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfSystemTray) };
    let tile = inst.style.tile_size.max(1) as i32;
    let Some(slot) = slot_at(tile, event.local_x as i32, event.local_y as i32) else {
        return false;
    };
    let shown = shown_entries(&inst.items);
    let Some(entry) = shown.get(slot) else {
        return false;
    };
    let service = entry.service.clone();
    let path = entry.path.clone();
    let method = match event.button {
        DOCKAPP_BUTTON_RIGHT => "org.kde.StatusNotifierItem.ContextMenu",
        DOCKAPP_BUTTON_MIDDLE => "org.kde.StatusNotifierItem.SecondaryActivate",
        DOCKAPP_BUTTON_LEFT => "org.kde.StatusNotifierItem.Activate",
        _ => return false,
    };
    if inst.dummy {
        return false;
    }
    let gx = event.global_x.round() as i32;
    let gy = event.global_y.round() as i32;
    inst.host.submit_boxed_task::<(), _>(TASK_ACTIVATE, move |_emit| {
        let _ = Command::new("dbus-send")
            .args([
                "--session",
                &format!("--dest={service}"),
                &path,
                method,
                &format!("int32:{gx}"),
                &format!("int32:{gy}"),
            ])
            .status();
    });
    false
}

extern "C" fn render(instance: *mut c_void, out_rgba: *mut u8, width: u32, height: u32) {
    if instance.is_null() || out_rgba.is_null() || width == 0 || height == 0 {
        return;
    }
    let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let buf = unsafe { std::slice::from_raw_parts_mut(out_rgba, len) };
    let inst = unsafe { &*(instance as *const GfSystemTray) };
    if inst.pzdc.render_into(buf, width, height) {
        return;
    }
    inst.render_into(buf, width, height);
}

extern "C" fn set_pzdc_mode(
    instance: *mut c_void,
    active: bool,
    texture_ptr: *const u8,
    texture_width: u32,
    texture_height: u32,
    texture_stride: u32,
) {
    if instance.is_null() {
        return;
    }
    let inst = unsafe { &mut *(instance as *mut GfSystemTray) };
    unsafe {
        inst.pzdc.set_mode(active, texture_ptr, texture_width, texture_height, texture_stride);
    }
}

static DESCRIPTOR: DockappDescriptor = DockappDescriptor {
    abi_version: GEFACH_DOCKAPP_ABI_VERSION,
    name_ptr: MOD_NAME.as_ptr(),
    name_len: MOD_NAME.len(),
    version_ptr: MOD_VERSION.as_ptr(),
    version_len: MOD_VERSION.len(),
    tick_interval_ms: 2000,
    create,
    destroy,
    update_style,
    tick,
    on_task_result,
    on_pointer,
    render,
    set_pzdc_mode,
};

#[unsafe(no_mangle)]
pub extern "C" fn gefach_dockapp_descriptor() -> *const DockappDescriptor {
    &DESCRIPTOR
}
