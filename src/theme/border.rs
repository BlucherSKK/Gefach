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
//! Textured and per-side colored border styles with 3-regime PNG tiling.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tiny_skia::{Paint, Pixmap, PremultipliedColorU8};
use tracing::warn;

use crate::theme::color::Rgba;
use crate::theme::render::fill_rounded_rect;

const MAX_TEXTURE_SPEC_BYTES: usize = 12 * 1024 * 1024;
const MAX_TEXTURE_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct BorderTexture {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA8 pixels, length == width * height * 4.
    pub pixels: Arc<[u8]>,
}

impl PartialEq for BorderTexture {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.pixels, &other.pixels)
            && self.width == other.width
            && self.height == other.height
        {
            return true;
        }
        self.width == other.width && self.height == other.height && self.pixels == other.pixels
    }
}

impl Eq for BorderTexture {}

impl BorderTexture {
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let need = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || pixels.len() != need {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels: Arc::from(pixels),
        })
    }

    pub fn load(spec: &str, base_dir: Option<&Path>) -> Option<Arc<Self>> {
        let trimmed = spec.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_TEXTURE_SPEC_BYTES {
            return None;
        }

        if let Some(b64) = strip_base64_prefix(trimmed) {
            let Some(bytes) = decode_base64(b64) else {
                warn!("Invalid base64 PNG border texture");
                return None;
            };
            let Some((w, h, rgba)) = crate::icons::decode_png_rgba(&bytes) else {
                warn!("Failed to decode base64 PNG border texture");
                return None;
            };
            return Self::from_rgba(w, h, rgba).map(Arc::new);
        }

        let path = resolve_texture_path(trimmed, base_dir)?;
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(err) => {
                warn!("Failed to open border texture {}: {err}", path.display());
                return None;
            }
        };
        let mut bytes = Vec::new();
        if let Err(err) = file.take(MAX_TEXTURE_FILE_BYTES).read_to_end(&mut bytes) {
            warn!("Failed to read border texture {}: {err}", path.display());
            return None;
        }
        let Some((w, h, rgba)) = crate::icons::decode_png_rgba(&bytes) else {
            warn!("Failed to decode PNG border texture {}", path.display());
            return None;
        };
        Self::from_rgba(w, h, rgba).map(Arc::new)
    }

    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let x = x.min(self.width - 1) as usize;
        let y = y.min(self.height - 1) as usize;
        let i = (y * self.width as usize + x) * 4;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2], self.pixels[i + 3]]
    }
}

#[derive(Debug, Clone)]
pub enum BorderStyle {
    Color(Rgba),
    SideColor {
        up: Rgba,
        down: Rgba,
        left: Rgba,
        right: Rgba,
    },
    Texture {
        texture: Arc<BorderTexture>,
        fallback: Rgba,
    },
}

impl Default for BorderStyle {
    fn default() -> Self {
        Self::Color(Rgba::rgb(0xaa, 0xaa, 0xaa))
    }
}

impl PartialEq for BorderStyle {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Color(a), Self::Color(b)) => a == b,
            (
                Self::SideColor {
                    up: au,
                    down: ad,
                    left: al,
                    right: ar,
                },
                Self::SideColor {
                    up: bu,
                    down: bd,
                    left: bl,
                    right: br,
                },
            ) => au == bu && ad == bd && al == bl && ar == br,
            (
                Self::Texture {
                    texture: at,
                    fallback: af,
                },
                Self::Texture {
                    texture: bt,
                    fallback: bf,
                },
            ) => af == bf && at == bt,
            _ => false,
        }
    }
}

impl Eq for BorderStyle {}

impl BorderStyle {
    pub fn primary_color(&self) -> Rgba {
        match self {
            Self::Color(c) => *c,
            Self::SideColor {
                up,
                ..
            } => *up,
            Self::Texture {
                fallback,
                ..
            } => *fallback,
        }
    }

    pub fn needs_pixel_sides(&self) -> bool {
        !matches!(self, Self::Color(_))
    }

    pub fn cache_tag(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        let mix = |h: &mut u64, v: u64| {
            *h ^= v;
            *h = h.wrapping_mul(0x100000001b3);
        };
        let pack = |c: Rgba| u64::from(u32::from_le_bytes([c.r, c.g, c.b, c.a]));
        match self {
            Self::Color(c) => {
                mix(&mut h, 1);
                mix(&mut h, pack(*c));
            }
            Self::SideColor {
                up,
                down,
                left,
                right,
            } => {
                mix(&mut h, 2);
                mix(&mut h, pack(*up));
                mix(&mut h, pack(*down));
                mix(&mut h, pack(*left));
                mix(&mut h, pack(*right));
            }
            Self::Texture {
                texture,
                fallback,
            } => {
                mix(&mut h, 3);
                mix(&mut h, pack(*fallback));
                mix(&mut h, Arc::as_ptr(texture) as usize as u64);
                mix(&mut h, u64::from(texture.width));
                mix(&mut h, u64::from(texture.height));
            }
        }
        h
    }

