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
//! Pure-Rust system font discovery (direct TTF/OTF scan, zero `fontdb`) and
//! antialiased text rasterizer (`ab_glyph`) with bounded glyph alpha caching.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use tiny_skia::{Pixmap, PremultipliedColorU8};
use tracing::{debug, warn};

use crate::theme::color::Rgba;

const MAX_GLYPH_CACHE: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Justification {
    Left,
    #[default]
    Center,
    Right,
}

impl Justification {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Center,
        }
    }
}

struct CachedGlyph {
    min_x: i32,
    min_y: i32,
    width: i32,
    height: i32,
    alpha: Box<[u8]>,
}

#[derive(Clone)]
pub struct FontRenderer {
    font: Option<FontArc>,
    glyph_cache: Arc<Mutex<HashMap<(GlyphId, u16), CachedGlyph>>>,
}

impl FontRenderer {
    /// Construct a renderer that skips system font discovery and uses the built-in bitmap fallback.
    pub fn without_system_font() -> Self {
        Self {
            font: None,
            glyph_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Discover a clean sans-serif font on the system without scanning/mapping every font file.
    pub fn load(preferred_family: Option<&str>) -> Self {
        const DEFAULT_CANDIDATES: &[&str] = &[
            "DejaVu Sans",
            "Noto Sans",
            "Liberation Sans",
            "Adwaita Sans",
            "Cantarell",
            "FreeSans",
            "Ubuntu",
            "Inter",
            "Roboto",
            "Fira Sans",
            "IBM Plex Sans",
            "Hack",
            "JetBrains Mono",
        ];

        let mut candidates: Vec<&str> = Vec::with_capacity(DEFAULT_CANDIDATES.len() + 1);
        if let Some(f) = preferred_family {
            if !f.is_empty() && !f.eq_ignore_ascii_case("sans") {
                candidates.push(f);
            }
        }
        candidates.extend_from_slice(DEFAULT_CANDIDATES);

        let loaded = find_system_font(&candidates);
        if loaded.is_none() {
            warn!("No usable TTF/OTF system font found; using built-in bitmap fallback font");
        }

        Self {
            font: loaded,
            glyph_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn has_font(&self) -> bool {
        self.font.is_some()
    }

    pub fn line_height(&self, px_size: f32) -> f32 {
        let Some(ref font) = self.font else {
            return (px_size * 1.25).max(10.0);
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
        (scaled.ascent() - scaled.descent() + scaled.line_gap()).max(px_size)
    }

    pub fn measure_text(&self, text: &str, px_size: f32) -> f32 {
        let Some(ref font) = self.font else {
            return text.chars().count() as f32 * (px_size * 0.625).max(6.0);
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
        let mut width = 0.0f32;
        let mut prev = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                width += scaled.kern(p, gid);
            }
            width += scaled.h_advance(gid);
            prev = Some(gid);
        }
        width
    }

    /// Truncate text with `"..."` if wider than `max_width` in a single O(N) pass,
    /// returning `Cow::Borrowed` with zero allocations when it already fits.
    pub fn ellipsize_cow<'a>(&self, text: &'a str, px_size: f32, max_width: f32) -> Cow<'a, str> {
        if max_width <= 4.0 {
            return Cow::Borrowed("");
        }
        let ellipsis = "...";
        let ell_w = self.measure_text(ellipsis, px_size);
        let mut total_w = 0.0f32;
        let mut cut_byte = 0usize;
        let mut exceeded = false;

        if let Some(ref font) = self.font {
            let scaled = font.as_scaled(PxScale::from(px_size));
            let mut prev = None;
            for (byte_idx, ch) in text.char_indices() {
                let gid = font.glyph_id(ch);
                let adv = prev.map_or(0.0, |p| scaled.kern(p, gid)) + scaled.h_advance(gid);
                if total_w + adv + ell_w <= max_width {
                    cut_byte = byte_idx + ch.len_utf8();
                }
                total_w += adv;
                if total_w > max_width {
                    exceeded = true;
                    break;
                }
                prev = Some(gid);
            }
        } else {
            let adv = (px_size * 0.625).max(6.0);
            for (byte_idx, ch) in text.char_indices() {
                if total_w + adv + ell_w <= max_width {
                    cut_byte = byte_idx + ch.len_utf8();
                }
                total_w += adv;
                if total_w > max_width {
                    exceeded = true;
                    break;
                }
            }
        }

        if !exceeded {
            return Cow::Borrowed(text);
        }
        if ell_w >= max_width {
            return Cow::Borrowed("");
        }
        let mut out = String::with_capacity(cut_byte + ellipsis.len());
        out.push_str(&text[..cut_byte]);
        out.push_str(ellipsis);
        Cow::Owned(out)
    }

    /// Truncate text with `"..."` if wider than `max_width`.
    pub fn ellipsize(&self, text: &str, px_size: f32, max_width: f32) -> String {
        self.ellipsize_cow(text, px_size, max_width).into_owned()
    }

    /// Render single-line text onto a `tiny_skia::Pixmap`, clipped inside `[x, x + max_width)`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        y: f32,
        max_width: f32,
        height: f32,
        px_size: f32,
        color: Rgba,
        justify: Justification,
    ) {
        if text.is_empty() || max_width <= 1.0 {
            return;
        }
        let display_text = self.ellipsize_cow(text, px_size, max_width);
        if display_text.is_empty() {
            return;
        }
        let text_w = self.measure_text(&display_text, px_size);
        let start_x = match justify {
            Justification::Left => x,
            Justification::Center => x + ((max_width - text_w) * 0.5).max(0.0),
            Justification::Right => x + (max_width - text_w).max(0.0),
        };

        let Some(ref font) = self.font else {
            draw_bitmap_fallback(
                pixmap,
                &display_text,
                start_x,
                y,
                x,
                max_width,
                height,
                px_size,
                color,
            );
            return;
        };

        let scale = PxScale::from(px_size);
        let scaled = font.as_scaled(scale);
        let ascent = scaled.ascent();
        let descent = scaled.descent();
        let baseline_y = y + (height - (ascent - descent)) * 0.5 + ascent;
        let base_y_i = baseline_y.round() as i32;
        let size_key = (px_size.clamp(4.0, 256.0) * 4.0).round() as u16;

        let pm_w = pixmap.width() as i32;
        let pm_h = pixmap.height() as i32;
        let clip_min_x = x.floor().max(0.0) as i32;
        let clip_max_x = (x + max_width).ceil().min(pm_w as f32) as i32;
        let color_alpha = color.a as f32 / 255.0;
        let pixels = pixmap.pixels_mut();

        let mut cache = self.glyph_cache.lock().unwrap();
        let mut cursor_x = start_x;
        let mut prev = None;
        for ch in display_text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                cursor_x += scaled.kern(p, gid);
            }
            let pen_x = cursor_x.round() as i32;
            let key = (gid, size_key);
            if !cache.contains_key(&key) {
                if cache.len() >= MAX_GLYPH_CACHE {
                    let drop_n = cache.len() / 2;
                    let stale: Vec<_> = cache.keys().copied().take(drop_n).collect();
                    for key in stale {
                        cache.remove(&key);
                    }
                }
                let glyph = gid.with_scale_and_position(scale, ab_glyph::point(0.0, 0.0));
                let entry = if let Some(outlined) = font.outline_glyph(glyph) {
                    let b = outlined.px_bounds();
                    let min_x = b.min.x.floor() as i32;
                    let min_y = b.min.y.floor() as i32;
                    let w = (b.max.x.ceil() as i32 - min_x).max(0);
                    let h = (b.max.y.ceil() as i32 - min_y).max(0);
                    let mut alpha = vec![0u8; (w as usize) * (h as usize)];
                    if w > 0 && h > 0 {
                        outlined.draw(|gx, gy, cov| {
                            let idx = (gy as usize) * (w as usize) + (gx as usize);
                            if idx < alpha.len() {
                                alpha[idx] = (cov.clamp(0.0, 1.0) * 255.0).round() as u8;
                            }
                        });
                    }
                    CachedGlyph {
                        min_x,
                        min_y,
                        width: w,
                        height: h,
                        alpha: alpha.into_boxed_slice(),
                    }
                } else {
                    CachedGlyph {
                        min_x: 0,
                        min_y: 0,
                        width: 0,
                        height: 0,
                        alpha: Box::new([]),
                    }
                };
                cache.insert(key, entry);
            }
            if let Some(cg) = cache.get(&key) {
                let bx0 = pen_x + cg.min_x;
                let by0 = base_y_i + cg.min_y;
                for gy in 0..cg.height {
                    let py = by0 + gy;
                    if py < 0 || py >= pm_h {
                        continue;
                    }
                    let row = (gy as usize) * (cg.width as usize);
                    for gx in 0..cg.width {
                        let cov_u8 = cg.alpha[row + gx as usize];
                        if cov_u8 == 0 {
                            continue;
                        }
                        let px = bx0 + gx;
                        if px < clip_min_x || px >= clip_max_x {
                            continue;
                        }
                        let alpha = ((cov_u8 as f32 / 255.0) * color_alpha).clamp(0.0, 1.0);
                        if alpha <= 0.002 {
                            continue;
                        }
                        blend_pixel(pixels, pm_w, px, py, color, alpha);
                    }
                }
            }
            cursor_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
}

fn has_basic_latin_outlines(font: &FontArc) -> bool {
    ['A', 'a', '0'].iter().all(|&ch| {
        let gid = font.glyph_id(ch);
        gid.0 != 0 && font.outline_glyph(gid.with_scale(16.0)).is_some()
    })
}

fn font_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            dirs.push(PathBuf::from(xdg).join("fonts"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            dirs.push(PathBuf::from(&home).join(".local/share/fonts"));
            dirs.push(PathBuf::from(&home).join(".fonts"));
        }
    }
    dirs.push(PathBuf::from("/usr/local/share/fonts"));
    dirs.push(PathBuf::from("/usr/share/fonts"));
    dirs
}

