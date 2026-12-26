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
//! Pure-Rust system font discovery (`fontdb`) and antialiased text rasterizer (`ab_glyph`).

use std::sync::Arc;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use tiny_skia::{Pixmap, PremultipliedColorU8};
use tracing::{debug, warn};

use crate::theme::color::Rgba;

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

#[derive(Clone)]
pub struct FontRenderer {
    font: Option<FontArc>,
}

impl FontRenderer {
    /// Discover a clean sans-serif font on the system (DejaVu / Liberation / Noto / fallback).
    pub fn load(preferred_family: Option<&str>) -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        let candidates: Vec<&str> = match preferred_family {
            Some(f) if !f.is_empty() && !f.eq_ignore_ascii_case("sans") => {
                vec![f, "DejaVu Sans", "Liberation Sans", "Noto Sans", "Adwaita Sans", "Cantarell"]
            }
            _ => vec!["DejaVu Sans", "Liberation Sans", "Noto Sans", "Adwaita Sans", "Cantarell"],
        };

        let mut loaded = None;
        for name in &candidates {
            let query = fontdb::Query {
                families: &[fontdb::Family::Name(name)],
                ..Default::default()
            };
            if let Some(id) = db.query(&query) {
                loaded = load_face(&db, id);
                if loaded.is_some() {
                    debug!("Loaded font family '{}'", name);
                    break;
                }
            }
        }

        if loaded.is_none() {
            let fallback = fontdb::Query {
                families: &[fontdb::Family::SansSerif],
                ..Default::default()
            };
            if let Some(id) = db.query(&fallback) {
                loaded = load_face(&db, id);
            }
        }

        if loaded.is_none() {
            if let Some(face) = db.faces().next() {
                loaded = load_face(&db, face.id);
            }
        }

        if loaded.is_none() {
            warn!("No TTF/OTF system font found; text labels will be skipped");
        }

        Self {
            font: loaded,
        }
    }

    pub fn has_font(&self) -> bool {
        self.font.is_some()
    }

    pub fn line_height(&self, px_size: f32) -> f32 {
        let Some(ref font) = self.font else {
            return px_size * 1.3;
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
        (scaled.ascent() - scaled.descent() + scaled.line_gap()).max(px_size)
    }

    pub fn measure_text(&self, text: &str, px_size: f32) -> f32 {
        let Some(ref font) = self.font else {
            return text.chars().count() as f32 * px_size * 0.55;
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

    /// Truncate text with `"..."` if wider than `max_width`.
    pub fn ellipsize(&self, text: &str, px_size: f32, max_width: f32) -> String {
        if max_width <= 4.0 {
            return String::new();
        }
        if self.measure_text(text, px_size) <= max_width {
            return text.to_string();
        }
        let ellipsis = "...";
        let ell_w = self.measure_text(ellipsis, px_size);
        if ell_w >= max_width {
            return String::new();
        }
        let mut out = String::new();
        for ch in text.chars() {
            let mut candidate = out.clone();
            candidate.push(ch);
            if self.measure_text(&candidate, px_size) + ell_w > max_width {
                break;
            }
            out.push(ch);
        }
        out.push_str(ellipsis);
        out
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
        let Some(ref font) = self.font else {
            return;
        };
        if text.is_empty() || max_width <= 1.0 {
            return;
        }
        let display_text = self.ellipsize(text, px_size, max_width);
        let text_w = self.measure_text(&display_text, px_size);
        let start_x = match justify {
            Justification::Left => x,
            Justification::Center => x + ((max_width - text_w) * 0.5).max(0.0),
            Justification::Right => x + (max_width - text_w).max(0.0),
        };

        let scaled = font.as_scaled(PxScale::from(px_size));
        let ascent = scaled.ascent();
        let descent = scaled.descent();
        let baseline_y = y + (height - (ascent - descent)) * 0.5 + ascent;

        let pm_w = pixmap.width() as i32;
        let pm_h = pixmap.height() as i32;
        let clip_min_x = x.floor().max(0.0) as i32;
        let clip_max_x = (x + max_width).ceil().min(pm_w as f32) as i32;
        let pixels = pixmap.pixels_mut();

        let mut cursor_x = start_x;
        let mut prev = None;
        for ch in display_text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                cursor_x += scaled.kern(p, gid);
            }
            let glyph = gid.with_scale_and_position(
                PxScale::from(px_size),
                ab_glyph::point(cursor_x, baseline_y),
            );
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let bx0 = bounds.min.x as i32;
                let by0 = bounds.min.y as i32;
                outlined.draw(|gx, gy, cov| {
                    let px = bx0 + gx as i32;
                    let py = by0 + gy as i32;
                    if px < clip_min_x || px >= clip_max_x || py < 0 || py >= pm_h {
                        return;
                    }
                    let alpha = (cov * (color.a as f32 / 255.0)).clamp(0.0, 1.0);
                    if alpha <= 0.002 {
                        return;
                    }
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
                    pixels[idx] = PremultipliedColorU8::from_rgba(r, g, b, a)
                        .unwrap_or(PremultipliedColorU8::TRANSPARENT);
                });
            }
            cursor_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
}

fn load_face(db: &fontdb::Database, id: fontdb::ID) -> Option<FontArc> {
    db.with_face_data(id, |data, face_index| {
        let owned: Arc<[u8]> = Arc::from(data);
        ab_glyph::FontVec::try_from_vec_and_index(owned.to_vec(), face_index)
            .ok()
            .map(FontArc::from)
    })
    .flatten()
}
