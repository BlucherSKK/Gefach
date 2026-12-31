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
//! Freedesktop icon-theme lookup for application icons.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tiny_skia::{Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirType {
    Fixed,
    Scalable,
    Threshold,
}

struct IconDir {
    name: String,
    size: i32,
    scale: i32,
    min_size: i32,
    max_size: i32,
    threshold: i32,
    typ: DirType,
}

struct ThemeIndex {
    inherits: Vec<String>,
    dirs: Vec<IconDir>,
}

/// Decoded icons keyed by theme, icon name, and pixel size.
pub struct AppIconCache {
    /// Extra icon roots, searched before the XDG paths. Tests use this.
    pub extra_bases: Vec<PathBuf>,
    /// Extra `applications` directories, searched before the XDG paths. Tests use this.
    pub extra_app_dirs: Vec<PathBuf>,
    themes: HashMap<PathBuf, Arc<ThemeIndex>>,
    decoded: HashMap<(String, String, u32), Option<Pixmap>>,
    desktops: Option<HashMap<String, String>>,
    gtk_theme: Option<Option<String>>,
}

impl Default for AppIconCache {
    fn default() -> Self {
        Self {
            extra_bases: Vec::new(),
            extra_app_dirs: Vec::new(),
            themes: HashMap::new(),
            decoded: HashMap::new(),
            desktops: None,
            gtk_theme: None,
        }
    }
}

impl AppIconCache {
    /// Drop theme indexes and decoded pixmaps. The next Alt-Tab builds them again.
    pub fn release_session_cache(&mut self) {
        self.themes.clear();
        self.decoded.clear();
        self.desktops = None;
        self.gtk_theme = None;
    }

    /// Icon named `app_id` in `theme`, then `fallback` when that name is missing.
    pub fn icon_for_app(
        &mut self,
        theme: Option<&str>,
        app_id: &str,
        fallback: &str,
        size: u32,
    ) -> Option<Pixmap> {
        let size = size.clamp(1, 256);
        if let Some(icon) = self.icon_for_names(theme, &[app_id.to_string()], size) {
            return Some(icon);
        }
        if !fallback.is_empty() && !fallback.eq_ignore_ascii_case(app_id) {
            return self.icon_for_names(theme, &[fallback.to_string()], size);
        }
        None
    }

    /// First visible theme icon among `names`, their desktop `Icon=` entries, and shortened ids.
    ///
    /// `org.mozilla.firefox` also tries `firefox`. A name ending in `-symbolic` tries the color
    /// icon first. An empty `<theme><icon>` uses the GTK icon theme, then `hicolor`.
    pub fn icon_for_names(
        &mut self,
        theme: Option<&str>,
        names: &[String],
        size: u32,
    ) -> Option<Pixmap> {
        let size = size.clamp(1, 256);
        let theme_name = self.resolve_theme(theme);
        let mut candidates = Vec::new();
        let mut paths = Vec::new();
        for name in names {
            expand_icon_name(name, &mut candidates);
            if let Some(icon) = self.desktop_icon(name) {
                if icon.starts_with('/') {
                    paths.push(icon);
                } else {
                    expand_icon_name(&icon, &mut candidates);
                }
            }
        }
        for name in &candidates {
            if let Some(icon) = self.lookup_name(&theme_name, name, size) {
                return Some(icon);
            }
        }
        for path in paths {
            if let Some(icon) = self.lookup_path(Path::new(&path), size) {
                return Some(icon);
            }
        }
        None
    }

    fn resolve_theme(&mut self, theme: Option<&str>) -> String {
        if let Some(name) = theme.map(str::trim).filter(|s| !s.is_empty()) {
            return name.to_string();
        }
        self.gtk_icon_theme().unwrap_or_else(|| "hicolor".to_string())
    }

    fn gtk_icon_theme(&mut self) -> Option<String> {
        if let Some(cached) = &self.gtk_theme {
            return cached.clone();
        }
        let found = read_gtk_icon_theme();
        self.gtk_theme = Some(found.clone());
        found
    }
}