fn collect_font_files(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_font_files(&path, depth - 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf") {
                out.push(path);
            }
        }
    }
}

fn normalize_font_key(s: &str) -> String {
    s.bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(|b| (b.to_ascii_lowercase()) as char)
        .collect()
}

fn is_regular_style_name(stem_lower: &str) -> i32 {
    let mut penalty = 0;
    for bad in ["bold", "italic", "oblique", "condensed", "narrow", "light", "thin", "black"] {
        if stem_lower.contains(bad) {
            penalty += 2;
        }
    }
    if stem_lower.contains("regular") {
        penalty -= 1;
    }
    penalty
}

fn read_sfnt_family_name(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).ok()?;
    let tag = &header[0..4];
    if tag != [0, 1, 0, 0] && tag != b"OTTO" && tag != b"true" {
        return None;
    }
    let num_tables = u16::from_be_bytes([header[4], header[5]]) as usize;
    if num_tables == 0 || num_tables > 64 {
        return None;
    }
    let mut dir = vec![0u8; num_tables * 16];
    file.read_exact(&mut dir).ok()?;
    let mut name_offset = None;
    let mut name_len = 0usize;
    for chunk in dir.chunks_exact(16) {
        if &chunk[0..4] == b"name" {
            name_offset =
                Some(u32::from_be_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]) as u64);
            name_len = u32::from_be_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]) as usize;
            break;
        }
    }
    let offset = name_offset?;
    if name_len < 6 || name_len > 256 * 1024 {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut data = vec![0u8; name_len];
    file.read_exact(&mut data).ok()?;
    family_from_name_table(&data)
}

