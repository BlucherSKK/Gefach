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
use crate::config::rcxml::WindowSwitcherOsdStyle;
use crate::types::{Logical, PixelBuffer, Point, Rectangle, Size};
use tiny_skia::{Pixmap, PixmapPaint, Transform as SkiaTransform};

use crate::theme::Theme;
use crate::theme::font::{FontRenderer, Justification};
use crate::theme::render::{fill_rect, stroke_rect};

#[derive(Clone)]
pub struct CycleEntry {
    pub view_id: u64,
    pub label: String,
    /// Application icon for `style="classic"`. `None` leaves the title unindented.
    pub icon: Option<Pixmap>,
}

/// Pixel size of the icon drawn at the left of a classic switcher row.
///
/// The icon is the line height of the OSD font, so `fontSize` scales the icon with the text.
pub fn classic_icon_px(font: &FontRenderer, font_size: f32) -> u32 {
    (font.line_height(font_size).round() as u32).clamp(8, 256)
}

/// Space between the icon and the title. At most half the icon.
pub fn classic_icon_gap(icon_px: i32) -> i32 {
    (icon_px / 2).max(0)
}

/// Window state to put back when the highlight moves or the switcher is cancelled.
#[derive(Clone)]
pub struct SwitcherRestore {
    pub focus: Option<u64>,
    pub order: Vec<u64>,
    pub shaded: Vec<u64>,
    pub minimized: Vec<u64>,
}

/// Thumbnail well inside the OSD pixmap, origin at the OSD's top-left.
#[derive(Clone)]
pub struct ThumbSlot {
    pub view_id: u64,
    pub rect: Rectangle<i32, Logical>,
}

#[derive(Clone)]
pub struct CycleState {
    pub entries: Vec<CycleEntry>,
    pub selected: usize,
    pub osd_buffer: Option<(PixelBuffer, Size<i32, Logical>)>,
    /// Alt and/or Super that opened the cycle. It commits when those are released.
    pub held_mods: Modifiers,
    pub style: WindowSwitcherOsdStyle,
    pub preview: bool,
    pub unshade: bool,
    pub restore: SwitcherRestore,
    pub thumbs: Vec<ThumbSlot>,
}