/// Nearest-neighbor scale of a premultiplied RGBA icon into a square pixmap.
pub fn pixmap_from_premultiplied(
    width: u32,
    height: u32,
    rgba: &[u8],
    size: u32,
) -> Option<Pixmap> {
    if width == 0 || height == 0 {
        return None;
    }
    let need = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    if rgba.len() < need {
        return None;
    }
    let size = size.clamp(1, 256);
    let mut pix = Pixmap::new(size, size)?;
    for y in 0..size {
        let sy = (u64::from(y) * u64::from(height) / u64::from(size)) as usize;
        for x in 0..size {
            let sx = (u64::from(x) * u64::from(width) / u64::from(size)) as usize;
            let i = (sy * width as usize + sx) * 4;
            let color =
                PremultipliedColorU8::from_rgba(rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3])
                    .unwrap_or_else(|| {
                        PremultipliedColorU8::from_rgba(0, 0, 0, 0).expect("transparent")
                    });
            pix.pixels_mut()[(y * size + x) as usize] = color;
        }
    }
    fit_visible(pix, size)
}

impl AppIconCache {
    fn lookup_name(&mut self, theme_name: &str, name: &str, size: u32) -> Option<Pixmap> {
        let name = name.trim();
        if name.is_empty() || name.contains('/') || name.contains('\\') {
            return None;
        }
        let key = (theme_name.to_string(), name.to_string(), size);
        if let Some(cached) = self.decoded.get(&key) {
            return cached.clone();
        }
        let found = self.load_name(theme_name, name, size);
        if self.decoded.len() >= 64 {
            self.decoded.clear();
        }
        self.decoded.insert(key, found.clone());
        found
    }

    fn lookup_path(&mut self, path: &Path, size: u32) -> Option<Pixmap> {
        let key = ("file".to_string(), path.display().to_string(), size);
        if let Some(cached) = self.decoded.get(&key) {
            return cached.clone();
        }
        let found = decode_icon(path, size);
        if self.decoded.len() >= 64 {
            self.decoded.clear();
        }
        self.decoded.insert(key, found.clone());
        found
    }

    fn load_name(&mut self, theme_name: &str, name: &str, size: u32) -> Option<Pixmap> {
        let bases = icon_bases(&self.extra_bases);
        let mut seen = HashSet::new();
        let mut queue = vec![theme_name.to_string()];
        let mut i = 0;
        while i < queue.len() {
            let theme = queue[i].clone();
            i += 1;
            let key = theme.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            if let Some(icon) = self.icon_in_every_base(&bases, &theme, name, size, &mut queue) {
                return Some(icon);
            }
        }
        if !seen.contains("hicolor")
            && let Some(icon) = self.icon_in_every_base(&bases, "hicolor", name, size, &mut queue)
        {
            return Some(icon);
        }
        pixmap_fallback(&bases, name).and_then(|path| decode_icon(&path, size))
    }

    /// The same theme name can exist in several XDG bases. A Flatpak `hicolor` must not hide
    /// `/usr/share/icons/hicolor`.
    fn icon_in_every_base(
        &mut self,
        bases: &[PathBuf],
        theme: &str,
        name: &str,
        size: u32,
        queue: &mut Vec<String>,
    ) -> Option<Pixmap> {
        for base in bases {
            let root = base.join(theme);
            if !root.join("index.theme").is_file() {
                continue;
            }
            let index = self.theme_index(&root);
            for parent in &index.inherits {
                if !queue.iter().any(|queued| queued.eq_ignore_ascii_case(parent)) {
                    queue.push(parent.clone());
                }
            }
            if let Some(icon) = first_decoded(&root, &index.dirs, name, size) {
                return Some(icon);
            }
        }
        None
    }

    fn desktop_icon(&mut self, app_id: &str) -> Option<String> {
        let key = app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        if self.desktops.is_none() {
            self.desktops = Some(load_desktop_icons(&self.extra_app_dirs));
        }
        self.desktops.as_ref().and_then(|map| map.get(&key).cloned())
    }

    fn theme_index(&mut self, root: &Path) -> Arc<ThemeIndex> {
        if let Some(index) = self.themes.get(root) {
            return Arc::clone(index);
        }
        let index = Arc::new(parse_index(&root.join("index.theme")));
        self.themes.insert(root.to_path_buf(), Arc::clone(&index));
        index
    }
}

