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
//! Software cursor rendering: loads XCursor theme with crisp procedural `tiny-skia` fallback
//! so the cursor renders properly (including rotated outputs like `Transform::_90`).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::input::pointer::CursorIcon;
use smithay::utils::{Logical, Point, Size, Transform};
use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke};

use crate::theme::color::Rgba;
use crate::theme::render::pixmap_to_argb8888;

#[derive(Clone)]
pub struct CursorImage {
    pub buffer: MemoryRenderBuffer,
    pub size: Size<i32, Logical>,
    pub hotspot: Point<i32, Logical>,
}

pub struct CursorManager {
    theme_name: String,
    cursor_size: u32,
    cache: HashMap<CursorIcon, CursorImage>,
}

impl CursorManager {
    pub fn new() -> Self {
        let theme_name = std::env::var("XCURSOR_THEME")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "Adwaita".to_string());
        let cursor_size = std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(24);
        Self {
            theme_name,
            cursor_size,
            cache: HashMap::new(),
        }
    }

    pub fn get(&mut self, icon: CursorIcon) -> &CursorImage {
        self.cache.entry(icon).or_insert_with(|| {
            load_xcursor_icon(&self.theme_name, icon, self.cursor_size)
                .unwrap_or_else(|| procedural_cursor(icon, self.cursor_size))
        })
    }

    pub fn reload(&mut self) {
        self.theme_name = std::env::var("XCURSOR_THEME")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "Adwaita".to_string());
        self.cursor_size = std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(24);
        self.cache.clear();
    }
}

impl Default for CursorManager {
    fn default() -> Self {
        Self::new()
    }
}

fn cursor_search_paths(theme: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(&home).join(".icons").join(theme).join("cursors"));
        dirs.push(PathBuf::from(&home).join(".local/share/icons").join(theme).join("cursors"));
    }
    for base in ["/usr/share/icons", "/usr/local/share/icons"] {
        dirs.push(PathBuf::from(base).join(theme).join("cursors"));
        if theme != "Adwaita" {
            dirs.push(PathBuf::from(base).join("Adwaita/cursors"));
        }
        if theme != "default" {
            dirs.push(PathBuf::from(base).join("default/cursors"));
        }
    }
    dirs
}

fn xcursor_names(icon: CursorIcon) -> &'static [&'static str] {
    match icon {
        CursorIcon::Default => &["left_ptr", "default", "arrow"],
        CursorIcon::Pointer => &["pointer", "hand2", "hand1"],
        CursorIcon::Text => &["xterm", "text", "ibeam"],
        CursorIcon::Grab | CursorIcon::Grabbing | CursorIcon::Move | CursorIcon::AllScroll => {
            &["grabbing", "fleur", "move", "left_ptr"]
        }
        CursorIcon::EResize | CursorIcon::WResize | CursorIcon::EwResize => {
            &["ew-resize", "h_double_arrow", "sb_h_double_arrow"]
        }
        CursorIcon::NResize | CursorIcon::SResize | CursorIcon::NsResize => {
            &["ns-resize", "v_double_arrow", "sb_v_double_arrow"]
        }
        CursorIcon::NwResize | CursorIcon::SeResize | CursorIcon::NwseResize => {
            &["nwse-resize", "top_left_corner", "bottom_right_corner"]
        }
        CursorIcon::NeResize | CursorIcon::SwResize | CursorIcon::NeswResize => {
            &["nesw-resize", "top_right_corner", "bottom_left_corner"]
        }
        _ => &["left_ptr", "default"],
    }
}

fn load_xcursor_icon(theme: &str, icon: CursorIcon, size: u32) -> Option<CursorImage> {
    let dirs = cursor_search_paths(theme);
    let names = xcursor_names(icon);
    for dir in dirs {
        for name in names {
            let path = dir.join(name);
            let Ok(data) = fs::read(&path) else {
                continue;
            };
            let Some(images) = xcursor::parser::parse_xcursor(&data) else {
                continue;
            };
            let best =
                images.into_iter().min_by_key(|img| (img.size as i32 - size as i32).abs())?;
            if best.width == 0 || best.height == 0 {
                continue;
            }
            // xcursor pixels are already ARGB8888 (B, G, R, A on little-endian)
            let buf = MemoryRenderBuffer::from_slice(
                &best.pixels_argb,
                Fourcc::Argb8888,
                (best.width as i32, best.height as i32),
                1,
                Transform::Normal,
                None,
            );
            return Some(CursorImage {
                buffer: buf,
                size: Size::from((best.width as i32, best.height as i32)),
                hotspot: Point::from((best.xhot as i32, best.yhot as i32)),
            });
        }
    }
    None
}

