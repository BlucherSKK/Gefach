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
//! Workspace management and workspace switcher OSD rendering.

use std::time::{Duration, Instant};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::{Size, Transform};
use tiny_skia::Pixmap;

use crate::config::RcXml;
use crate::theme::Theme;
use crate::theme::font::{FontRenderer, Justification};
use crate::theme::render::{fill_rect, pixmap_to_argb8888, stroke_rect};

#[derive(Debug)]
pub struct WorkspaceManager {
    pub names: Vec<String>,
    pub current: usize,
    pub last: usize,
    pub show_desktop: bool,
    pub osd_visible_until: Option<Instant>,
    pub osd_buffer: Option<(MemoryRenderBuffer, Size<i32, smithay::utils::Logical>)>,
}

impl WorkspaceManager {
    pub fn new(rc: &RcXml) -> Self {
        let names = if rc.workspace_names.is_empty() {
            vec!["Default".to_string()]
        } else {
            rc.workspace_names.clone()
        };
        let current = rc
            .workspace_initial
            .as_deref()
            .and_then(|init| names.iter().position(|n| n.eq_ignore_ascii_case(init)))
            .unwrap_or(0);
        Self {
            names,
            current,
            last: current,
            show_desktop: false,
            osd_visible_until: None,
            osd_buffer: None,
        }
    }

    pub fn reconfigure(&mut self, rc: &RcXml) {
        self.names = if rc.workspace_names.is_empty() {
            vec!["Default".to_string()]
        } else {
            rc.workspace_names.clone()
        };
        if self.current >= self.names.len() {
            self.current = self.names.len() - 1;
        }
        if self.last >= self.names.len() {
            self.last = 0;
        }
    }

    pub fn count(&self) -> usize {
        self.names.len().max(1)
    }

    pub fn current_name(&self) -> &str {
        self.names.get(self.current).map(String::as_str).unwrap_or("Default")
    }

    pub fn resolve_target(&self, to: &str, wrap: bool) -> Option<usize> {
        let n = self.count();
        match to.trim().to_ascii_lowercase().as_str() {
            "left" | "prev" | "previous" => {
                if self.current == 0 {
                    if wrap {
                        Some(n - 1)
                    } else {
                        None
                    }
                } else {
                    Some(self.current - 1)
                }
            }
            "right" | "next" => {
                if self.current + 1 >= n {
                    if wrap {
                        Some(0)
                    } else {
                        None
                    }
                } else {
                    Some(self.current + 1)
                }
            }
            "last" => Some(self.last.min(n - 1)),
            "current" => Some(self.current),
            other => {
                if let Ok(idx1) = other.parse::<usize>() {
                    if idx1 >= 1 && idx1 <= n {
                        return Some(idx1 - 1);
                    }
                }
                self.names.iter().position(|name| name.eq_ignore_ascii_case(other))
            }
        }
    }

    pub fn switch_to(
        &mut self,
        idx: usize,
        popup_time_ms: u64,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) -> bool {
        if idx >= self.count() || idx == self.current {
            return false;
        }
        self.last = self.current;
        self.current = idx;
        self.show_desktop = false;
        if popup_time_ms > 0 && self.count() > 1 {
            self.osd_visible_until = Some(Instant::now() + Duration::from_millis(popup_time_ms));
            self.osd_buffer = Some(render_workspace_osd(self, theme, font, font_size));
        }
        true
    }

    pub fn clear_expired_osd(&mut self) -> bool {
        if let Some(until) = self.osd_visible_until {
            if Instant::now() >= until {
                self.osd_visible_until = None;
                self.osd_buffer = None;
                return true;
            }
        }
        false
    }
}

fn render_workspace_osd(
    ws: &WorkspaceManager,
    theme: &Theme,
    font: &FontRenderer,
    font_size: f32,
) -> (MemoryRenderBuffer, Size<i32, smithay::utils::Logical>) {
    let n = ws.count() as i32;
    let box_w = theme.osd_workspace_box_width;
    let box_h = theme.osd_workspace_box_height;
    let bw = theme.osd_border_width;
    let gap = 6;
    let pad = 10;
    let boxes_total_w = n * box_w + (n - 1).max(0) * gap;
    let label_h = (font.line_height(font_size).ceil() as i32).max(16);
    let text_w = font.measure_text(ws.current_name(), font_size).ceil() as i32 + 16;
    let w = (boxes_total_w.max(text_w) + pad * 2 + bw * 2).max(120) as u32;
    let h = (label_h + 6 + box_h + pad * 2 + bw * 2) as u32;

    let mut pixmap = Pixmap::new(w, h).expect("workspace osd pixmap");
    fill_rect(&mut pixmap, 0.0, 0.0, w as f32, h as f32, theme.osd_bg_color);
    if bw > 0 {
        stroke_rect(&mut pixmap, 0.0, 0.0, w as f32, h as f32, bw as f32, theme.osd_border_color);
    }

    font.draw_text(
        &mut pixmap,
        ws.current_name(),
        (bw + pad) as f32,
        (bw + pad) as f32,
        (w as i32 - (bw + pad) * 2) as f32,
        label_h as f32,
        font_size,
        theme.osd_label_text_color,
        Justification::Center,
    );

    let start_x = ((w as i32 - boxes_total_w) / 2) as f32;
    let box_y = (bw + pad + label_h + 6) as f32;
    for i in 0..n {
        let bx = start_x + (i * (box_w + gap)) as f32;
        if i as usize == ws.current {
            fill_rect(
                &mut pixmap,
                bx,
                box_y,
                box_w as f32,
                box_h as f32,
                theme.osd_label_text_color,
            );
        } else {
            stroke_rect(
                &mut pixmap,
                bx,
                box_y,
                box_w as f32,
                box_h as f32,
                theme.osd_workspace_box_border_width as f32,
                theme.osd_label_text_color,
            );
        }
    }

    let bytes = pixmap_to_argb8888(&pixmap);
    let buf = MemoryRenderBuffer::from_slice(
        &bytes,
        Fourcc::Argb8888,
        (w as i32, h as i32),
        1,
        Transform::Normal,
        None,
    );
    (buf, Size::from((w as i32, h as i32)))
}