fn icon_bases(extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut bases = extra.to_vec();
    if let Ok(home) = std::env::var("HOME") {
        bases.push(PathBuf::from(&home).join(".icons"));
        let data_home =
            std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
        bases.push(PathBuf::from(data_home).join("icons"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
        bases.push(PathBuf::from(dir).join("icons"));
    }
    bases
}

fn parse_index(path: &Path) -> ThemeIndex {
    let Ok(text) = std::fs::read_to_string(path) else {
        return ThemeIndex {
            inherits: Vec::new(),
            dirs: Vec::new(),
        };
    };
    let mut inherits = Vec::new();
    let mut dir_names = Vec::new();
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current = name.trim().to_string();
            sections.entry(current.clone()).or_default();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let value = v.trim().to_string();
        if current.eq_ignore_ascii_case("Icon Theme") && key == "inherits" {
            inherits =
                value.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
        if current.eq_ignore_ascii_case("Icon Theme") && key == "directories" {
            dir_names =
                value.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
        sections.entry(current.clone()).or_default().insert(key, value);
    }
    let mut dirs = Vec::new();
    for name in dir_names {
        let Some(sec) = sections.get(&name) else {
            continue;
        };
        let size = sec.get("size").and_then(|s| s.parse().ok()).unwrap_or(0);
        if size <= 0 {
            continue;
        }
        let scale = sec.get("scale").and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
        let typ = match sec.get("type").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("scalable") => DirType::Scalable,
            Some("threshold") => DirType::Threshold,
            _ => DirType::Fixed,
        };
        let min_size = sec.get("minsize").and_then(|s| s.parse().ok()).unwrap_or(size);
        let max_size = sec.get("maxsize").and_then(|s| s.parse().ok()).unwrap_or(size);
        let threshold = sec.get("threshold").and_then(|s| s.parse().ok()).unwrap_or(2);
        dirs.push(IconDir {
            name,
            size,
            scale,
            min_size,
            max_size,
            threshold,
            typ,
        });
    }
    ThemeIndex {
        inherits,
        dirs,
    }
}

fn dir_distance(dir: &IconDir, size: i32) -> i32 {
    let scaled = dir.size * dir.scale;
    match dir.typ {
        DirType::Fixed => (scaled - size).abs(),
        DirType::Scalable => {
            let min = dir.min_size * dir.scale;
            let max = dir.max_size * dir.scale;
            if size < min {
                min - size
            } else if size > max {
                size - max
            } else {
                0
            }
        }
        DirType::Threshold => {
            let delta = (scaled - size).abs();
            if delta <= dir.threshold * dir.scale {
                0
            } else {
                delta - dir.threshold * dir.scale
            }
        }
    }
}

fn first_decoded(root: &Path, dirs: &[IconDir], name: &str, size: u32) -> Option<Pixmap> {
    let mut hits: Vec<(i32, u8, u8, PathBuf)> = Vec::new();
    for dir in dirs {
        let symbolic = u8::from(dir.name.to_ascii_lowercase().contains("symbolic"));
        let dist = dir_distance(dir, size as i32);
        let sub = root.join(&dir.name);
        for (ext_rank, ext) in [(0u8, "png"), (1u8, "svg")] {
            let path = sub.join(format!("{name}.{ext}"));
            if path.is_file() {
                hits.push((dist, symbolic, ext_rank, path));
            }
        }
    }
    hits.sort_by_key(|hit| (hit.0, hit.1, hit.2));
    hits.into_iter().find_map(|(_, _, _, path)| decode_icon(&path, size))
}

fn expand_icon_name(name: &str, out: &mut Vec<String>) {
    let name = name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return;
    }
    let primary = name.strip_suffix("-symbolic").unwrap_or(name);
    push_icon_name(out, primary);
    if let Some((_, last)) = primary.rsplit_once('.') {
        push_icon_name(out, last.strip_suffix("-symbolic").unwrap_or(last));
    }
    if !primary.eq_ignore_ascii_case(name) {
        push_icon_name(out, name);
    }
}

fn push_icon_name(out: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if name.is_empty() || out.iter().any(|have| have.eq_ignore_ascii_case(name)) {
        return;
    }
    out.push(name.to_string());
}

fn load_desktop_icons(extra: &[PathBuf]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut dirs = extra.to_vec();
    if let Ok(home) = std::env::var("HOME") {
        let data_home =
            std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
        dirs.push(PathBuf::from(data_home).join("applications"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(dir).join("applications"));
    }
    for dir in dirs {
        walk_desktop_dir(&dir, &mut map, 0);
    }
    map
}

fn walk_desktop_dir(dir: &Path, map: &mut HashMap<String, String>, depth: u32) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_desktop_dir(&path, map, depth + 1);
            continue;
        }
        let is_desktop = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"));
        if is_desktop {
            parse_desktop_icon(&path, map);
        }
    }
}

