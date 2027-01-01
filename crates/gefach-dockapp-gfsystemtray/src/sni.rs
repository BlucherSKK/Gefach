// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! StatusNotifierItem icons the way Waybar's tray loads them.
//!
//! Waybar (`src/modules/sni/item.cpp`) skips `Status=Passive`, and for the rest:
//! a `NeedsAttention` item prefers its attention icon; a name is a theme icon,
//! an absolute file, or a file under `IconThemePath` (`hicolor/<size>/<context>/`,
//! then the directory itself; symbolic PNG is tinted); if that misses, the largest
//! `IconPixmap` (ARGB32, bytes A,R,G,B) is used; an overlay is drawn at half size
//! in the bottom-right corner.
//!
//! A failed `GetAll` or a name that only briefly leaves the watcher does not
//! drop the icon: the last snapshot stays while that bus name still has an owner.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gefach_dockapp_abi::DockappRgba;
use serde_json::Value;

pub const MAX_SHOWN: usize = 4;
/// Successful watcher snapshots that may omit a still-owned item before it is dropped.
pub const ABSENT_GRACE: u8 = 3;
const MAX_QUERIED: usize = 32;
const MAX_PIXMAP: u32 = 96;
const MAX_ICON_FILE: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Raster {
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0 || self.rgba.len() < (self.w as usize) * (self.h as usize) * 4
    }
}