/// Family name from an SFNT (`name` id 16, else id 1). Garbage returns `None`.
pub fn sfnt_family_name(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 12 || bytes.len() > 16 * 1024 * 1024 {
        return None;
    }
    let tag = &bytes[0..4];
    if tag != [0, 1, 0, 0] && tag != b"OTTO" && tag != b"true" {
        return None;
    }
    let num_tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let dir_end = 12usize.checked_add(num_tables.min(64).checked_mul(16)?)?;
    if dir_end > bytes.len() {
        return None;
    }
    let table_dir = &bytes[12..dir_end];
    let mut name_offset = None;
    let mut name_len = 0usize;
    for chunk in table_dir.chunks_exact(16) {
        if &chunk[0..4] == b"name" {
            name_offset = Some(u32::from_be_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]));
            name_len = u32::from_be_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]) as usize;
            break;
        }
    }
    let offset = name_offset? as usize;
    if name_len < 6 || name_len > 256 * 1024 {
        return None;
    }
    let name_end = offset.checked_add(name_len)?;
    if name_end > bytes.len() {
        return None;
    }
    let data = &bytes[offset..name_end];
    family_from_name_table(data)
}

fn family_from_name_table(data: &[u8]) -> Option<String> {
    if data.len() < 6 {
        return None;
    }
    let count = u16::from_be_bytes([data[2], data[3]]) as usize;
    let str_offset = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut family_1 = None;
    for i in 0..count {
        let rec = 6 + i * 12;
        if rec + 12 > data.len() {
            break;
        }
        let platform = u16::from_be_bytes([data[rec], data[rec + 1]]);
        let name_id = u16::from_be_bytes([data[rec + 6], data[rec + 7]]);
        if name_id != 1 && name_id != 16 {
            continue;
        }
        let len = u16::from_be_bytes([data[rec + 8], data[rec + 9]]) as usize;
        let off = u16::from_be_bytes([data[rec + 10], data[rec + 11]]) as usize;
        let start = str_offset.checked_add(off)?;
        let end = start.checked_add(len)?;
        if end > data.len() {
            continue;
        }
        let decoded = if platform == 3 || platform == 0 {
            let units: Vec<u16> = data[start..end]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).ok()
        } else if platform == 1 {
            Some(String::from_utf8_lossy(&data[start..end]).into_owned())
        } else {
            None
        };
        if let Some(name) = decoded {
            if !name.trim().is_empty() {
                if name_id == 16 {
                    return Some(name);
                }
                if family_1.is_none() {
                    family_1 = Some(name);
                }
            }
        }
    }
    family_1
}

