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
//! Alt-Tab window cycling state and classic OSD renderer.

use crate::config::keybind::Modifiers;
use crate::types::{Fourcc, Logical, PixelBuffer, Size, Transform};
use tiny_skia::Pixmap;

use crate::theme::Theme;
use crate::theme::font::{FontRenderer, Justification};
use crate::theme::render::{fill_rect, pixmap_to_argb8888, stroke_rect};

#[derive(Debug, Clone)]
pub struct CycleEntry {
    pub view_id: u64,
    pub label: String,
}

#[derive(Clone)]
pub struct CycleState {
    pub entries: Vec<CycleEntry>,
    pub selected: usize,
    pub osd_buffer: Option<(PixelBuffer, Size<i32, Logical>)>,
    /// Alt and/or Super that opened the cycle. It commits when those are released.
    pub held_mods: Modifiers,
}

impl CycleState {
    pub fn start(
        entries: Vec<CycleEntry>,
        forward: bool,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) -> Option<Self> {
        Self::start_with_active(entries, forward, true, theme, font, font_size)
    }

    pub fn start_with_active(
        entries: Vec<CycleEntry>,
        forward: bool,
        has_active_first: bool,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) -> Option<Self> {
        if entries.is_empty() {
            return None;
        }
        let selected = if entries.len() == 1 {
            0
        } else if forward {
            if has_active_first {
                1
            } else {
                0
            }
        } else {
            entries.len() - 1
        };
        let mut st = Self {
            entries,
            selected,
            osd_buffer: None,
            held_mods: Modifiers::empty(),
        };
        st.rebuild_osd(theme, font, font_size);
        Some(st)
    }

    pub fn step(&mut self, forward: bool, theme: &Theme, font: &FontRenderer, font_size: f32) {
        let len = self.entries.len();
        if len == 0 {
            return;
        }
        if forward {
            self.selected = (self.selected + 1) % len;
        } else {
            self.selected = (self.selected + len - 1) % len;
        }
        self.rebuild_osd(theme, font, font_size);
    }

    pub fn selected_view_id(&self) -> Option<u64> {
        self.entries.get(self.selected).map(|e| e.view_id)
    }

    fn rebuild_osd(&mut self, theme: &Theme, font: &FontRenderer, font_size: f32) {
        let pad = theme.osd_switcher_padding;
        let bw = theme.osd_border_width;
        let item_px = theme.osd_switcher_item_padding_x;
        let item_py = theme.osd_switcher_item_padding_y;
        let line_h = (font.line_height(font_size).ceil() as i32).max(16);
        let item_h = line_h + item_py * 2 + 4;
        let w = theme.osd_switcher_width.max(240) as u32;
        let h = (bw * 2 + pad * 2 + self.entries.len() as i32 * item_h) as u32;

        let mut pixmap = Pixmap::new(w, h).expect("cycle osd pixmap");
        fill_rect(&mut pixmap, 0.0, 0.0, w as f32, h as f32, theme.osd_bg_color);
        if bw > 0 {
            stroke_rect(
                &mut pixmap,
                0.0,
                0.0,
                w as f32,
                h as f32,
                bw as f32,
                theme.osd_border_color,
            );
        }

        let inner_w = (w as i32 - bw * 2 - pad * 2) as f32;
        for (i, entry) in self.entries.iter().enumerate() {
            let iy = (bw + pad + i as i32 * item_h) as f32;
            if i == self.selected {
                fill_rect(
                    &mut pixmap,
                    (bw + pad) as f32,
                    iy,
                    inner_w,
                    item_h as f32,
                    theme.osd_switcher_item_active_bg_color,
                );
                if theme.osd_switcher_item_active_border_width > 0 {
                    stroke_rect(
                        &mut pixmap,
                        (bw + pad) as f32,
                        iy,
                        inner_w,
                        item_h as f32,
                        theme.osd_switcher_item_active_border_width as f32,
                        theme.osd_switcher_item_active_border_color,
                    );
                }
            }
            font.draw_text(
                &mut pixmap,
                &entry.label,
                (bw + pad + item_px) as f32,
                iy,
                (inner_w - item_px as f32 * 2.0).max(10.0),
                item_h as f32,
                font_size,
                theme.osd_label_text_color,
                Justification::Left,
            );
        }

        let bytes = pixmap_to_argb8888(&pixmap);
        let buf = PixelBuffer::from_slice(
            &bytes,
            Fourcc::ARGB8888,
            (w as i32, h as i32),
            1,
            Transform::Normal,
        );
        self.osd_buffer = Some((buf, Size::from((w as i32, h as i32))));
    }
}
