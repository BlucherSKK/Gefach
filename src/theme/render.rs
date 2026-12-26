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
//! Pure-Rust `tiny-skia` vector drawing primitives for SSD titlebars, buttons, borders, and OSDs.

use tiny_skia::{
    FillRule, LineCap, LinearGradient, Paint, PathBuilder, Pixmap, Point, Rect, SpreadMode, Stroke,
    Transform,
};

use crate::config::rcxml::TitlebarButton;
use crate::theme::color::Rgba;
use crate::theme::{GradientKind, TitleBg};

/// Fill a rectangle with a solid color.
pub fn fill_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let Some(rect) = Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color.to_tiny_skia());
    paint.anti_alias = false;
    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
}

/// Fill a rounded rectangle (all corners or top corners only).
pub fn fill_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    top_only: bool,
    paint: &Paint,
) {
    let r = r.max(0.0).min(w * 0.5).min(h * 0.5);
    if r <= 0.5 {
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            pixmap.fill_rect(rect, paint, Transform::identity(), None);
        }
        return;
    }
    let br = if top_only {
        0.0
    } else {
        r
    };
    let mut pb = PathBuilder::new();
    let k = 0.5522848; // Bezier quarter-circle constant
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + r * k, y, x + w, y + r - r * k, x + w, y + r);
    pb.line_to(x + w, y + h - br);
    if br > 0.0 {
        pb.cubic_to(x + w, y + h - br + br * k, x + w - br + br * k, y + h, x + w - br, y + h);
    }
    pb.line_to(x + br, y + h);
    if br > 0.0 {
        pb.cubic_to(x + br - br * k, y + h, x, y + h - br + br * k, x, y + h - br);
    }
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - r * k, x + r - r * k, y, x + r, y);
    pb.close();

    if let Some(path) = pb.finish() {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// Build a `tiny_skia::Paint` for a titlebar background (Solid / Vertical / SplitVertical).
pub fn title_bg_paint<'a>(bg: &TitleBg, y0: f32, y1: f32) -> Paint<'a> {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    match bg.gradient {
        GradientKind::Solid => {
            paint.set_color(bg.color.to_tiny_skia());
        }
        GradientKind::Vertical => {
            let c2 = bg.color_to.unwrap_or(bg.color);
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(0.0, y0),
                Point::from_xy(0.0, y1),
                vec![
                    tiny_skia::GradientStop::new(0.0, bg.color.to_tiny_skia()),
                    tiny_skia::GradientStop::new(1.0, c2.to_tiny_skia()),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                paint.shader = shader;
            } else {
                paint.set_color(bg.color.to_tiny_skia());
            }
        }
        GradientKind::SplitVertical => {
            let c_top_end = bg.color_split_to.unwrap_or(bg.color);
            let c_bot_start = bg.color_to.unwrap_or(bg.color);
            let c_bot_end = bg.color_to_split_to.unwrap_or(c_bot_start);
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(0.0, y0),
                Point::from_xy(0.0, y1),
                vec![
                    tiny_skia::GradientStop::new(0.0, bg.color.to_tiny_skia()),
                    tiny_skia::GradientStop::new(0.499, c_top_end.to_tiny_skia()),
                    tiny_skia::GradientStop::new(0.501, c_bot_start.to_tiny_skia()),
                    tiny_skia::GradientStop::new(1.0, c_bot_end.to_tiny_skia()),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                paint.shader = shader;
            } else {
                paint.set_color(bg.color.to_tiny_skia());
            }
        }
    }
    paint
}

/// Stroke a rectangle border centered on its edges.
pub fn stroke_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, width: f32, color: Rgba) {
    if width <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let hw = width * 0.5;
    let Some(rect) = Rect::from_xywh(x + hw, y + hw, (w - width).max(0.5), (h - width).max(0.5))
    else {
        return;
    };
    let path = PathBuilder::from_rect(rect);
    let mut paint = Paint::default();
    paint.set_color(color.to_tiny_skia());
    paint.anti_alias = false;
    let stroke = Stroke {
        width,
        ..Default::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Draw crisp vector titlebar button icon inside `[x, x + w) x [y, y + h)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_titlebar_button_icon(
    pixmap: &mut Pixmap,
    kind: TitlebarButton,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Rgba,
    maximized: bool,
    shaded: bool,
    hovered: bool,
    hover_bg: Rgba,
    hover_radius: f32,
) {
    if hovered {
        let mut hpaint = Paint::default();
        hpaint.set_color(hover_bg.to_tiny_skia());
        hpaint.anti_alias = true;
        fill_rounded_rect(pixmap, x + 2.0, y + 2.0, w - 4.0, h - 4.0, hover_radius, false, &hpaint);
    }

    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let s = (w.min(h) * 0.22).clamp(3.5, 6.0);

    let mut paint = Paint::default();
    paint.set_color(color.to_tiny_skia());
    paint.anti_alias = true;

    let stroke = Stroke {
        width: 1.5,
        line_cap: LineCap::Round,
        ..Default::default()
    };

    match kind {
        TitlebarButton::Close => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s, cy - s);
            pb.line_to(cx + s, cy + s);
            pb.move_to(cx + s, cy - s);
            pb.line_to(cx - s, cy + s);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        TitlebarButton::Maximize => {
            let mut pb = PathBuilder::new();
            if maximized {
                // Restored overlapping squares
                let d = s * 0.7;
                pb.move_to(cx - s, cy - d + 2.0);
                pb.line_to(cx + d - 1.0, cy - d + 2.0);
                pb.line_to(cx + d - 1.0, cy + s);
                pb.line_to(cx - s, cy + s);
                pb.close();
                pb.move_to(cx - d + 2.0, cy - s);
                pb.line_to(cx + s, cy - s);
                pb.line_to(cx + s, cy + d - 1.0);
            } else {
                pb.move_to(cx - s, cy - s);
                pb.line_to(cx + s, cy - s);
                pb.line_to(cx + s, cy + s);
                pb.line_to(cx - s, cy + s);
                pb.close();
            }
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        TitlebarButton::Iconify => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s, cy + s * 0.65);
            pb.line_to(cx + s, cy + s * 0.65);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        TitlebarButton::WindowMenu => {
            let mut pb = PathBuilder::new();
            for offset in [-s * 0.7, 0.0, s * 0.7] {
                pb.move_to(cx - s, cy + offset);
                pb.line_to(cx + s, cy + offset);
            }
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        TitlebarButton::Shade => {
            let mut pb = PathBuilder::new();
            if shaded {
                pb.move_to(cx - s, cy - s * 0.35);
                pb.line_to(cx, cy + s * 0.45);
                pb.line_to(cx + s, cy - s * 0.35);
            } else {
                pb.move_to(cx - s, cy + s * 0.35);
                pb.line_to(cx, cy - s * 0.45);
                pb.line_to(cx + s, cy + s * 0.35);
            }
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        TitlebarButton::AllDesktops => {
            if let Some(path) = PathBuilder::from_circle(cx, cy, s * 0.5) {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
}

/// Convert a `tiny_skia::Pixmap` (premultiplied RGBA) into an ARGB8888 buffer for Smithay
/// `MemoryRenderBuffer::from_slice(..., Fourcc::Argb8888, ...)`.
pub fn pixmap_to_argb8888(pixmap: &Pixmap) -> Vec<u8> {
    let src = pixmap.data();
    let mut dst = Vec::with_capacity(src.len());
    for chunk in src.chunks_exact(4) {
        // tiny-skia RGBA -> little-endian ARGB8888 byte order (B, G, R, A)
        dst.push(chunk[2]);
        dst.push(chunk[1]);
        dst.push(chunk[0]);
        dst.push(chunk[3]);
    }
    dst
}