fn load_font_file(path: &Path) -> Option<FontArc> {
    if let Some(mapped) = MappedFont::open(path) {
        let font = FontArc::new(mapped);
        return has_basic_latin_outlines(&font).then_some(font);
    }
    let data = fs::read(path).ok()?;
    ab_glyph::FontVec::try_from_vec(data).ok().map(FontArc::from).filter(has_basic_latin_outlines)
}

struct MappedBytes {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for MappedBytes {}
unsafe impl Sync for MappedBytes {}

impl Drop for MappedBytes {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
        }
    }
}

/// File-backed font. The parsed face borrows the mapping, which stays out of
/// the anonymous heap and can be reclaimed by the kernel.
struct MappedFont {
    face: ab_glyph::FontRef<'static>,
    _keep: Arc<MappedBytes>,
}

impl MappedFont {
    fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        if len == 0 || len > 64 * 1024 * 1024 {
            return None;
        }
        let len = len as usize;
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return None;
        }
        let keep = Arc::new(MappedBytes {
            ptr: ptr.cast(),
            len,
        });
        let slice = unsafe { std::slice::from_raw_parts(keep.ptr, keep.len) };
        let face = ab_glyph::FontRef::try_from_slice(slice).ok()?;
        // The face points into the mapping, not into `MappedBytes`. Moving the
        // struct does not move those pages. `face` is dropped before `_keep`.
        let face: ab_glyph::FontRef<'static> = unsafe { std::mem::transmute(face) };
        Some(Self {
            face,
            _keep: keep,
        })
    }
}

impl Font for MappedFont {
    fn units_per_em(&self) -> Option<f32> {
        self.face.units_per_em()
    }

    fn ascent_unscaled(&self) -> f32 {
        self.face.ascent_unscaled()
    }

    fn descent_unscaled(&self) -> f32 {
        self.face.descent_unscaled()
    }

    fn line_gap_unscaled(&self) -> f32 {
        self.face.line_gap_unscaled()
    }

    fn italic_angle(&self) -> f32 {
        self.face.italic_angle()
    }

    fn glyph_id(&self, c: char) -> GlyphId {
        self.face.glyph_id(c)
    }

    fn h_advance_unscaled(&self, id: GlyphId) -> f32 {
        self.face.h_advance_unscaled(id)
    }

    fn h_side_bearing_unscaled(&self, id: GlyphId) -> f32 {
        self.face.h_side_bearing_unscaled(id)
    }

