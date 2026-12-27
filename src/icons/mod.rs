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
    themes: HashMap<PathBuf, ThemeIndex>,
    decoded: HashMap<(String, String, u32), Option<Pixmap>>,
}

impl Default for AppIconCache {
    fn default() -> Self {
        Self {
            extra_bases: Vec::new(),
            themes: HashMap::new(),
            decoded: HashMap::new(),
        }
    }
}

impl AppIconCache {
    /// Icon named `app_id` in `theme`, then `fallback` when that name is missing.
    pub fn icon_for_app(
        &mut self,
        theme: Option<&str>,
        app_id: &str,
        fallback: &str,
        size: u32,
    ) -> Option<Pixmap> {
        let size = size.clamp(1, 256);
        let theme_name = theme.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("hicolor");
        if let Some(icon) = self.lookup_name(theme_name, app_id, size) {
            return Some(icon);
        }
        if !fallback.is_empty() && !fallback.eq_ignore_ascii_case(app_id) {
            return self.lookup_name(theme_name, fallback, size);
        }
        None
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
    Some(pix)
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
        let found =
            self.find_file(theme_name, name, size).and_then(|path| decode_icon(&path, size));
        self.decoded.insert(key, found.clone());
        found
    }

    fn find_file(&mut self, theme_name: &str, name: &str, size: u32) -> Option<PathBuf> {
        let bases = icon_bases(&self.extra_bases);
        self.find_file_bfs(theme_name, name, size, &bases)
    }

    fn find_file_bfs(
        &mut self,
        theme_name: &str,
        name: &str,
        size: u32,
        bases: &[PathBuf],
    ) -> Option<PathBuf> {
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
            if let Some(root) = find_theme_root(bases, &theme) {
                let index = self.theme_index(&root);
                for parent in index.inherits.clone() {
                    if !queue.iter().any(|q| q.eq_ignore_ascii_case(&parent)) {
                        queue.push(parent);
                    }
                }
                if let Some(path) = file_in_theme(&root, &index.dirs, name, size) {
                    return Some(path);
                }
            }
        }
        if !seen.contains("hicolor") {
            if let Some(root) = find_theme_root(bases, "hicolor") {
                let index = self.theme_index(&root);
                if let Some(path) = file_in_theme(&root, &index.dirs, name, size) {
                    return Some(path);
                }
            }
        }
        pixmap_fallback(bases, name)
    }

    fn theme_index(&mut self, root: &Path) -> ThemeIndex {
        if let Some(index) = self.themes.get(root) {
            return ThemeIndex {
                inherits: index.inherits.clone(),
                dirs: index
                    .dirs
                    .iter()
                    .map(|d| IconDir {
                        name: d.name.clone(),
                        size: d.size,
                        scale: d.scale,
                        min_size: d.min_size,
                        max_size: d.max_size,
                        threshold: d.threshold,
                        typ: d.typ,
                    })
                    .collect(),
            };
        }
        let index = parse_index(&root.join("index.theme"));
        self.themes.insert(root.to_path_buf(), clone_index(&index));
        index
    }
}

fn clone_index(index: &ThemeIndex) -> ThemeIndex {
    ThemeIndex {
        inherits: index.inherits.clone(),
        dirs: index
            .dirs
            .iter()
            .map(|d| IconDir {
                name: d.name.clone(),
                size: d.size,
                scale: d.scale,
                min_size: d.min_size,
                max_size: d.max_size,
                threshold: d.threshold,
                typ: d.typ,
            })
            .collect(),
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

fn find_theme_root(bases: &[PathBuf], theme: &str) -> Option<PathBuf> {
    bases.iter().find_map(|base| {
        let root = base.join(theme);
        root.join("index.theme").is_file().then_some(root)
    })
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

fn file_in_theme(root: &Path, dirs: &[IconDir], name: &str, size: u32) -> Option<PathBuf> {
    let mut order: Vec<usize> = (0..dirs.len()).collect();
    order.sort_by_key(|&i| dir_distance(&dirs[i], size as i32));
    for i in order {
        let sub = root.join(&dirs[i].name);
        for ext in ["png", "svg"] {
            let path = sub.join(format!("{name}.{ext}"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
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
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let rgba = to_rgba(info.color_type, bytes)?;
    let src = pixmap_from_rgba(info.width, info.height, &rgba)?;
    Some(scale_nearest(&src, size))
}

fn to_rgba(color: png::ColorType, bytes: &[u8]) -> Option<Vec<u8>> {
    match color {
        png::ColorType::Rgba => Some(bytes.to_vec()),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(bytes.len() / 3 * 4);
            for c in bytes.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            Some(out)
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(bytes.len() / 2 * 4);
            for c in bytes.chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], c[1]]);
            }
            Some(out)
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(bytes.len() * 4);
            for c in bytes {
                out.extend_from_slice(&[*c, *c, *c, 255]);
            }
            Some(out)
        }
        _ => None,
    }
}

fn pixmap_from_rgba(w: u32, h: u32, rgba: &[u8]) -> Option<Pixmap> {
    if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        return None;
    }
    let mut pixmap = Pixmap::new(w, h)?;
    for (i, px) in pixmap.pixels_mut().iter_mut().enumerate() {
        let o = i * 4;
        let a = rgba[o + 3];
        let r = premultiply(rgba[o], a);
        let g = premultiply(rgba[o + 1], a);
        let b = premultiply(rgba[o + 2], a);
        *px = PremultipliedColorU8::from_rgba(r, g, b, a)
            .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
    Some(pixmap)
}

fn premultiply(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

fn scale_nearest(src: &Pixmap, size: u32) -> Pixmap {
    if src.width() == size && src.height() == size {
        return src.clone();
    }
    let Some(mut dst) = Pixmap::new(size, size) else {
        return src.clone();
    };
    let sw = src.width().max(1);
    let sh = src.height().max(1);
    for y in 0..size {
        for x in 0..size {
            let sx = (x * sw / size).min(sw - 1);
            let sy = (y * sh / size).min(sh - 1);
            if let Some(c) = src.pixel(sx, sy) {
                dst.pixels_mut()[(y * size + x) as usize] = c;
            }
        }
    }
    dst
}

fn decode_svg(path: &Path, size: u32) -> Option<Pixmap> {
    let mut file = File::open(path).ok()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
    let src = tree.size();
    if src.width() <= 0.0 || src.height() <= 0.0 {
        return None;
    }
    let scale = (size as f32 / src.width()).min(size as f32 / src.height());
    let mut pixmap = Pixmap::new(size, size)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap)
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
    }
}