fn parse_desktop_icon(path: &Path, map: &mut HashMap<String, String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let mut in_entry = false;
    let mut icon = None;
    let mut class = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if in_entry {
                break;
            }
            in_entry = section.trim().eq_ignore_ascii_case("Desktop Entry");
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if key.trim().eq_ignore_ascii_case("Icon") {
            icon = Some(value.to_string());
        } else if key.trim().eq_ignore_ascii_case("StartupWMClass") {
            class = Some(value.to_string());
        }
    }
    let Some(icon) = icon else {
        return;
    };
    if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
        insert_desktop_icon(map, stem, &icon);
    }
    if let Some(class) = class {
        insert_desktop_icon(map, &class, &icon);
    }
}

fn insert_desktop_icon(map: &mut HashMap<String, String>, key: &str, icon: &str) {
    let key = key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    map.entry(key).or_insert_with(|| icon.to_string());
}

fn read_gtk_icon_theme() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let config = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{home}/.config"));
    let paths = [
        PathBuf::from(&config).join("gtk-3.0/settings.ini"),
        PathBuf::from(&config).join("gtk-4.0/settings.ini"),
        PathBuf::from(&home).join(".gtkrc-2.0"),
    ];
    paths.into_iter().find_map(|path| icon_theme_in_file(&path))
}

fn icon_theme_in_file(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for raw in text.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("gtk-icon-theme-name") else {
            continue;
        };
        let rest = rest.trim().strip_prefix('=').unwrap_or(rest).trim();
        let rest = rest.trim_matches(|c| c == '"' || c == '\'').trim();
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }
    None
}