    fn v_advance_unscaled(&self, id: GlyphId) -> f32 {
        self.face.v_advance_unscaled(id)
    }

    fn v_side_bearing_unscaled(&self, id: GlyphId) -> f32 {
        self.face.v_side_bearing_unscaled(id)
    }

    fn kern_unscaled(&self, first: GlyphId, second: GlyphId) -> f32 {
        self.face.kern_unscaled(first, second)
    }

    fn outline(&self, id: GlyphId) -> Option<ab_glyph::Outline> {
        self.face.outline(id)
    }

    fn glyph_count(&self) -> usize {
        self.face.glyph_count()
    }

    fn codepoint_ids(&self) -> ab_glyph::CodepointIdIter<'_> {
        self.face.codepoint_ids()
    }

    fn glyph_raster_image2(
        &self,
        id: GlyphId,
        pixel_size: u16,
    ) -> Option<ab_glyph::v2::GlyphImage<'_>> {
        self.face.glyph_raster_image2(id, pixel_size)
    }
}

fn find_system_font(candidates: &[&str]) -> Option<FontArc> {
    let mut files = Vec::new();
    for dir in font_search_dirs() {
        collect_font_files(&dir, 5, &mut files);
    }
    if files.is_empty() {
        return None;
    }

    // Build normalized filename metadata once (no full file reads).
    let indexed: Vec<(usize, String, i32)> = files
        .iter()
        .enumerate()
        .filter_map(|(idx, path)| {
            let stem = path.file_stem()?.to_str()?;
            let lower = stem.to_ascii_lowercase();
            let norm = normalize_font_key(&lower);
            Some((idx, norm, is_regular_style_name(&lower)))
        })
        .collect();

    // Pass 1: fast filename match for candidates in preference order.
    for &fam in candidates {
        let key = normalize_font_key(fam);
        if key.is_empty() {
            continue;
        }
        let mut matches: Vec<(i32, usize, usize)> = indexed
            .iter()
            .filter(|(_, norm, _)| norm.starts_with(&key))
            .map(|&(idx, ref norm, pen)| (pen, norm.len(), idx))
            .collect();
        matches.sort_unstable();
        for (_, _, idx) in matches {
            if let Some(font) = load_font_file(&files[idx]) {
                debug!("Loaded font family '{}' from {}", fam, files[idx].display());
                return Some(font);
            }
        }
    }

    // Pass 2: SFNT `name` table check for preferred family (first candidate only) when filename differed.
    if let Some(&preferred) = candidates.first() {
        let key = normalize_font_key(preferred);
        if !key.is_empty() {
            for (idx, _, pen) in &indexed {
                if *pen > 1 {
                    continue;
                }
                if let Some(name) = read_sfnt_family_name(&files[*idx]) {
                    if normalize_font_key(&name) == key {
                        if let Some(font) = load_font_file(&files[*idx]) {
                            debug!(
                                "Loaded font family '{}' (SFNT) from {}",
                                preferred,
                                files[*idx].display()
                            );
                            return Some(font);
                        }
                    }
                }
            }
        }
    }

    // Pass 3: first usable non-emoji/non-symbol regular font.
    let mut fallback: Vec<(i32, usize)> = indexed
        .iter()
        .filter(|(idx, norm, _)| {
            let p = files[*idx].to_string_lossy().to_ascii_lowercase();
            !norm.contains("emoji")
                && !norm.contains("symbol")
                && !norm.contains("icons")
                && !p.contains("noto-color-emoji")
                && !p.contains("math")
        })
        .map(|&(idx, _, pen)| (pen, idx))
        .collect();
    fallback.sort_unstable();
    for (_, idx) in fallback.into_iter().take(16) {
        if let Some(font) = load_font_file(&files[idx]) {
            debug!("Loaded fallback font from {}", files[idx].display());
            return Some(font);
        }
    }

    None
}

