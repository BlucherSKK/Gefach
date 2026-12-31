// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfsystemtray` — `wmsystemtray`-inspired SNI tray dockapp.
//!
//! Stores hex offsets rather than absolute gradient colors and computes each
//! endpoint as `(bg_rgb24 + offset) & 0xFFFFFF` (overflow wraps to `0x000000`).

use std::ffi::c_void;
use std::process::Command;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_BUTTON_MIDDLE, DOCKAPP_BUTTON_RIGHT, DOCKAPP_JUSTIFY_CENTER,
    DOCKAPP_POINTER_CLICK, DockappDescriptor, DockappParam, DockappPointerEvent, DockappRgba,
    DockappStyle, GEFACH_DOCKAPP_ABI_VERSION, HostApi, add_hex_offset_wrap24, find_param,
    parse_hex_u32,
};

const MOD_NAME: &[u8] = b"gfsystemtray";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};

const DEFAULT_START_OFFSET: u32 = 0x14_161a;
const DEFAULT_END_OFFSET: u32 = 0xf0_eeea;
const TASK_POLL_SNI: u64 = 1;
const TASK_ACTIVATE: u64 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayEntry {
    service: String,
    path: String,
    icon_name: String,
    title: String,
}

fn query_sni_items() -> Vec<TrayEntry> {
    let Ok(out) = Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply=literal",
            "--reply-timeout=300",
            "--dest=org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.freedesktop.DBus.Properties.Get",
            "string:org.kde.StatusNotifierWatcher",
            "string:RegisteredStatusNotifierItems",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut items = Vec::new();
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '"' | ',' | '[' | ']'));
        if !cleaned.contains('/') || cleaned.len() < 4 {
            continue;
        }
        let Some((service, path)) = cleaned.split_once('/') else {
            continue;
        };
        let path = format!("/{path}");
        let icon_name = query_sni_prop(service, &path, "IconName").unwrap_or_default();
        let title = query_sni_prop(service, &path, "Title").unwrap_or_else(|| service.to_string());
        items.push(TrayEntry {
            service: service.to_string(),
            path,
            icon_name,
            title,
        });
        if items.len() >= 16 {
            break;
        }
    }
    items
}

fn query_sni_prop(service: &str, path: &str, prop: &str) -> Option<String> {
    let out = Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply=literal",
            "--reply-timeout=200",
            &format!("--dest={service}"),
            path,
            "org.freedesktop.DBus.Properties.Get",
            "string:org.kde.StatusNotifierItem",
            &format!("string:{prop}"),
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let val = text.trim();
    let val = val.strip_prefix("variant").map(str::trim).unwrap_or(val);
    let val = val.strip_prefix("string").map(str::trim).unwrap_or(val);
    let val = val.trim_matches('"').trim();
    (!val.is_empty()).then(|| val.to_string())
}

fn encode_items(items: &[TrayEntry]) -> Vec<u8> {
    let mut out = String::new();
    for item in items {
        out.push_str(&item.service.replace(['\t', '\n'], ""));
        out.push('\t');
        out.push_str(&item.path.replace(['\t', '\n'], ""));
        out.push('\t');
        out.push_str(&item.icon_name.replace(['\t', '\n'], ""));
        out.push('\t');
        out.push_str(&item.title.replace(['\t', '\n'], ""));
        out.push('\n');
    }
    out.into_bytes()
}

fn decode_items(data: &[u8]) -> Vec<TrayEntry> {
    let text = String::from_utf8_lossy(data);
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(4, '\t');
        let (Some(service), Some(path), Some(icon_name), Some(title)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !service.is_empty() && !path.is_empty() {
            out.push(TrayEntry {
                service: service.to_string(),
                path: path.to_string(),
                icon_name: icon_name.to_string(),
                title: title.to_string(),
            });
        }
    }
    out
}