/// Drop transparent margins and scale the remaining picture so its long side is `size`.
fn fit_visible(src: Pixmap, size: u32) -> Option<Pixmap> {
    let sw = src.width();
    let sh = src.height();
    if sw == 0 || sh == 0 || size == 0 {
        return None;
    }
    let pixels = src.pixels();
    let mut min_x = sw;
    let mut min_y = sh;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;
    for y in 0..sh {
        for x in 0..sw {
            if pixels[(y * sw + x) as usize].alpha() > 16 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    let cw = max_x - min_x + 1;
    let ch = max_y - min_y + 1;
    let long = cw.max(ch).max(1);
    let dw =
        ((u64::from(cw) * u64::from(size) + u64::from(long) / 2) / u64::from(long)).max(1) as u32;
    let dh =
        ((u64::from(ch) * u64::from(size) + u64::from(long) / 2) / u64::from(long)).max(1) as u32;
    let dw = dw.min(size);
    let dh = dh.min(size);
    let mut dst = Pixmap::new(dw, dh)?;
    let out = dst.pixels_mut();
    for y in 0..dh {
        let sy =
            min_y + ((u64::from(y) * u64::from(ch)) / u64::from(dh)).min(u64::from(ch - 1)) as u32;
        for x in 0..dw {
            let sx = min_x
                + ((u64::from(x) * u64::from(cw)) / u64::from(dw)).min(u64::from(cw - 1)) as u32;
            out[(y * dw + x) as usize] = pixels[(sy * sw + sx) as usize];
        }
    }
    Some(dst)
}

fn pixmap_fallback(bases: &[PathBuf], name: &str) -> Option<PathBuf> {
    let mut pixmaps = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        pixmaps.push(PathBuf::from(home).join(".local/share/pixmaps"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
        pixmaps.push(PathBuf::from(dir).join("pixmaps"));
    }
    for base in bases {
        if let Some(parent) = base.parent() {
            pixmaps.push(parent.join("pixmaps"));
        }
    }
    for dir in pixmaps {
        for ext in ["png", "svg"] {
            let path = dir.join(format!("{name}.{ext}"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn decode_icon(path: &Path, size: u32) -> Option<Pixmap> {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => decode_png(path, size),
        Some("svg") => decode_svg(path, size),
        _ => None,
    }
}

fn decode_png(path: &Path, size: u32) -> Option<Pixmap> {
    let file = File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(8 * 1024 * 1024).read_to_end(&mut data).ok()?;
    decode_png_bytes(&data, size)
}

/// Decode a PNG into premultiplied RGBA8 pixels `(width, height, rgba)`.
/// A huge or corrupt file returns `None`.
pub fn decode_png_rgba(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.is_empty() || data.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    {
        let info = reader.info();
        if info.width == 0 || info.height == 0 || info.width > 2048 || info.height > 2048 {
            return None;
        }
    }
    let buf_len = reader.output_buffer_size();
    if buf_len > 2048 * 2048 * 4 {
        return None;
    }
    let mut buf = vec![0; buf_len];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let sw = info.width;
    let sh = info.height;
    if sw == 0 || sh == 0 || sw > 2048 || sh > 2048 {
        return None;
    }
    let bpp = match info.color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Grayscale => 1usize,
        _ => return None,
    };
    let row_bytes = (sw as usize).checked_mul(bpp)?;
    let pixel_count = (sw as usize).checked_mul(sh as usize)?;
    if bytes.len() < row_bytes.checked_mul(sh as usize)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixel_count.checked_mul(4)?);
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
            out.push(premultiply(r, a));
            out.push(premultiply(g, a));
            out.push(premultiply(b, a));
            out.push(a);
        }
    }
    Some((sw, sh, out))
}

/// Decode a PNG into a square pixmap. A huge or corrupt file is `None`.
pub fn decode_png_bytes(data: &[u8], size: u32) -> Option<Pixmap> {
    if !(1..=256).contains(&size) {
        return None;
    }
    let (sw, sh, rgba) = decode_png_rgba(data)?;
    let mut dst = Pixmap::new(size, size)?;
    let pixels = dst.pixels_mut();
    for y in 0..size {
        let sy = (u64::from(y) * u64::from(sh) / u64::from(size)).min(u64::from(sh - 1)) as usize;
        for x in 0..size {
            let sx =
                (u64::from(x) * u64::from(sw) / u64::from(size)).min(u64::from(sw - 1)) as usize;
            let o = (sy * sw as usize + sx) * 4;
            pixels[(y * size + x) as usize] =
                PremultipliedColorU8::from_rgba(rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3])
                    .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
    fit_visible(dst, size)
}

fn premultiply(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

fn decode_svg(path: &Path, size: u32) -> Option<Pixmap> {
    let file = File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut data).ok()?;
    decode_svg_bytes(&data, size)
}

/// Rasterize an SVG into a square pixmap. A huge or corrupt file is `None`.
pub fn decode_svg_bytes(data: &[u8], size: u32) -> Option<Pixmap> {
    if data.is_empty() || data.len() > 1024 * 1024 || !(1..=256).contains(&size) {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).ok()?;
    let src = tree.size();
    if src.width() <= 0.0 || src.height() <= 0.0 {
        return None;
    }
    let scale = (size as f32 / src.width()).min(size as f32 / src.height());
    let mut pixmap = Pixmap::new(size, size)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    fit_visible(pixmap, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, rgba: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = File::create(path).unwrap();
        let mut enc = png::Encoder::new(file, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
    }

    #[test]
    fn app_icon_falls_back_when_the_name_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("icons").join("TestTheme");
        std::fs::create_dir_all(root.join("16x16/apps")).unwrap();
        std::fs::write(
            root.join("index.theme"),
            "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
        )
        .unwrap();
        let red = [255u8, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];
        let green = [0u8, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255];
        write_png(&root.join("16x16/apps/foot.png"), &red);
        write_png(&root.join("16x16/apps/gefach.png"), &green);

        let mut cache = AppIconCache::default();
        cache.extra_bases.push(tmp.path().join("icons"));
        let foot = cache.icon_for_app(Some("TestTheme"), "foot", "gefach", 16).unwrap();
        assert_eq!(foot.pixel(0, 0).unwrap().red(), 255);
        let missing = cache.icon_for_app(Some("TestTheme"), "no-such-app", "gefach", 16).unwrap();
        assert_eq!(missing.pixel(0, 0).unwrap().green(), 255);
        assert!(cache.icon_for_app(Some("TestTheme"), "no-such-app", "also-missing", 16).is_none());
        cache.release_session_cache();
        let again = cache.icon_for_app(Some("TestTheme"), "foot", "gefach", 16).unwrap();
        assert_eq!(again.pixel(0, 0).unwrap().red(), 255);
    }

    #[test]
    fn shortened_app_id_and_desktop_icon_find_the_theme_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("icons").join("TestTheme");
        std::fs::create_dir_all(root.join("16x16/apps")).unwrap();
        std::fs::write(
            root.join("index.theme"),
            "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
        )
        .unwrap();
        let red = [255u8, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];
        write_png(&root.join("16x16/apps/firefox.png"), &red);
        let apps = tmp.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join("custom-id.desktop"),
            "[Desktop Entry]\nIcon=firefox\nStartupWMClass=CustomId\n",
        )
        .unwrap();

        let mut cache = AppIconCache::default();
        cache.extra_bases.push(tmp.path().join("icons"));
        cache.extra_app_dirs.push(apps);
        let by_suffix =
            cache.icon_for_names(Some("TestTheme"), &["org.mozilla.firefox".to_string()], 16);
        assert_eq!(by_suffix.unwrap().pixel(0, 0).unwrap().red(), 255);
        let by_desktop = cache.icon_for_names(Some("TestTheme"), &["CustomId".to_string()], 16);
        assert_eq!(by_desktop.unwrap().pixel(0, 0).unwrap().red(), 255);
    }

    #[test]
    fn transparent_icon_is_not_a_pixmap_and_padding_is_cropped() {
        assert!(pixmap_from_premultiplied(2, 2, &[0u8; 16], 16).is_none());
        let mut src = Pixmap::new(8, 4).unwrap();
        src.pixels_mut()[8 * 1 + 6] = PremultipliedColorU8::from_rgba(255, 0, 0, 255).expect("red");
        let fitted = fit_visible(src, 16).unwrap();
        assert_eq!((fitted.width(), fitted.height()), (16, 16));
        assert_eq!(fitted.pixel(0, 0).unwrap().red(), 255);
    }

    #[test]
    fn an_earlier_theme_root_does_not_hide_a_later_one() {
        let tmp = tempfile::tempdir().unwrap();
        let index = "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n";
        let empty = tmp.path().join("empty/icons/Same/16x16/apps");
        let full = tmp.path().join("full/icons/Same/16x16/apps");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(empty.parent().unwrap().parent().unwrap().join("index.theme"), index)
            .unwrap();
        std::fs::write(full.parent().unwrap().parent().unwrap().join("index.theme"), index)
            .unwrap();
        let red = [255u8, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];
        write_png(&full.join("firefox.png"), &red);

        let mut cache = AppIconCache::default();
        cache.extra_bases.push(tmp.path().join("empty/icons"));
        cache.extra_bases.push(tmp.path().join("full/icons"));
        let icon = cache.icon_for_names(Some("Same"), &["firefox".to_string()], 16).unwrap();
        assert_eq!(icon.pixel(0, 0).unwrap().red(), 255);
    }

    #[test]
    fn installed_hicolor_app_icons_decode_when_present() {
        let scalable = Path::new("/usr/share/icons/hicolor/scalable/apps");
        if !scalable.join("firefox.svg").is_file() || !scalable.join("vesktop.svg").is_file() {
            return;
        }
        let mut cache = AppIconCache::default();
        for name in
            ["firefox", "vesktop", "kitty", "gefach", "org.mozilla.firefox", "dev.vencord.vesktop"]
        {
            let icon = cache.icon_for_names(Some("hicolor"), &[name.to_string()], 32);
            let icon = icon.unwrap_or_else(|| panic!("{name} did not resolve"));
            assert!(icon.pixels().iter().any(|px| px.alpha() > 16), "{name} is blank");
        }
    }
}