#[inline]
fn blend_pixel(
    pixels: &mut [PremultipliedColorU8],
    pm_w: i32,
    px: i32,
    py: i32,
    color: Rgba,
    alpha: f32,
) {
    let idx = (py as usize) * (pm_w as usize) + (px as usize);
    let dst = pixels[idx];
    let inv = 1.0 - alpha;
    let sr = (color.r as f32) * alpha;
    let sg = (color.g as f32) * alpha;
    let sb = (color.b as f32) * alpha;
    let sa = 255.0 * alpha;
    let r = (sr + dst.red() as f32 * inv).round().clamp(0.0, 255.0) as u8;
    let g = (sg + dst.green() as f32 * inv).round().clamp(0.0, 255.0) as u8;
    let b = (sb + dst.blue() as f32 * inv).round().clamp(0.0, 255.0) as u8;
    let a = (sa + dst.alpha() as f32 * inv).round().clamp(0.0, 255.0) as u8;
    pixels[idx] =
        PremultipliedColorU8::from_rgba(r, g, b, a).unwrap_or(PremultipliedColorU8::TRANSPARENT);
}

#[allow(clippy::too_many_arguments)]
fn draw_bitmap_fallback(
    pixmap: &mut Pixmap,
    text: &str,
    start_x: f32,
    y: f32,
    clip_x: f32,
    max_width: f32,
    height: f32,
    px_size: f32,
    color: Rgba,
) {
    let pm_w = pixmap.width() as i32;
    let pm_h = pixmap.height() as i32;
    let clip_min_x = clip_x.floor().max(0.0) as i32;
    let clip_max_x = (clip_x + max_width).ceil().min(pm_w as f32) as i32;
    let alpha = (color.a as f32 / 255.0).clamp(0.0, 1.0);
    if alpha <= 0.002 {
        return;
    }

    let adv = (px_size * 0.625).max(6.0);
    let glyph_h = (px_size * 0.85).max(8.0);
    let top_y = y + (height - glyph_h) * 0.5;
    let cell_w = adv.round().max(1.0) as i32;
    let cell_h = glyph_h.round().max(1.0) as i32;
    let pixels = pixmap.pixels_mut();

    let mut cursor_x = start_x;
    for ch in text.chars() {
        let rows = bitmap_glyph(ch);
        let base_x = cursor_x.round() as i32;
        let base_y = top_y.round() as i32;
        for dy in 0..cell_h {
            let src_y = ((dy * 8) / cell_h).min(7) as usize;
            let row = rows[src_y];
            if row == 0 {
                continue;
            }
            let py = base_y + dy;
            if py < 0 || py >= pm_h {
                continue;
            }
            for dx in 0..cell_w {
                let src_x = ((dx * 8) / cell_w).min(7) as usize;
                if (row & (0x80 >> src_x)) == 0 {
                    continue;
                }
                let px = base_x + dx;
                if px < clip_min_x || px >= clip_max_x {
                    continue;
                }
                blend_pixel(pixels, pm_w, px, py, color, alpha);
            }
        }
        cursor_x += adv;
    }
}