/// Crisp procedural arrow / resize fallback cursor rendered via `tiny-skia`.
fn procedural_cursor(icon: CursorIcon, size: u32) -> CursorImage {
    let s = size.max(16) as usize;
    let mut pixmap = Pixmap::new(s as u32, s as u32).expect("cursor pixmap");
    let f = s as f32;

    let mut white = Paint::default();
    white.set_color(Rgba::rgb(255, 255, 255).to_tiny_skia());
    white.anti_alias = true;

    let mut black = Paint::default();
    black.set_color(Rgba::rgb(16, 16, 16).to_tiny_skia());
    black.anti_alias = true;

    let outline_stroke = Stroke {
        width: 1.8,
        line_cap: LineCap::Round,
        ..Default::default()
    };

    let hotspot = match icon {
        CursorIcon::EwResize | CursorIcon::EResize | CursorIcon::WResize => {
            let cy = f * 0.5;
            let mut pb = PathBuilder::new();
            pb.move_to(f * 0.15, cy);
            pb.line_to(f * 0.85, cy);
            pb.move_to(f * 0.30, cy - f * 0.18);
            pb.line_to(f * 0.15, cy);
            pb.line_to(f * 0.30, cy + f * 0.18);
            pb.move_to(f * 0.70, cy - f * 0.18);
            pb.line_to(f * 0.85, cy);
            pb.line_to(f * 0.70, cy + f * 0.18);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(
                    &path,
                    &black,
                    &Stroke {
                        width: 4.0,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    },
                    tiny_skia::Transform::identity(),
                    None,
                );
                pixmap.stroke_path(
                    &path,
                    &white,
                    &outline_stroke,
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            Point::from(((s / 2) as i32, (s / 2) as i32))
        }
        CursorIcon::NsResize | CursorIcon::NResize | CursorIcon::SResize => {
            let cx = f * 0.5;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, f * 0.15);
            pb.line_to(cx, f * 0.85);
            pb.move_to(cx - f * 0.18, f * 0.30);
            pb.line_to(cx, f * 0.15);
            pb.line_to(cx + f * 0.18, f * 0.30);
            pb.move_to(cx - f * 0.18, f * 0.70);
            pb.line_to(cx, f * 0.85);
            pb.line_to(cx + f * 0.18, f * 0.70);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(
                    &path,
                    &black,
                    &Stroke {
                        width: 4.0,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    },
                    tiny_skia::Transform::identity(),
                    None,
                );
                pixmap.stroke_path(
                    &path,
                    &white,
                    &outline_stroke,
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            Point::from(((s / 2) as i32, (s / 2) as i32))
        }
        _ => {
            // Classic left-pointing arrow cursor
            let mut pb = PathBuilder::new();
            pb.move_to(2.0, 2.0);
            pb.line_to(2.0, f * 0.78);
            pb.line_to(f * 0.25, f * 0.60);
            pb.line_to(f * 0.40, f * 0.88);
            pb.line_to(f * 0.52, f * 0.82);
            pb.line_to(f * 0.38, f * 0.54);
            pb.line_to(f * 0.64, f * 0.54);
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.fill_path(
                    &path,
                    &black,
                    FillRule::Winding,
                    tiny_skia::Transform::identity(),
                    None,
                );
                pixmap.stroke_path(
                    &path,
                    &black,
                    &outline_stroke,
                    tiny_skia::Transform::identity(),
                    None,
                );
                pixmap.fill_path(
                    &path,
                    &white,
                    FillRule::Winding,
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            Point::from((2, 2))
        }
    };

    let bytes = pixmap_to_argb8888(&pixmap);
    let buffer = MemoryRenderBuffer::from_slice(
        &bytes,
        Fourcc::Argb8888,
        (s as i32, s as i32),
        1,
        Transform::Normal,
        None,
    );
    CursorImage {
        buffer,
        size: Size::from((s as i32, s as i32)),
        hotspot,
    }
}