    /// Parse a single `themerc` value string into a `BorderStyle`.
    /// Supports hex/CSS colors, `texture <path|base64>`, and
    /// `sidecolor <up> <down> <left> <right>`.
    pub fn parse_themerc(value: &str, base_dir: Option<&Path>, fallback: Rgba) -> Option<Self> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return None;
        }
        let first = trimmed.split(',').next().unwrap_or(trimmed).trim();
        let mut parts = first.split_whitespace();
        let head = parts.next()?.to_ascii_lowercase();
        if head == "texture" {
            let spec = first.get("texture".len()..).unwrap_or("").trim();
            let tex = BorderTexture::load(spec, base_dir)?;
            return Some(Self::Texture {
                texture: tex,
                fallback,
            });
        }
        if head == "sidecolor" {
            let up = parts.next().and_then(Rgba::parse).unwrap_or(fallback);
            let down = parts.next().and_then(Rgba::parse).unwrap_or(up);
            let left = parts.next().and_then(Rgba::parse).unwrap_or(up);
            let right = parts.next().and_then(Rgba::parse).unwrap_or(left);
            return Some(Self::SideColor {
                up,
                down,
                left,
                right,
            });
        }
        Rgba::parse(first).map(Self::Color)
    }
}

fn strip_base64_prefix(spec: &str) -> Option<&str> {
    let lower_prefix: String = spec.chars().take(32).collect::<String>().to_ascii_lowercase();
    if lower_prefix.starts_with("data:image/png;base64,") {
        return spec.split_once(',').map(|(_, rest)| rest);
    }
    if lower_prefix.starts_with("base64:") {
        return spec.split_once(':').map(|(_, rest)| rest);
    }
    let mut head = String::with_capacity(12);
    for b in spec.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        head.push(b as char);
        if head.len() >= 11 {
            break;
        }
    }
    if head.starts_with("iVBORw0KGgo")
        && spec.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=') || b.is_ascii_whitespace()
        })
    {
        return Some(spec);
    }
    None
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut clean = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            clean.push(b);
        }
    }
    if clean.is_empty() || clean.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    let mut saw_pad = false;
    for chunk in clean.chunks_exact(4) {
        if saw_pad {
            return None;
        }
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                pad += 1;
                vals[i] = 0;
            } else {
                if pad > 0 {
                    return None;
                }
                vals[i] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
            }
        }
        if pad > 2 {
            return None;
        }
        if pad > 0 {
            saw_pad = true;
        }
        let n = (u32::from(vals[0]) << 18)
            | (u32::from(vals[1]) << 12)
            | (u32::from(vals[2]) << 6)
            | u32::from(vals[3]);
        out.push(((n >> 16) & 0xff) as u8);
        if pad < 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if pad < 1 {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

fn resolve_texture_path(raw: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        let home = std::env::var_os("HOME")?;
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(raw)
    };
    if expanded.is_relative() {
        if let Some(base) = base_dir {
            let candidate = base.join(&expanded);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    Some(expanded)
}

/// Sample one premultiplied RGBA pixel from `tex` at full-frame coordinate `(fx, fy)`
/// inside an `(outer_w, outer_h)` frame with border width `bw`.
pub fn sample_border_texture(
    tex: &BorderTexture,
    outer_w: i32,
    outer_h: i32,
    bw: i32,
    fx: i32,
    fy: i32,
) -> [u8; 4] {
    let tw = tex.width;
    let th = tex.height;
    let bw_u = bw.max(1) as u32;
    let ow = outer_w.max(1) as u32;
    let oh = outer_h.max(1) as u32;
    let x = fx.clamp(0, outer_w.max(1) - 1) as u32;
    let y = fy.clamp(0, outer_h.max(1) - 1) as u32;

    if tw > 3 * bw_u && th > 3 * bw_u {
        // Regime A: corners + sequential edge strips, wrapping to texture copy when exhausted.
        let on_left = x < bw_u;
        let on_right = x >= ow.saturating_sub(bw_u);
        let on_top = y < bw_u;
        let on_bottom = y >= oh.saturating_sub(bw_u);

        if on_left && on_top {
            return tex.pixel(x, y);
        }
        if on_right && on_top {
            let lx = x - ow.saturating_sub(bw_u);
            return tex.pixel(tw - bw_u + lx, y);
        }
        if on_left && on_bottom {
            let ly = y - oh.saturating_sub(bw_u);
            return tex.pixel(x, th - bw_u + ly);
        }
        if on_right && on_bottom {
            let lx = x - ow.saturating_sub(bw_u);
            let ly = y - oh.saturating_sub(bw_u);
            return tex.pixel(tw - bw_u + lx, th - bw_u + ly);
        }
        if on_top {
            let strip_len = (tw - 2 * bw_u).max(1);
            let interior_strips = (th - 2 * bw_u) / bw_u;
            let num_strips = 1 + interior_strips;
            let pos = x.saturating_sub(bw_u);
            let strip_idx = (pos / strip_len) % num_strips;
            let in_strip = pos % strip_len;
            let sx = bw_u + in_strip;
            let sy = strip_idx * bw_u + y;
            return tex.pixel(sx, sy);
        }
        if on_bottom {
            let strip_len = (tw - 2 * bw_u).max(1);
            let interior_strips = (th - 2 * bw_u) / bw_u;
            let num_strips = 1 + interior_strips;
            let pos = x.saturating_sub(bw_u);
            let strip_idx = (pos / strip_len) % num_strips;
            let in_strip = pos % strip_len;
            let ly = y - oh.saturating_sub(bw_u);
            let base_y = if strip_idx == 0 {
                th - bw_u
            } else {
                strip_idx * bw_u
            };
            return tex.pixel(bw_u + in_strip, base_y + ly);
        }
        if on_left {
            let strip_len = (th - 2 * bw_u).max(1);
            let interior_strips = (tw - 2 * bw_u) / bw_u;
            let num_strips = 1 + interior_strips;
            let pos = y.saturating_sub(bw_u);
            let strip_idx = (pos / strip_len) % num_strips;
            let in_strip = pos % strip_len;
            let sx = strip_idx * bw_u + x;
            let sy = bw_u + in_strip;
            return tex.pixel(sx, sy);
        }
        // Right edge (or fallback if inside)
        let strip_len = (th - 2 * bw_u).max(1);
        let interior_strips = (tw - 2 * bw_u) / bw_u;
        let num_strips = 1 + interior_strips;
        let pos = y.saturating_sub(bw_u);
        let strip_idx = (pos / strip_len) % num_strips;
        let in_strip = pos % strip_len;
        let lx = x.saturating_sub(ow.saturating_sub(bw_u)).min(bw_u - 1);
        let base_x = if strip_idx == 0 {
            tw - bw_u
        } else {
            strip_idx * bw_u
        };
        return tex.pixel(base_x + lx, bw_u + in_strip);
    }

    if tw >= bw_u && th >= bw_u {
        // Regime B: centered bw x bw square tiled across the border.
        let cx = (tw - bw_u) / 2;
        let cy = (th - bw_u) / 2;
        return tex.pixel(cx + (x % bw_u), cy + (y % bw_u));
    }

    // Regime C: texture smaller than border width — centered square crop, scrambled tiling.
    let s = tw.min(th).max(1);
    let cx = (tw - s) / 2;
    let cy = (th - s) / 2;
    let tx = x / s;
    let ty = y / s;
    let lx = x % s;
    let ly = y % s;
    let h = tx
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(ty.wrapping_mul(0x85EB_CA6B))
        .wrapping_mul(0xC2B2_AE35);
    let orient = (h >> 24) & 7;
    let ox = (h >> 8) % s;
    let oy = (h >> 16) % s;
    let lx = (lx + ox) % s;
    let ly = (ly + oy) % s;
    let max_i = s - 1;
    let (u, v) = match orient {
        0 => (lx, ly),
        1 => (max_i - lx, ly),
        2 => (lx, max_i - ly),
        3 => (max_i - lx, max_i - ly),
        4 => (ly, lx),
        5 => (max_i - ly, lx),
        6 => (ly, max_i - lx),
        _ => (max_i - ly, max_i - lx),
    };
    tex.pixel(cx + u, cy + v)
}

#[inline]
pub fn sample_side_color(
    up: Rgba,
    down: Rgba,
    left: Rgba,
    right: Rgba,
    outer_w: i32,
    outer_h: i32,
    bw: i32,
    fx: i32,
    fy: i32,
) -> Rgba {
    let on_left = fx < bw;
    let on_right = fx >= outer_w - bw;
    let on_top = fy < bw;
    let on_bottom = fy >= outer_h - bw;
    if on_left && on_top {
        if fy <= fx {
            up
        } else {
            left
        }
    } else if on_right && on_top {
        let rx = outer_w - 1 - fx;
        if fy <= rx {
            up
        } else {
            right
        }
    } else if on_left && on_bottom {
        let by = outer_h - 1 - fy;
        if by <= fx {
            down
        } else {
            left
        }
    } else if on_right && on_bottom {
        let rx = outer_w - 1 - fx;
        let by = outer_h - 1 - fy;
        if by <= rx {
            down
        } else {
            right
        }
    } else if on_top {
        up
    } else if on_bottom {
        down
    } else if on_left {
        left
    } else if on_right {
        right
    } else {
        up
    }
}

/// Paint border pixels of a sub-rectangle `(sub_x, sub_y, pixmap.width, pixmap.height)`
/// in the coordinate space of a full `(outer_w, outer_h)` frame with border width `bw`.
#[allow(clippy::too_many_arguments)]
pub fn paint_border_region(
    pixmap: &mut Pixmap,
    style: &BorderStyle,
    outer_w: i32,
    outer_h: i32,
    bw: i32,
    sub_x: i32,
    sub_y: i32,
    corner_radius: f32,
    top_only_radius: bool,
) {
    let sub_w = pixmap.width() as i32;
    let sub_h = pixmap.height() as i32;
    if bw <= 0 || sub_w <= 0 || sub_h <= 0 || outer_w <= 0 || outer_h <= 0 {
        return;
    }

    let use_mask = corner_radius > 0.5;
    if use_mask {
        let mut mask_paint = Paint::default();
        mask_paint.set_color(tiny_skia::Color::WHITE);
        mask_paint.anti_alias = true;
        fill_rounded_rect(
            pixmap,
            0.0,
            0.0,
            sub_w as f32,
            sub_h as f32,
            corner_radius,
            top_only_radius,
            &mask_paint,
        );
    }

    let pixels = pixmap.pixels_mut();
    for ly in 0..sub_h {
        let fy = sub_y + ly;
        let row = (ly as usize) * (sub_w as usize);
        for lx in 0..sub_w {
            let fx = sub_x + lx;
            if fx >= bw && fx < outer_w - bw && fy >= bw && fy < outer_h - bw {
                continue;
            }
            let idx = row + lx as usize;
            let cov = if use_mask {
                pixels[idx].alpha()
            } else {
                255
            };
            if cov == 0 {
                continue;
            }
            let [mut r, mut g, mut b, mut a] = match style {
                BorderStyle::Color(c) => {
                    let tc = c.to_tiny_skia().premultiply().to_color_u8();
                    [tc.red(), tc.green(), tc.blue(), tc.alpha()]
                }
                BorderStyle::SideColor {
                    up,
                    down,
                    left,
                    right,
                } => {
                    let c =
                        sample_side_color(*up, *down, *left, *right, outer_w, outer_h, bw, fx, fy);
                    let tc = c.to_tiny_skia().premultiply().to_color_u8();
                    [tc.red(), tc.green(), tc.blue(), tc.alpha()]
                }
                BorderStyle::Texture {
                    texture,
                    ..
                } => sample_border_texture(texture, outer_w, outer_h, bw, fx, fy),
            };
            if cov < 255 {
                r = ((u16::from(r) * u16::from(cov) + 127) / 255) as u8;
                g = ((u16::from(g) * u16::from(cov) + 127) / 255) as u8;
                b = ((u16::from(b) * u16::from(cov) + 127) / 255) as u8;
                a = ((u16::from(a) * u16::from(cov) + 127) / 255) as u8;
            }
            pixels[idx] = PremultipliedColorU8::from_rgba(r, g, b, a)
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_tex(w: u32, h: u32) -> BorderTexture {
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                pixels.push(x as u8);
                pixels.push(y as u8);
                pixels.push(((x * 7 + y * 13) & 0xff) as u8);
                pixels.push(255);
            }
        }
        BorderTexture::from_rgba(w, h, pixels).unwrap()
    }

    fn encode_test_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(rgba).unwrap();
        }
        out
    }

    fn encode_base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 {
                chunk[1] as u32
            } else {
                0
            };
            let b2 = if chunk.len() > 2 {
                chunk[2] as u32
            } else {
                0
            };
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[((n >> 6) & 63) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[(n & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn regime_a_uses_corners_and_wrapping_edge_strips() {
        // bw=2, tex=10x10 (> 3*2=6): strip_len=6, interior_strips=3, num_strips=4
        let tex = unique_tex(10, 10);
        let ow = 40;
        let oh = 30;
        let bw = 2;

        // Exact corners
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 0, 0), tex.pixel(0, 0));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 1, 1), tex.pixel(1, 1));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 38, 0), tex.pixel(8, 0));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 39, 1), tex.pixel(9, 1));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 0, 28), tex.pixel(0, 8));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 1, 29), tex.pixel(1, 9));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 38, 28), tex.pixel(8, 8));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 39, 29), tex.pixel(9, 9));

        // Top edge strip 0, strip 1, and wrap back to strip 0 after 4 * 6 = 24 px
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 2, 0), tex.pixel(2, 0));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 8, 0), tex.pixel(2, 2));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 2 + 24, 0), tex.pixel(2, 0));

        // Bottom edge strip 0 starts at y=8, strip 1 moves into interior y=2
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 2, 28), tex.pixel(2, 8));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 8, 28), tex.pixel(2, 2));

        // Left & right edges switch vertical strips
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 0, 2), tex.pixel(0, 2));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 0, 8), tex.pixel(2, 2));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 38, 2), tex.pixel(8, 2));
        assert_eq!(sample_border_texture(&tex, ow, oh, bw, 38, 8), tex.pixel(2, 2));
    }

    #[test]
    fn regime_b_tiles_center_square_of_border_width() {
        // bw=4, tex=8x8 (4 <= 8 <= 12): center square is (2, 2)..(6, 6)
        let tex = unique_tex(8, 8);
        assert_eq!(sample_border_texture(&tex, 40, 40, 4, 0, 0), tex.pixel(2, 2));
        assert_eq!(sample_border_texture(&tex, 40, 40, 4, 3, 2), tex.pixel(5, 4));
        assert_eq!(sample_border_texture(&tex, 40, 40, 4, 4, 0), tex.pixel(2, 2));
        assert_eq!(sample_border_texture(&tex, 40, 40, 4, 17, 3), tex.pixel(3, 5));
    }

    #[test]
    fn regime_c_crops_to_center_square_and_scrambles_tiles() {
        // bw=8, tex=6x4 (< bw): center square is 4x4 at (1, 0)..(5, 4)
        let tex = unique_tex(6, 4);
        let mut seen = std::collections::HashSet::new();
        for x in 0..32 {
            let p = sample_border_texture(&tex, 40, 40, 8, x, 0);
            assert!(p[0] >= 1 && p[0] <= 4, "cropped x out of range: {}", p[0]);
            assert!(p[1] <= 3, "cropped y out of range: {}", p[1]);
            seen.insert((p[0], p[1]));
        }
        assert!(seen.len() >= 4, "scrambled fill should sample multiple source pixels");
    }

    #[test]
    fn load_texture_from_base64_and_unix_path_and_rejects_garbage() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255];
        let png_bytes = encode_test_png(2, 2, &rgba);
        let b64 = encode_base64(&png_bytes);

        let loaded_raw = BorderTexture::load(&b64, None).expect("raw base64 PNG");
        assert_eq!((loaded_raw.width, loaded_raw.height), (2, 2));
        assert_eq!(loaded_raw.pixel(0, 0), [255, 0, 0, 255]);

        let loaded_uri =
            BorderTexture::load(&format!("data:image/png;base64,{b64}"), None).expect("data uri");
        assert_eq!(loaded_uri.pixel(1, 0), [0, 255, 0, 255]);

        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("border.png");
        std::fs::write(&file, &png_bytes).unwrap();
        let loaded_file = BorderTexture::load(file.to_str().unwrap(), None).expect("unix path PNG");
        assert_eq!(loaded_file.pixel(0, 1), [0, 0, 255, 255]);

        let loaded_rel = BorderTexture::load("border.png", Some(tmp.path())).expect("relative PNG");
        assert_eq!(loaded_rel.pixel(1, 1), [255, 255, 0, 255]);

        assert!(BorderTexture::load("", None).is_none());
        assert!(BorderTexture::load("data:image/png;base64,!!!notbase64!!!", None).is_none());
        assert!(BorderTexture::load("/nonexistent/border.png", None).is_none());
    }

    #[test]
    fn side_color_miters_corners_cleanly() {
        let up = Rgba::rgb(255, 0, 0);
        let down = Rgba::rgb(0, 255, 0);
        let left = Rgba::rgb(0, 0, 255);
        let right = Rgba::rgb(255, 255, 0);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 2, 1), up);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 1, 2), left);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 17, 1), up);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 18, 2), right);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 2, 18), down);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 1, 17), left);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 17, 18), down);
        assert_eq!(sample_side_color(up, down, left, right, 20, 20, 4, 18, 17), right);
    }
}