/// Built-in 8×8 monochrome bitmap font covering printable ASCII (0x20..=0x7E) and Russian Cyrillic.
fn bitmap_glyph(ch: char) -> [u8; 8] {
    match ch {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x18, 0x3C, 0x3C, 0x18, 0x18, 0x00, 0x18, 0x00],
        '"' => [0x6C, 0x6C, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x00, 0x00],
        '$' => [0x18, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x18, 0x00],
        '%' => [0x62, 0x64, 0x08, 0x10, 0x26, 0x46, 0x00, 0x00],
        '&' => [0x38, 0x4C, 0x38, 0x4E, 0x44, 0x3A, 0x00, 0x00],
        '\'' => [0x18, 0x18, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00],
        ')' => [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00],
        '*' => [0x00, 0x24, 0x18, 0x7E, 0x18, 0x24, 0x00, 0x00],
        '+' => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30, 0x00],
        '-' | '–' | '—' => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
        '/' => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x00, 0x00],
        '0' => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00],
        '1' => [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00],
        '2' => [0x3C, 0x66, 0x06, 0x0C, 0x30, 0x60, 0x7E, 0x00],
        '3' => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
        '4' => [0x0C, 0x1C, 0x3C, 0x6C, 0x7E, 0x0C, 0x0C, 0x00],
        '5' => [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00],
        '6' => [0x1C, 0x30, 0x60, 0x7C, 0x66, 0x66, 0x3C, 0x00],
        '7' => [0x7E, 0x66, 0x0C, 0x18, 0x18, 0x18, 0x18, 0x00],
        '8' => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00],
        '9' => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00],
        ':' => [0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x00],
        ';' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00],
        '<' => [0x06, 0x0C, 0x18, 0x30, 0x18, 0x0C, 0x06, 0x00],
        '=' => [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00],
        '>' => [0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00],
        '?' => [0x3C, 0x66, 0x06, 0x0C, 0x18, 0x00, 0x18, 0x00],
        '@' => [0x3C, 0x66, 0x6E, 0x6A, 0x6E, 0x60, 0x3C, 0x00],
        'A' => [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00],
        'B' => [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        'C' => [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00],
        'D' => [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00],
        'E' => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00],
        'F' => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x60, 0x00],
        'G' => [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00],
        'H' => [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00],
        'I' => [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        'J' => [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00],
        'K' => [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00],
        'L' => [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00],
        'M' => [0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x00],
        'N' => [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00],
        'O' => [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        'P' => [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00],
        'Q' => [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00],
        'R' => [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00],
        'S' => [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00],
        'T' => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        'U' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        'V' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        'W' => [0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00],
        'X' => [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00],
        'Y' => [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00],
        'Z' => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00],
        '[' => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00],
        '\\' => [0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x00, 0x00],
        ']' => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00],
        '^' => [0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00],
        '`' => [0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00],
        'a' => [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x3E, 0x00],
        'b' => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00],
        'c' => [0x00, 0x00, 0x3C, 0x66, 0x60, 0x66, 0x3C, 0x00],
        'd' => [0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x00],
        'e' => [0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00],
        'f' => [0x1C, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x00],
        'g' => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x3C],
        'h' => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00],
        'i' => [0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x3C, 0x00],
        'j' => [0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x0C, 0x6C, 0x38],
        'k' => [0x60, 0x60, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0x00],
        'l' => [0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        'm' => [0x00, 0x00, 0x76, 0x7F, 0x6B, 0x6B, 0x63, 0x00],
        'n' => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00],
        'o' => [0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        'p' => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60],
        'q' => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x06],
        'r' => [0x00, 0x00, 0x7C, 0x66, 0x60, 0x60, 0x60, 0x00],
        's' => [0x00, 0x00, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x00],
        't' => [0x30, 0x30, 0x7C, 0x30, 0x30, 0x36, 0x1C, 0x00],
        'u' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00],
        'v' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        'w' => [0x00, 0x00, 0x63, 0x6B, 0x6B, 0x7F, 0x36, 0x00],
        'x' => [0x00, 0x00, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x00],
        'y' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x3C],
        'z' => [0x00, 0x00, 0x7E, 0x0C, 0x18, 0x30, 0x7E, 0x00],
        '{' => [0x0E, 0x18, 0x18, 0x70, 0x18, 0x18, 0x0E, 0x00],
        '|' => [0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x18, 0x00],
        '}' => [0x70, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x70, 0x00],
        '~' => [0x32, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        // Russian Cyrillic uppercase
        'А' => [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00],
        'Б' => [0x7E, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        'В' => [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        'Г' => [0x7E, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x00],
        'Д' => [0x3C, 0x66, 0x66, 0x66, 0x66, 0xFF, 0xC3, 0x00],
        'Е' => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00],
        'Ё' => [0x24, 0x7E, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00],
        'Ж' => [0xDB, 0xDB, 0x7E, 0x3C, 0x7E, 0xDB, 0xDB, 0x00],
        'З' => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
        'И' => [0x66, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x66, 0x00],
        'Й' => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x66, 0x00],
        'К' => [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00],
        'Л' => [0x1E, 0x36, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00],
        'М' => [0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x00],
        'Н' => [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00],
        'О' => [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        'П' => [0x7E, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00],
        'Р' => [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00],
        'С' => [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00],
        'Т' => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        'У' => [0x66, 0x66, 0x66, 0x3E, 0x06, 0x66, 0x3C, 0x00],
        'Ф' => [0x18, 0x7E, 0xDB, 0xDB, 0x7E, 0x18, 0x18, 0x00],
        'Х' => [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00],
        'Ц' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x7F, 0x03, 0x00],
        'Ч' => [0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x06, 0x00],
        'Ш' => [0xDB, 0xDB, 0xDB, 0xDB, 0xDB, 0xDB, 0xFF, 0x00],
        'Щ' => [0xDB, 0xDB, 0xDB, 0xDB, 0xDB, 0xFF, 0x01, 0x00],
        'Ъ' => [0x70, 0x30, 0x3C, 0x36, 0x36, 0x36, 0x3C, 0x00],
        'Ы' => [0x62, 0x62, 0x7A, 0x66, 0x66, 0x66, 0x7A, 0x00],
        'Ь' => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00],
        'Э' => [0x3C, 0x66, 0x06, 0x3E, 0x06, 0x66, 0x3C, 0x00],
        'Ю' => [0xCE, 0xDB, 0xDB, 0xFB, 0xDB, 0xDB, 0xCE, 0x00],
        'Я' => [0x3E, 0x66, 0x66, 0x3E, 0x1E, 0x36, 0x66, 0x00],
        // Russian Cyrillic lowercase
        'а' => [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x3E, 0x00],
        'б' => [0x1C, 0x30, 0x7C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        'в' => [0x00, 0x00, 0x7C, 0x66, 0x7C, 0x66, 0x7C, 0x00],
        'г' => [0x00, 0x00, 0x7E, 0x60, 0x60, 0x60, 0x60, 0x00],
        'д' => [0x00, 0x00, 0x3C, 0x66, 0x66, 0x7E, 0xC3, 0x00],
        'е' => [0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00],
        'ё' => [0x24, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00],
        'ж' => [0x00, 0x00, 0xDB, 0x7E, 0x3C, 0x7E, 0xDB, 0x00],
        'з' => [0x00, 0x00, 0x3C, 0x06, 0x1C, 0x06, 0x3C, 0x00],
        'и' => [0x00, 0x00, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x00],
        'й' => [0x3C, 0x00, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x00],
        'к' => [0x00, 0x00, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0x00],
        'л' => [0x00, 0x00, 0x1E, 0x36, 0x66, 0x66, 0x66, 0x00],
        'м' => [0x00, 0x00, 0x63, 0x77, 0x7F, 0x6B, 0x63, 0x00],
        'н' => [0x00, 0x00, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00],
        'о' => [0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        'п' => [0x00, 0x00, 0x7E, 0x66, 0x66, 0x66, 0x66, 0x00],
        'р' => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60],
        'с' => [0x00, 0x00, 0x3C, 0x66, 0x60, 0x66, 0x3C, 0x00],
        'т' => [0x00, 0x00, 0x7E, 0x18, 0x18, 0x18, 0x18, 0x00],
        'у' => [0x00, 0x00, 0x66, 0x66, 0x3E, 0x06, 0x3C, 0x00],
        'ф' => [0x00, 0x18, 0x7E, 0xDB, 0x7E, 0x18, 0x18, 0x00],
        'х' => [0x00, 0x00, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x00],
        'ц' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x7F, 0x03, 0x00],
        'ч' => [0x00, 0x00, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x00],
        'ш' => [0x00, 0x00, 0xDB, 0xDB, 0xDB, 0xDB, 0xFF, 0x00],
        'щ' => [0x00, 0x00, 0xDB, 0xDB, 0xDB, 0xFF, 0x01, 0x00],
        'ъ' => [0x00, 0x00, 0x70, 0x3C, 0x36, 0x36, 0x3C, 0x00],
        'ы' => [0x00, 0x00, 0x62, 0x7A, 0x66, 0x66, 0x7A, 0x00],
        'ь' => [0x00, 0x00, 0x60, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        'э' => [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x06, 0x3C, 0x00],
        'ю' => [0x00, 0x00, 0xCE, 0xDB, 0xFB, 0xDB, 0xCE, 0x00],
        'я' => [0x00, 0x00, 0x3E, 0x66, 0x3E, 0x36, 0x66, 0x00],
        // Replacement box for unknown glyphs
        _ => [0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0x00],
    }
}