pub fn gradient_colors(
    bg: DockappRgba,
    start_offset: u32,
    end_offset: u32,
) -> (DockappRgba, DockappRgba) {
    (add_hex_offset_wrap24(bg, start_offset), add_hex_offset_wrap24(bg, end_offset))
}

struct GfSystemTray {
    host: HostApi,
    style: DockappStyle,
    /// Hex offsets added to `style.bg_color` with 24-bit wrap-around.
    start_offset: u32,
    end_offset: u32,
    items: Vec<TrayEntry>,
    page: usize,
    dummy: bool,
    in_flight: bool,
}

impl GfSystemTray {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let ok = if self.dummy {
            self.host.submit_boxed_task::<(), _>(TASK_POLL_SNI, |emit| {
                emit(&[]);
            })
        } else {
            self.host.submit_boxed_task::<(), _>(TASK_POLL_SNI, |emit| {
                let items = query_sni_items();
                emit(&encode_items(&items));
            })
        };
        if !ok {
            self.in_flight = false;
        }
    }

    fn page_count(&self) -> usize {
        self.items.len().div_ceil(4).max(1)
    }

    fn layout(&self, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let pad = 3;
        let bar_h = 11.min((h / 4).max(8));
        let grid_h = (h - pad * 3 - bar_h).max(12);
        let cell_w = ((w - pad * 3) / 2).max(6);
        let cell_h = ((grid_h - pad) / 2).max(6);
        (pad, bar_h, cell_w, cell_h)
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let (top_col, bot_col) =
            gradient_colors(self.style.bg_color, self.start_offset, self.end_offset);

        let mut c = Canvas::new(buf, w, h);
        c.fill_vgradient(0, 0, wi, hi, top_col, bot_col);
        c.draw_bevel_inset(
            0,
            0,
            wi,
            hi,
            self.style.bg_color.lighten(45),
            self.style.bg_color.darken(45),
        );

        let (pad, bar_h, cell_w, cell_h) = self.layout(wi, hi);
        let icon_px = cell_w.min(cell_h).saturating_sub(2).max(6) as u32;
        let page = self.page.min(self.page_count() - 1);
        let base_idx = page * 4;
        let mut fallback_labels: Vec<(f32, f32, String)> = Vec::new();

        for slot in 0..4usize {
            let col = (slot % 2) as i32;
            let row = (slot / 2) as i32;
            let cx = pad + col * (cell_w + pad);
            let cy = pad + row * (cell_h + pad);
            c.fill_rect(cx, cy, cell_w, cell_h, DockappRgba::new(0x00, 0x00, 0x00, 0x45));
            c.draw_bevel_inset(
                cx,
                cy,
                cell_w,
                cell_h,
                DockappRgba::new(0xff, 0xff, 0xff, 0x38),
                DockappRgba::new(0x00, 0x00, 0x00, 0x70),
            );
            if let Some(entry) = self.items.get(base_idx + slot) {
                let icon_name = if entry.icon_name.is_empty() {
                    &entry.title
                } else {
                    &entry.icon_name
                };
                if let Some(rgba) = self.host.lookup_icon_rgba(icon_name, icon_px) {
                    let ix = cx + (cell_w - icon_px as i32) / 2;
                    let iy = cy + (cell_h - icon_px as i32) / 2;
                    c.blit_rgba(&rgba, icon_px, icon_px, ix, iy);
                } else {
                    let ch = entry
                        .title
                        .chars()
                        .next()
                        .map(|ch| ch.to_ascii_uppercase().to_string())
                        .unwrap_or_else(|| "?".to_string());
                    fallback_labels.push((cx as f32, cy as f32, ch));
                }
            }
        }

        // Bottom paging bar
        let bar_y = hi - bar_h - 1;
        c.fill_rect(2, bar_y, wi - 4, bar_h, DockappRgba::new(0x00, 0x00, 0x00, 0x60));
        let fg = self.style.font_color;
        let px = (bar_h as f32 * 0.8).clamp(6.0, 12.0);
        drop(c);

        for (fx, fy, label) in fallback_labels {
            self.host.draw_text_str(
                buf,
                w,
                h,
                &label,
                fx,
                fy,
                cell_w as f32,
                cell_h as f32,
                (cell_h as f32 * 0.6).clamp(6.0, 16.0),
                fg,
                DOCKAPP_JUSTIFY_CENTER,
            );
        }

        let label = format!("< {}/{} >", page + 1, self.page_count());
        self.host.draw_text_str(
            buf,
            w,
            h,
            &label,
            2.0,
            bar_y as f32,
            (wi - 4) as f32,
            bar_h as f32,
            px,
            fg,
            DOCKAPP_JUSTIFY_CENTER,
        );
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
    let start_offset = unsafe {
        find_param(params, "gradient-start-offset")
            .or_else(|| find_param(params, "offset-top"))
            .or_else(|| find_param(params, "start-offset"))
    }
    .and_then(parse_hex_u32)
    .unwrap_or(DEFAULT_START_OFFSET);
    let end_offset = unsafe {
        find_param(params, "gradient-end-offset")
            .or_else(|| find_param(params, "offset-bottom"))
            .or_else(|| find_param(params, "end-offset"))
    }
    .and_then(parse_hex_u32)
    .unwrap_or(DEFAULT_END_OFFSET);

    let dummy = unsafe { find_param(params, "backend") }
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("dummy"));
    let mut inst = Box::new(GfSystemTray {
        host,
        style,
        start_offset,
        end_offset,
        items: Vec::new(),
        page: 0,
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
    let next = decode_items(bytes);
    if next != inst.items {
        inst.items = next;
        inst.page = inst.page.min(inst.page_count() - 1);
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
    let wi = inst.style.tile_size.max(1) as i32;
    let hi = wi;
    let (pad, bar_h, cell_w, cell_h) = inst.layout(wi, hi);
    let lx = event.local_x as i32;
    let ly = event.local_y as i32;
    let bar_y = hi - bar_h - 1;
    if ly >= bar_y {
        let pages = inst.page_count();
        if lx < wi / 2 {
            inst.page = if inst.page == 0 {
                pages - 1
            } else {
                inst.page - 1
            };
        } else {
            inst.page = (inst.page + 1) % pages;
        }
        return true;
    }
    let col = if lx < pad + cell_w + pad / 2 {
        0
    } else {
        1
    };
    let row = if ly < pad + cell_h + pad / 2 {
        0
    } else {
        1
    };
    let slot = inst.page * 4 + row * 2 + col;
    if let Some(entry) = inst.items.get(slot).cloned() {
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
                    &format!("--dest={}", entry.service),
                    &entry.path,
                    method,
                    &format!("int32:{gx}"),
                    &format!("int32:{gy}"),
                ])
                .status();
        });
    }
    false
}

extern "C" fn render(instance: *mut c_void, out_rgba: *mut u8, width: u32, height: u32) {
    if instance.is_null() || out_rgba.is_null() || width == 0 || height == 0 {
        return;
    }
    let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let buf = unsafe { std::slice::from_raw_parts_mut(out_rgba, len) };
    let inst = unsafe { &*(instance as *const GfSystemTray) };
    inst.render_into(buf, width, height);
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
};

#[unsafe(no_mangle)]
pub extern "C" fn gefach_dockapp_descriptor() -> *const DockappDescriptor {
    &DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_uses_wrapping_hex_offset_from_bg() {
        let (top, bot) = gradient_colors(DockappRgba::rgb(0xff, 0xff, 0xfe), 0x00_0002, 0x00_0001);
        assert_eq!(top, DockappRgba::rgb(0x00, 0x00, 0x00));
        assert_eq!(bot, DockappRgba::rgb(0xff, 0xff, 0xff));
    }
}