impl Default for Raster {
    fn default() -> Self {
        Self {
            w: 0,
            h: 0,
            rgba: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayEntry {
    pub service: String,
    pub path: String,
    pub title: String,
    pub icon_name: String,
    pub pixmap: Raster,
    pub overlay_name: String,
    pub overlay: Raster,
    pub passive: bool,
    /// Consecutive successful watcher reads that did not list this item.
    pub absent_polls: u8,
}

/// One registered id from a successful watcher read.
pub enum Listed {
    Fresh(TrayEntry),
    /// Still registered, but `GetAll` failed. Keep the previous snapshot.
    Unreadable {
        service: String,
        path: String,
    },
    /// Registered id whose bus name no longer has an owner.
    Gone {
        service: String,
        path: String,
    },
}

impl Listed {
    fn service(&self) -> &str {
        match self {
            Self::Fresh(entry) => &entry.service,
            Self::Unreadable {
                service,
                ..
            }
            | Self::Gone {
                service,
                ..
            } => service,
        }
    }

    fn path(&self) -> &str {
        match self {
            Self::Fresh(entry) => &entry.path,
            Self::Unreadable {
                path,
                ..
            }
            | Self::Gone {
                path,
                ..
            } => path,
        }
    }
}

pub fn shown_entries(items: &[TrayEntry]) -> Vec<&TrayEntry> {
    items.iter().filter(|item| !item.passive).take(MAX_SHOWN).collect()
}

/// `None` when the watcher itself could not be read. The caller keeps its last list.
pub fn query_sni_items(font: DockappRgba, previous: &[TrayEntry]) -> Option<Vec<TrayEntry>> {
    let registered = busctl_json(&[
        "--user",
        "--json=short",
        "get-property",
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "RegisteredStatusNotifierItems",
    ])?;
    let list = registered.get("data").and_then(Value::as_array)?;
    let mut listed = Vec::new();
    for token in list.iter().filter_map(Value::as_str).take(MAX_QUERIED) {
        let Some((service, path)) = split_sni_id(token) else {
            continue;
        };
        if let Some(props) = item_properties(&service, &path) {
            listed.push(Listed::Fresh(entry_from_properties(&service, &path, &props, font)));
        } else if bus_name_owned(&service) {
            listed.push(Listed::Unreadable {
                service,
                path,
            });
        } else {
            listed.push(Listed::Gone {
                service,
                path,
            });
        }
    }
    Some(assemble_tray(previous, &listed, bus_name_owned))
}

/// Keep a still-owned icon when this poll could not refresh it, and for a few
/// polls after the watcher drops the id.
pub fn assemble_tray(
    previous: &[TrayEntry],
    listed: &[Listed],
    mut missing_still_owned: impl FnMut(&str) -> bool,
) -> Vec<TrayEntry> {
    let mut out = Vec::new();
    let mut used = vec![false; listed.len()];
    for prev in previous {
        let Some(idx) = listed
            .iter()
            .position(|item| item.service() == prev.service && item.path() == prev.path)
        else {
            if missing_still_owned(&prev.service) {
                let mut kept = prev.clone();
                kept.absent_polls = prev.absent_polls.saturating_add(1);
                if kept.absent_polls <= ABSENT_GRACE {
                    out.push(kept);
                }
            }
            continue;
        };
        used[idx] = true;
        match &listed[idx] {
            Listed::Fresh(entry) => {
                let mut entry = entry.clone();
                entry.absent_polls = 0;
                out.push(entry);
            }
            Listed::Unreadable {
                ..
            } => {
                let mut kept = prev.clone();
                kept.absent_polls = 0;
                out.push(kept);
            }
            Listed::Gone {
                ..
            } => {}
        }
    }
    for (idx, item) in listed.iter().enumerate() {
        if used[idx] {
            continue;
        }
        if let Listed::Fresh(entry) = item {
            let mut entry = entry.clone();
            entry.absent_polls = 0;
            out.push(entry);
        }
    }
    out
}

fn bus_name_owned(service: &str) -> bool {
    let Some(value) = busctl_json(&[
        "--user",
        "--json=short",
        "call",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        "s",
        service,
    ]) else {
        // A failed check must not drop a live icon.
        return true;
    };
    json_bool(&value).unwrap_or(true)
}

fn json_bool(value: &Value) -> Option<bool> {
    let data = value.get("data")?;
    data.as_bool().or_else(|| data.as_array()?.first()?.as_bool())
}

fn split_sni_id(token: &str) -> Option<(String, String)> {
    let (service, path) = token.split_once('/')?;
    if service.is_empty() || path.is_empty() {
        return None;
    }
    Some((service.to_string(), format!("/{path}")))
}

fn item_properties(service: &str, path: &str) -> Option<serde_json::Map<String, Value>> {
    let value = busctl_json(&[
        "--user",
        "--json=short",
        "call",
        service,
        path,
        "org.freedesktop.DBus.Properties",
        "GetAll",
        "s",
        "org.kde.StatusNotifierItem",
    ])?;
    let data = value.get("data")?;
    if let Some(obj) = data.as_object() {
        return Some(obj.clone());
    }
    data.as_array()?.first()?.as_object().cloned()
}

fn busctl_json(args: &[&str]) -> Option<Value> {
    let mut cmd = Command::new("timeout");
    cmd.arg("2").arg("busctl");
    cmd.args(args);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn prop_str(props: &serde_json::Map<String, Value>, key: &str) -> String {
    props.get(key).and_then(|v| v.get("data")).and_then(Value::as_str).unwrap_or("").to_string()
}

fn entry_from_properties(
    service: &str,
    path: &str,
    props: &serde_json::Map<String, Value>,
    font: DockappRgba,
) -> TrayEntry {
    let status = prop_str(props, "Status");
    let passive = status.eq_ignore_ascii_case("passive");
    let title = prop_str(props, "Title");
    let id = prop_str(props, "Id");
    let theme_path = prop_str(props, "IconThemePath");
    let mut icon_name = prop_str(props, "IconName");
    let mut attention_name = prop_str(props, "AttentionIconName");
    if attention_name.is_empty() {
        attention_name = prop_str(props, "AttentionMovieName");
    }
    if id == "chrome_status_icon_1" {
        if let Some(tip) = tooltip_title(props.get("ToolTip")) {
            if !tip.is_empty() {
                icon_name = tip.to_lowercase();
            }
        }
    }
    let icon_pixmap = largest_pixmap(props.get("IconPixmap"));
    let attention_pixmap = largest_pixmap(props.get("AttentionIconPixmap"));
    let mut overlay_name = prop_str(props, "OverlayIconName");
    let mut overlay = largest_pixmap(props.get("OverlayIconPixmap"));

    let needs_attention = status.eq_ignore_ascii_case("needsattention")
        && (!attention_name.is_empty() || !attention_pixmap.is_empty());
    let (mut name, mut pixmap) = if needs_attention {
        (attention_name, attention_pixmap)
    } else {
        (icon_name, icon_pixmap)
    };
    resolve_named_file(&mut name, &mut pixmap, &theme_path, font);
    resolve_named_file(&mut overlay_name, &mut overlay, &theme_path, font);

    TrayEntry {
        service: service.to_string(),
        path: path.to_string(),
        title: if title.is_empty() {
            id
        } else {
            title
        },
        icon_name: name,
        pixmap,
        overlay_name,
        overlay,
        passive,
        absent_polls: 0,
    }
}

fn tooltip_title(value: Option<&Value>) -> Option<String> {
    let data = value?.get("data")?.as_array()?;
    data.get(2)?.as_str().map(str::to_string)
}

fn resolve_named_file(name: &mut String, pixmap: &mut Raster, theme_path: &str, font: DockappRgba) {
    if name.is_empty() {
        return;
    }
    let loaded = if name.starts_with('/') {
        load_icon_file(Path::new(name), font)
    } else if theme_path.is_empty() {
        None
    } else {
        find_icon_in_theme_path(Path::new(theme_path), name, 64)
            .and_then(|path| load_icon_file(&path, font))
    };
    if let Some(raster) = loaded {
        *pixmap = raster;
        name.clear();
    }
}

/// Largest SNI pixmap, converted from ARGB bytes to premultiplied RGBA and capped at 96 px.
pub fn largest_pixmap(value: Option<&Value>) -> Raster {
    let Some(list) = value.and_then(|v| v.get("data")).and_then(Value::as_array) else {
        return Raster::default();
    };
    let mut best: Option<(u32, u32, Vec<u8>)> = None;
    let mut best_area: u64 = 0;
    for entry in list {
        let Some(triple) = entry.as_array() else {
            continue;
        };
        if triple.len() < 3 {
            continue;
        }
        let Some(w) = triple[0].as_u64() else {
            continue;
        };
        let Some(h) = triple[1].as_u64() else {
            continue;
        };
        if w == 0 || h == 0 || w > 1024 || h > 1024 {
            continue;
        }
        let area = w * h;
        let Some(bytes) = triple[2].as_array() else {
            continue;
        };
        if bytes.len() as u64 != area * 4 || area <= best_area {
            continue;
        }
        let mut raw = Vec::with_capacity(bytes.len());
        let mut ok = true;
        for b in bytes {
            let Some(n) = b.as_u64() else {
                ok = false;
                break;
            };
            if n > 255 {
                ok = false;
                break;
            }
            raw.push(n as u8);
        }
        if ok {
            best_area = area;
            best = Some((w as u32, h as u32, argb_to_premul(&raw)));
        }
    }
    let Some((w, h, rgba)) = best else {
        return Raster::default();
    };
    fit_pixmap(w, h, rgba, MAX_PIXMAP)
}

pub fn argb_to_premul(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() / 4 * 4);
    for px in bytes.chunks_exact(4) {
        let a = px[0];
        out.push(premul(px[1], a));
        out.push(premul(px[2], a));
        out.push(premul(px[3], a));
        out.push(a);
    }
    out
}

fn premul(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

fn fit_pixmap(w: u32, h: u32, rgba: Vec<u8>, max_edge: u32) -> Raster {
    if w <= max_edge && h <= max_edge {
        return Raster {
            w,
            h,
            rgba,
        };
    }
    let scale = (max_edge as f64 / w.max(h) as f64).min(1.0);
    let dw = ((w as f64 * scale).round() as u32).max(1);
    let dh = ((h as f64 * scale).round() as u32).max(1);
    Raster {
        w: dw,
        h: dh,
        rgba: scale_nearest(&rgba, w, h, dw, dh),
    }
}

pub fn scale_nearest(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    for y in 0..dh {
        let sy = ((y as u64 * sh as u64) / dh as u64) as u32;
        for x in 0..dw {
            let sx = ((x as u64 * sw as u64) / dw as u64) as u32;
            let si = ((sy as usize * sw as usize) + sx as usize) * 4;
            let di = ((y as usize * dw as usize) + x as usize) * 4;
            if si + 4 <= src.len() && di + 4 <= out.len() {
                out[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    out
}

/// Waybar's `findIconInThemePath`: `hicolor/<size>/<context>/name.{symbolic.png,png}`, then `name.png`.
pub fn find_icon_in_theme_path(
    theme_path: &Path,
    name: &str,
    request_size: i32,
) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let hicolor = theme_path.join("hicolor");
    let mut best: Option<(PathBuf, i32)> = None;
    if let Ok(sizes) = fs::read_dir(&hicolor) {
        for size_dir in sizes.flatten() {
            let filename = size_dir.file_name();
            let filename = filename.to_string_lossy();
            let mut size = 0i32;
            let mut scale = 1i32;
            let difference = parse_icon_size(&filename, &mut size, &mut scale)
                .map(|()| (size * scale - request_size).abs())
                .unwrap_or(0);
            if best.as_ref().is_some_and(|(_, best_diff)| difference >= *best_diff) {
                continue;
            }
            let Ok(contexts) = fs::read_dir(size_dir.path()) else {
                continue;
            };
            for context in contexts.flatten() {
                if let Some(file) = find_in_dir(&context.path(), name) {
                    best = Some((file, difference));
                    break;
                }
            }
        }
    }
    if let Some((file, _)) = best {
        return Some(file);
    }
    find_in_dir(theme_path, name)
}

fn parse_icon_size(filename: &str, size: &mut i32, scale: &mut i32) -> Option<()> {
    let (wh, rest) = filename.split_once('@').unwrap_or((filename, ""));
    let (w, h) = wh.split_once('x')?;
    *size = w.parse().ok()?;
    let _ = h.parse::<i32>().ok()?;
    if !rest.is_empty() {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            *scale = digits.parse().ok()?;
        }
    }
    (*size > 0).then_some(())
}

fn find_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    for suffix in [".symbolic.png", ".png"] {
        let file = dir.join(format!("{name}{suffix}"));
        if file.is_file() {
            return Some(file);
        }
    }
    None
}

fn load_icon_file(path: &Path, font: DockappRgba) -> Option<Raster> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_FILE {
        return None;
    }
    let data = fs::read(path).ok()?;
    let symbolic = path.to_string_lossy().ends_with(".symbolic.png")
        || path.to_string_lossy().ends_with("-symbolic.png");
    let (w, h, mut rgba) = decode_png_straight(&data)?;
    if symbolic {
        for px in rgba.chunks_exact_mut(4) {
            px[0] = font.r;
            px[1] = font.g;
            px[2] = font.b;
        }
    }
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3];
        px[0] = premul(px[0], a);
        px[1] = premul(px[1], a);
        px[2] = premul(px[2], a);
    }
    Some(fit_pixmap(w, h, rgba, MAX_PIXMAP))
}

fn decode_png_straight(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.is_empty() || data.len() > MAX_ICON_FILE as usize {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    {
        let info = reader.info();
        if info.width == 0 || info.height == 0 || info.width > 512 || info.height > 512 {
            return None;
        }
    }
    let buf_len = reader.output_buffer_size();
    if buf_len > 512 * 512 * 4 {
        return None;
    }
    let mut buf = vec![0u8; buf_len];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let sw = info.width;
    let sh = info.height;
    let bpp = match info.color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Grayscale => 1usize,
        _ => return None,
    };
    let row_bytes = (sw as usize).checked_mul(bpp)?;
    if bytes.len() < row_bytes.checked_mul(sh as usize)? {
        return None;
    }
    let mut out = Vec::with_capacity((sw as usize) * (sh as usize) * 4);
    for y in 0..sh as usize {
        let row = y * row_bytes;
        for x in 0..sw as usize {
            let o = row + x * bpp;
            let (r, g, b, a) = match info.color_type {
                png::ColorType::Rgba => (bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]),
                png::ColorType::Rgb => (bytes[o], bytes[o + 1], bytes[o + 2], 255),
                png::ColorType::GrayscaleAlpha => (bytes[o], bytes[o], bytes[o], bytes[o + 1]),
                png::ColorType::Grayscale => (bytes[o], bytes[o], bytes[o], 255),
                _ => return None,
            };
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some((sw, sh, out))
}

/// Version 2: the watcher could not be read. The host keeps the icons it has.
pub fn encode_watcher_failure() -> Vec<u8> {
    vec![2]
}

pub fn encode_items(items: &[TrayEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(1);
    out.extend_from_slice(&(items.len().min(MAX_QUERIED) as u16).to_le_bytes());
    for item in items.iter().take(MAX_QUERIED) {
        out.push(u8::from(item.passive));
        out.push(item.absent_polls);
        push_str(&mut out, &item.service);
        push_str(&mut out, &item.path);
        push_str(&mut out, &item.title);
        push_str(&mut out, &item.icon_name);
        push_raster(&mut out, &item.pixmap);
        push_str(&mut out, &item.overlay_name);
        push_raster(&mut out, &item.overlay);
    }
    out
}

/// `None` keeps the previous icons: watcher failure, or a payload that did not finish.
pub fn decode_poll(data: &[u8]) -> Option<Vec<TrayEntry>> {
    if data.first().copied() != Some(1) || data.len() < 3 {
        return None;
    }
    decode_items(data)
}

pub fn decode_items(data: &[u8]) -> Option<Vec<TrayEntry>> {
    if data.first().copied() != Some(1) || data.len() < 3 {
        return None;
    }
    let count = u16::from_le_bytes([data[1], data[2]]) as usize;
    let mut rest = &data[3..];
    let mut out = Vec::new();
    let mut parsed = 0usize;
    for _ in 0..count {
        let Some((passive, next)) = rest.split_first() else {
            return None;
        };
        rest = next;
        let Some((absent_polls, next)) = rest.split_first() else {
            return None;
        };
        let absent_polls = *absent_polls;
        rest = next;
        let Some((service, next)) = pop_str(rest) else {
            return None;
        };
        rest = next;
        let Some((path, next)) = pop_str(rest) else {
            return None;
        };
        rest = next;
        let Some((title, next)) = pop_str(rest) else {
            return None;
        };
        rest = next;
        let Some((icon_name, next)) = pop_str(rest) else {
            return None;
        };
        rest = next;
        let Some((pixmap, next)) = pop_raster(rest) else {
            return None;
        };
        rest = next;
        let Some((overlay_name, next)) = pop_str(rest) else {
            return None;
        };
        rest = next;
        let Some((overlay, next)) = pop_raster(rest) else {
            return None;
        };
        rest = next;
        parsed += 1;
        if service.is_empty() || path.is_empty() {
            continue;
        }
        out.push(TrayEntry {
            service,
            path,
            title,
            icon_name,
            pixmap,
            overlay_name,
            overlay,
            passive: *passive != 0,
            absent_polls,
        });
    }
    (parsed == count).then_some(out)
}

fn push_str(out: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    let len = bytes.len().min(512);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..len]);
}

fn pop_str(data: &[u8]) -> Option<(String, &[u8])> {
    if data.len() < 2 {
        return None;
    }
    let len = u16::from_le_bytes([data[0], data[1]]) as usize;
    let rest = data.get(2..)?;
    let bytes = rest.get(..len)?;
    Some((String::from_utf8_lossy(bytes).into_owned(), &rest[len..]))
}

fn push_raster(out: &mut Vec<u8>, raster: &Raster) {
    if raster.is_empty() {
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        return;
    }
    out.extend_from_slice(&(raster.w as u16).to_le_bytes());
    out.extend_from_slice(&(raster.h as u16).to_le_bytes());
    let need = (raster.w as usize) * (raster.h as usize) * 4;
    out.extend_from_slice(&raster.rgba[..need]);
}

fn pop_raster(data: &[u8]) -> Option<(Raster, &[u8])> {
    if data.len() < 4 {
        return None;
    }
    let w = u16::from_le_bytes([data[0], data[1]]) as u32;
    let h = u16::from_le_bytes([data[2], data[3]]) as u32;
    let rest = &data[4..];
    if w == 0 || h == 0 {
        return Some((Raster::default(), rest));
    }
    if w > MAX_PIXMAP || h > MAX_PIXMAP {
        return None;
    }
    let need = (w as usize) * (h as usize) * 4;
    let bytes = rest.get(..need)?;
    Some((
        Raster {
            w,
            h,
            rgba: bytes.to_vec(),
        },
        &rest[need..],
    ))
}

pub fn slot_rect(tile: i32, slot: usize) -> Option<(i32, i32, i32)> {
    if tile < 8 || slot >= MAX_SHOWN {
        return None;
    }
    let pad = (tile / 16).max(2);
    let gap = 2.max(pad / 2);
    let cell = (tile - pad * 2 - gap) / 2;
    if cell < 4 {
        return None;
    }
    let col = (slot % 2) as i32;
    let row = (slot / 2) as i32;
    Some((pad + col * (cell + gap), pad + row * (cell + gap), cell))
}

pub fn slot_at(tile: i32, x: i32, y: i32) -> Option<usize> {
    for slot in 0..MAX_SHOWN {
        let (sx, sy, cell) = slot_rect(tile, slot)?;
        if x >= sx && y >= sy && x < sx + cell && y < sy + cell {
            return Some(slot);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_pixmap_bytes_become_premultiplied_rgba() {
        let rgba = argb_to_premul(&[255, 185, 0, 0, 128, 255, 0, 0]);
        assert_eq!(rgba, vec![185, 0, 0, 255, 128, 0, 0, 128]);
    }

    #[test]
    fn largest_pixmap_wins_and_is_capped() {
        let small = vec![1u8, 2, 3, 4];
        let mut big = Vec::new();
        for _ in 0..(100 * 100) {
            big.extend_from_slice(&[255, 10, 20, 30]);
        }
        let value = serde_json::json!({
            "type": "a(iiay)",
            "data": [[1, 1, small], [100, 100, big]]
        });
        let raster = largest_pixmap(Some(&value));
        assert!(raster.w <= MAX_PIXMAP && raster.h <= MAX_PIXMAP);
        assert!(raster.w >= 90 && raster.h >= 90);
        assert_eq!(&raster.rgba[..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn passive_items_are_skipped_and_the_fifth_is_clipped() {
        let items: Vec<TrayEntry> = (0..6)
            .map(|i| TrayEntry {
                service: format!("s{i}"),
                path: format!("/p{i}"),
                title: format!("t{i}"),
                icon_name: String::new(),
                pixmap: Raster::default(),
                overlay_name: String::new(),
                overlay: Raster::default(),
                passive: i == 1,
                absent_polls: 0,
            })
            .collect();
        let shown = shown_entries(&items);
        let services: Vec<&str> = shown.iter().map(|e| e.service.as_str()).collect();
        assert_eq!(services, ["s0", "s2", "s3", "s4"]);
    }

    #[test]
    fn entries_roundtrip_with_pixmap() {
        let item = TrayEntry {
            service: ":1.2".to_string(),
            path: "/StatusNotifierItem".to_string(),
            title: "Vesktop".to_string(),
            icon_name: String::new(),
            pixmap: Raster {
                w: 1,
                h: 1,
                rgba: vec![1, 2, 3, 4],
            },
            overlay_name: "emblem".to_string(),
            overlay: Raster::default(),
            passive: false,
            absent_polls: 2,
        };
        let encoded = encode_items(&[item.clone()]);
        let back = decode_items(&encoded).unwrap();
        assert_eq!(back, vec![item]);
        assert!(decode_poll(&encode_watcher_failure()).is_none());
        assert!(decode_poll(&[]).is_none());
        let mut cut = encoded;
        cut.pop();
        assert!(decode_poll(&cut).is_none());
    }

    fn sample(service: &str, polls: u8) -> TrayEntry {
        TrayEntry {
            service: service.to_string(),
            path: "/StatusNotifierItem".to_string(),
            title: service.to_string(),
            icon_name: String::new(),
            pixmap: Raster {
                w: 1,
                h: 1,
                rgba: vec![9, 8, 7, 6],
            },
            overlay_name: String::new(),
            overlay: Raster::default(),
            passive: false,
            absent_polls: polls,
        }
    }

    #[test]
    fn failed_refresh_keeps_the_previous_icon_in_place() {
        let previous = vec![sample("vesktop", 0), sample("throne", 0)];
        let fresh = sample("throne", 9);
        let listed = [
            Listed::Unreadable {
                service: "vesktop".to_string(),
                path: "/StatusNotifierItem".to_string(),
            },
            Listed::Fresh(fresh),
        ];
        let next = assemble_tray(&previous, &listed, |_| panic!("owned check"));
        assert_eq!(next[0].service, "vesktop");
        assert_eq!(next[0].pixmap.rgba, vec![9, 8, 7, 6]);
        assert_eq!(next[0].absent_polls, 0);
        assert_eq!(next[1].service, "throne");
        assert_eq!(next[1].absent_polls, 0);
    }

    #[test]
    fn a_name_that_leaves_the_watcher_stays_until_the_grace_expires() {
        let previous = vec![sample("vesktop", 0)];
        let once = assemble_tray(&previous, &[], |_| true);
        assert_eq!(once[0].absent_polls, 1);
        let mut held = once.clone();
        for _ in 0..ABSENT_GRACE - 1 {
            held = assemble_tray(&held, &[], |_| true);
        }
        assert_eq!(held[0].absent_polls, ABSENT_GRACE);
        assert!(assemble_tray(&held, &[], |_| true).is_empty());
        assert!(assemble_tray(&previous, &[], |_| false).is_empty());
    }

    #[test]
    fn a_dead_bus_name_drops_even_when_the_watcher_still_lists_it() {
        let previous = vec![sample("vesktop", 0)];
        let listed = [Listed::Gone {
            service: "vesktop".to_string(),
            path: "/StatusNotifierItem".to_string(),
        }];
        assert!(assemble_tray(&previous, &listed, |_| panic!("owned check")).is_empty());
    }

    #[test]
    fn slots_are_a_two_by_two_grid_and_miss_the_gap() {
        let (x0, y0, cell) = slot_rect(64, 0).unwrap();
        let (x1, y1, _) = slot_rect(64, 1).unwrap();
        let (x2, y2, _) = slot_rect(64, 2).unwrap();
        assert_eq!((x0, y0), (4, 4));
        assert_eq!(cell, 27);
        assert_eq!((x1, y1), (33, 4));
        assert_eq!((x2, y2), (4, 33));
        assert_eq!(slot_at(64, 10, 10), Some(0));
        assert_eq!(slot_at(64, 40, 40), Some(3));
        assert_eq!(slot_at(64, 31, 10), None);
        assert_eq!(slot_rect(64, 4), None);
    }

    #[test]
    fn theme_path_picks_the_closest_hicolor_png() {
        let root = std::env::temp_dir().join(format!("gftray-theme-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("hicolor/16x16/apps")).unwrap();
        fs::create_dir_all(root.join("hicolor/64x64/apps")).unwrap();
        fs::write(root.join("hicolor/16x16/apps/app.png"), b"small").unwrap();
        fs::write(root.join("hicolor/64x64/apps/app.png"), b"large").unwrap();
        let found = find_icon_in_theme_path(&root, "app", 48).unwrap();
        assert!(found.ends_with("64x64/apps/app.png"), "{found:?}");
        let _ = fs::remove_dir_all(&root);
    }
}