impl CycleState {
    pub fn start_with_active(
        entries: Vec<CycleEntry>,
        forward: bool,
        active_index: Option<usize>,
        style: WindowSwitcherOsdStyle,
        preview: bool,
        unshade: bool,
        restore: SwitcherRestore,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) -> Option<Self> {
        if entries.is_empty() {
            return None;
        }
        let len = entries.len();
        let selected = if len == 1 {
            0
        } else if let Some(current) = active_index.filter(|i| *i < len) {
            if forward {
                (current + 1) % len
            } else {
                (current + len - 1) % len
            }
        } else if forward {
            0
        } else {
            len - 1
        };
        let mut st = Self {
            entries,
            selected,
            osd_buffer: None,
            held_mods: Modifiers::empty(),
            style,
            preview,
            unshade,
            restore,
            thumbs: Vec::new(),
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
        self.thumbs.clear();
        if self.style == WindowSwitcherOsdStyle::Thumbnail {
            self.rebuild_thumbnail_osd(theme, font, font_size);
            return;
        }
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

        let icon_slot = self
            .entries
            .iter()
            .filter_map(|e| e.icon.as_ref())
            .map(|icon| icon.width() as i32)
            .max()
            .unwrap_or(0);
        let icon_px = classic_icon_px(font, font_size) as i32;
        let icon_gap = if icon_slot > 0 {
            classic_icon_gap(icon_px)
        } else {
            0
        };
        let inner_w = (w as i32 - bw * 2 - pad * 2) as f32;
        for (i, entry) in self.entries.iter().enumerate() {
            let iy = (bw + pad + i as i32 * item_h) as f32;
            if i != self.selected {
                if let Some(bg) = theme.osd_switcher_item_bg_color {
                    fill_rect(&mut pixmap, (bw + pad) as f32, iy, inner_w, item_h as f32, bg);
                }
            }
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
            if let Some(icon) = &entry.icon {
                let ix = bw + pad;
                let iy_icon = iy as i32 + (item_h - icon.height() as i32).max(0) / 2;
                pixmap.draw_pixmap(
                    ix,
                    iy_icon,
                    icon.as_ref(),
                    &PixmapPaint::default(),
                    SkiaTransform::identity(),
                    None,
                );
            }
            let text_x = if icon_slot > 0 {
                (bw + pad + icon_slot + icon_gap) as f32
            } else {
                (bw + pad + item_px) as f32
            };
            let text_w = (inner_w - (text_x - (bw + pad) as f32) - item_px as f32).max(10.0);
            font.draw_text(
                &mut pixmap,
                &entry.label,
                text_x,
                iy,
                text_w,
                item_h as f32,
                font_size,
                theme.osd_label_text_color,
                Justification::Left,
            );
        }

        let buf = PixelBuffer::from_pixmap(pixmap);
        self.osd_buffer = Some((buf, Size::from((w as i32, h as i32))));
    }

    fn rebuild_thumbnail_osd(&mut self, theme: &Theme, font: &FontRenderer, font_size: f32) {
        let n = self.entries.len().max(1);
        let cols = n.min(4);
        let rows = (n + cols - 1) / cols;
        let gap = 8i32;
        let thumb_w = 160i32;
        let thumb_h = 96i32;
        let line_h = (font.line_height(font_size).ceil() as i32).max(14);
        let label_h = line_h + 6;
        let cell_w = thumb_w;
        let cell_h = thumb_h + label_h;
        let bw = theme.osd_border_width;
        let pad = theme.osd_switcher_padding.max(6);
        let w = (bw * 2 + pad * 2 + cols as i32 * cell_w + (cols as i32 - 1) * gap).max(1) as u32;
        let h = (bw * 2 + pad * 2 + rows as i32 * cell_h + (rows as i32 - 1) * gap).max(1) as u32;

        let mut pixmap = Pixmap::new(w, h).expect("cycle thumbnail pixmap");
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

        let inset = 3i32;
        for (i, entry) in self.entries.iter().enumerate() {
            let col = (i % cols) as i32;
            let row = (i / cols) as i32;
            let x = bw + pad + col * (cell_w + gap);
            let y = bw + pad + row * (cell_h + gap);
            if i == self.selected {
                fill_rect(
                    &mut pixmap,
                    x as f32,
                    y as f32,
                    cell_w as f32,
                    cell_h as f32,
                    theme.osd_switcher_item_active_bg_color,
                );
                if theme.osd_switcher_item_active_border_width > 0 {
                    stroke_rect(
                        &mut pixmap,
                        x as f32,
                        y as f32,
                        cell_w as f32,
                        cell_h as f32,
                        theme.osd_switcher_item_active_border_width as f32,
                        theme.osd_switcher_item_active_border_color,
                    );
                }
            }
            fill_rect(
                &mut pixmap,
                (x + inset) as f32,
                (y + inset) as f32,
                (thumb_w - inset * 2) as f32,
                (thumb_h - inset * 2) as f32,
                theme.osd_border_color,
            );
            font.draw_text(
                &mut pixmap,
                &entry.label,
                (x + 4) as f32,
                (y + thumb_h) as f32,
                (cell_w - 8) as f32,
                label_h as f32,
                font_size,
                theme.osd_label_text_color,
                Justification::Left,
            );
            self.thumbs.push(ThumbSlot {
                view_id: entry.view_id,
                rect: Rectangle::new(
                    Point::new(x + inset, y + inset),
                    Size::new(thumb_w - inset * 2, thumb_h - inset * 2),
                ),
            });
        }

        let buf = PixelBuffer::from_pixmap(pixmap);
        self.osd_buffer = Some((buf, Size::from((w as i32, h as i32))));
    }
}

#[cfg(test)]
mod tests {
    use super::classic_icon_gap;

    #[test]
    fn icon_title_gap_is_at_most_half_the_icon() {
        assert_eq!(classic_icon_gap(30), 15);
        assert_eq!(classic_icon_gap(31), 15);
        assert_eq!(classic_icon_gap(0), 0);
    }
}
