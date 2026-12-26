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
//! Openbox-compatible `menu.xml` parser, popup state, hit-testing, and `tiny-skia` renderer.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::types::{Fourcc, Logical, PixelBuffer, Point, Rectangle, Size, Transform};
use roxmltree::{Document, Node};
use tiny_skia::Pixmap;
use tracing::{debug, warn};

use crate::actions::Action;
use crate::config::rcxml::parse_actions;
use crate::theme::Theme;
use crate::theme::font::{FontRenderer, Justification};
use crate::theme::render::{fill_rect, pixmap_to_argb8888, stroke_rect};

#[derive(Debug, Clone)]
pub enum MenuItem {
    Action {
        label: String,
        actions: Vec<Action>,
        target_view_id: Option<u64>,
    },
    Separator {
        label: Option<String>,
    },
    Submenu {
        id: String,
        label: String,
    },
}

#[derive(Debug, Clone)]
pub struct MenuDef {
    pub id: String,
    pub label: Option<String>,
    pub items: Vec<MenuItem>,
}

#[derive(Debug, Clone, Default)]
pub struct MenuConfig {
    pub menus: HashMap<String, MenuDef>,
}

impl MenuConfig {
    pub fn load_from_path(path: Option<&Path>) -> Self {
        let mut cfg = Self::default_menus();
        if let Some(p) = path {
            if let Ok(content) = fs::read_to_string(p) {
                debug!("Parsing menu.xml from {}", p.display());
                if let Err(err) = cfg.merge_xml(&content) {
                    warn!("Failed to parse {}: {}", p.display(), err);
                }
            }
        }
        cfg
    }

    pub fn default_menus() -> Self {
        let mut menus = HashMap::new();
        menus.insert(
            "root-menu".to_string(),
            MenuDef {
                id: "root-menu".to_string(),
                label: None,
                items: vec![
                    MenuItem::Action {
                        label: "Terminal".to_string(),
                        actions: vec![Action::Execute {
                            command: "foot".to_string(),
                        }],
                        target_view_id: None,
                    },
                    MenuItem::Submenu {
                        id: "client-list-combined-menu".to_string(),
                        label: "Windows".to_string(),
                    },
                    MenuItem::Separator {
                        label: None,
                    },
                    MenuItem::Action {
                        label: "Reconfigure".to_string(),
                        actions: vec![Action::Reconfigure],
                        target_view_id: None,
                    },
                    MenuItem::Action {
                        label: "Exit".to_string(),
                        actions: vec![Action::Exit],
                        target_view_id: None,
                    },
                ],
            },
        );
        menus.insert(
            "client-menu".to_string(),
            MenuDef {
                id: "client-menu".to_string(),
                label: None,
                items: vec![
                    MenuItem::Action {
                        label: "Minimize".to_string(),
                        actions: vec![Action::Iconify],
                        target_view_id: None,
                    },
                    MenuItem::Action {
                        label: "Maximize".to_string(),
                        actions: vec![Action::ToggleMaximize {
                            horizontal: true,
                            vertical: true,
                        }],
                        target_view_id: None,
                    },
                    MenuItem::Action {
                        label: "Fullscreen".to_string(),
                        actions: vec![Action::ToggleFullscreen],
                        target_view_id: None,
                    },
                    MenuItem::Action {
                        label: "Roll Up/Down".to_string(),
                        actions: vec![Action::ToggleShade],
                        target_view_id: None,
                    },
                    MenuItem::Action {
                        label: "Decorations".to_string(),
                        actions: vec![Action::ToggleDecorations],
                        target_view_id: None,
                    },
                    MenuItem::Action {
                        label: "Always on Top".to_string(),
                        actions: vec![Action::ToggleAlwaysOnTop],
                        target_view_id: None,
                    },
                    MenuItem::Separator {
                        label: None,
                    },
                    MenuItem::Action {
                        label: "Close".to_string(),
                        actions: vec![Action::Close],
                        target_view_id: None,
                    },
                ],
            },
        );
        Self {
            menus,
        }
    }

    pub fn merge_xml(&mut self, xml: &str) -> Result<(), String> {
        let doc = Document::parse(xml).map_err(|e| format!("menu XML parse error: {e}"))?;
        let root = doc.root_element();
        for child in root.children().filter(|n| n.is_element() && n.tag_name().name() == "menu") {
            if let Some(menu) = self.parse_menu_node(child) {
                self.menus.insert(menu.id.clone(), menu);
            }
        }
        Ok(())
    }

    fn parse_menu_node(&mut self, node: Node) -> Option<MenuDef> {
        let id = node.attribute("id")?.to_string();
        let label = node.attribute("label").map(|s| s.to_string());
        let mut items = Vec::new();
        for child in node.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "item" => {
                    let item_label = child.attribute("label").unwrap_or("").to_string();
                    let actions = parse_actions(child);
                    items.push(MenuItem::Action {
                        label: item_label,
                        actions,
                        target_view_id: None,
                    });
                }
                "separator" => {
                    items.push(MenuItem::Separator {
                        label: child.attribute("label").map(|s| s.to_string()),
                    });
                }
                "menu" => {
                    if let Some(sub_id) = child.attribute("id") {
                        let sub_label = child.attribute("label").unwrap_or(sub_id).to_string();
                        if child.children().any(|n| n.is_element()) {
                            if let Some(def) = self.parse_menu_node(child) {
                                self.menus.insert(def.id.clone(), def);
                            }
                        }
                        items.push(MenuItem::Submenu {
                            id: sub_id.to_string(),
                            label: sub_label,
                        });
                    }
                }
                _ => {}
            }
        }
        Some(MenuDef {
            id,
            label,
            items,
        })
    }
}

#[derive(Debug, Clone)]
struct LayoutRow {
    y: i32,
    height: i32,
    item_index: usize,
    selectable: bool,
}

#[derive(Clone)]
pub struct OpenMenu {
    pub menu_id: String,
    pub position: Point<i32, Logical>,
    pub size: Size<i32, Logical>,
    pub items: Vec<MenuItem>,
    pub selected: Option<usize>,
    pub target_view_id: Option<u64>,
    rows: Vec<LayoutRow>,
    pub buffer: PixelBuffer,
    pub dirty: bool,
}

impl OpenMenu {
    pub fn open(
        def: &MenuDef,
        mut pos: Point<i32, Logical>,
        bounds: Rectangle<i32, Logical>,
        target_view_id: Option<u64>,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) -> Self {
        let (size, rows) = compute_layout(&def.items, theme, font, font_size);
        // Clamp popup inside current output bounds.
        if pos.x + size.w > bounds.loc.x + bounds.size.w {
            pos.x = (bounds.loc.x + bounds.size.w - size.w).max(bounds.loc.x);
        }
        if pos.y + size.h > bounds.loc.y + bounds.size.h {
            pos.y = (bounds.loc.y + bounds.size.h - size.h).max(bounds.loc.y);
        }
        pos.x = pos.x.max(bounds.loc.x);
        pos.y = pos.y.max(bounds.loc.y);

        let buffer = render_menu_buffer(&def.items, &rows, size, None, theme, font, font_size);
        Self {
            menu_id: def.id.clone(),
            position: pos,
            size,
            items: def.items.clone(),
            selected: None,
            target_view_id,
            rows,
            buffer,
            dirty: false,
        }
    }

    pub fn geometry(&self) -> Rectangle<i32, Logical> {
        Rectangle::new(self.position, self.size)
    }

    pub fn hit_test(&self, pt: Point<f64, Logical>) -> Option<usize> {
        let lx = pt.x - self.position.x as f64;
        let ly = pt.y - self.position.y as f64;
        if lx < 0.0 || ly < 0.0 || lx >= self.size.w as f64 || ly >= self.size.h as f64 {
            return None;
        }
        let iy = ly as i32;
        for row in &self.rows {
            if row.selectable && iy >= row.y && iy < row.y + row.height {
                return Some(row.item_index);
            }
        }
        None
    }

    pub fn update_hover(
        &mut self,
        pt: Point<f64, Logical>,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) {
        let next = self.hit_test(pt);
        if next != self.selected {
            self.selected = next;
            self.buffer = render_menu_buffer(
                &self.items,
                &self.rows,
                self.size,
                self.selected,
                theme,
                font,
                font_size,
            );
            self.dirty = true;
        }
    }

    pub fn move_selection(
        &mut self,
        delta: i32,
        theme: &Theme,
        font: &FontRenderer,
        font_size: f32,
    ) {
        let selectable: Vec<usize> =
            self.rows.iter().filter(|r| r.selectable).map(|r| r.item_index).collect();
        if selectable.is_empty() {
            return;
        }
        let next_pos = match self.selected.and_then(|s| selectable.iter().position(|&i| i == s)) {
            Some(idx) => {
                let len = selectable.len() as i32;
                ((idx as i32 + delta).rem_euclid(len)) as usize
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    selectable.len() - 1
                }
            }
        };
        self.selected = Some(selectable[next_pos]);
        self.buffer = render_menu_buffer(
            &self.items,
            &self.rows,
            self.size,
            self.selected,
            theme,
            font,
            font_size,
        );
        self.dirty = true;
    }

    pub fn selected_item(&self) -> Option<&MenuItem> {
        self.selected.and_then(|idx| self.items.get(idx))
    }
}

fn compute_layout(
    items: &[MenuItem],
    theme: &Theme,
    font: &FontRenderer,
    font_size: f32,
) -> (Size<i32, Logical>, Vec<LayoutRow>) {
    let bw = theme.menu_border_width;
    let pad_x = theme.menu_items_padding_x;
    let pad_y = theme.menu_items_padding_y;
    let line_h = font.line_height(font_size).ceil() as i32;
    let item_h = (line_h + pad_y * 2).max(20);
    let sep_plain_h = theme.menu_separator_width + theme.menu_separator_padding_height * 2;

    let mut max_w = theme.menu_min_width;
    let mut y = bw;
    let mut rows = Vec::with_capacity(items.len());

    for (idx, item) in items.iter().enumerate() {
        let (h, selectable, label) = match item {
            MenuItem::Action {
                label,
                ..
            } => (item_h, true, label.as_str()),
            MenuItem::Submenu {
                label,
                ..
            } => (item_h, true, label.as_str()),
            MenuItem::Separator {
                label: Some(lbl),
            } if !lbl.is_empty() => (item_h, false, lbl.as_str()),
            MenuItem::Separator {
                ..
            } => (sep_plain_h, false, ""),
        };
        if !label.is_empty() {
            let tw = font.measure_text(label, font_size).ceil() as i32 + pad_x * 2 + 24;
            max_w = max_w.max(tw);
        }
        rows.push(LayoutRow {
            y,
            height: h,
            item_index: idx,
            selectable,
        });
        y += h;
    }

    let w = max_w.clamp(theme.menu_min_width.max(120), theme.menu_max_width.max(220)) + bw * 2;
    let h = (y + bw).max(bw * 2 + 10);
    (Size::from((w, h)), rows)
}

fn render_menu_buffer(
    items: &[MenuItem],
    rows: &[LayoutRow],
    size: Size<i32, Logical>,
    selected: Option<usize>,
    theme: &Theme,
    font: &FontRenderer,
    font_size: f32,
) -> PixelBuffer {
    let w = size.w.max(1) as u32;
    let h = size.h.max(1) as u32;
    let mut pixmap = Pixmap::new(w, h).expect("menu pixmap allocation");
    let bw = theme.menu_border_width as f32;

    fill_rect(&mut pixmap, 0.0, 0.0, w as f32, h as f32, theme.menu_items_bg_color);

    let inner_w = (w as f32 - bw * 2.0).max(1.0);
    let pad_x = theme.menu_items_padding_x as f32;

    for row in rows {
        let item = &items[row.item_index];
        let ry = row.y as f32;
        let rh = row.height as f32;
        let is_selected = selected == Some(row.item_index);

        match item {
            MenuItem::Action {
                label,
                ..
            } => {
                let text_color = if is_selected {
                    fill_rect(&mut pixmap, bw, ry, inner_w, rh, theme.menu_items_active_bg_color);
                    theme.menu_items_active_text_color
                } else {
                    theme.menu_items_text_color
                };
                font.draw_text(
                    &mut pixmap,
                    label,
                    bw + pad_x,
                    ry,
                    inner_w - pad_x * 2.0,
                    rh,
                    font_size,
                    text_color,
                    Justification::Left,
                );
            }
            MenuItem::Submenu {
                label,
                ..
            } => {
                let text_color = if is_selected {
                    fill_rect(&mut pixmap, bw, ry, inner_w, rh, theme.menu_items_active_bg_color);
                    theme.menu_items_active_text_color
                } else {
                    theme.menu_items_text_color
                };
                font.draw_text(
                    &mut pixmap,
                    label,
                    bw + pad_x,
                    ry,
                    inner_w - pad_x * 2.0 - 12.0,
                    rh,
                    font_size,
                    text_color,
                    Justification::Left,
                );
                font.draw_text(
                    &mut pixmap,
                    ">",
                    bw + inner_w - pad_x - 10.0,
                    ry,
                    12.0,
                    rh,
                    font_size,
                    text_color,
                    Justification::Right,
                );
            }
            MenuItem::Separator {
                label: Some(lbl),
            } if !lbl.is_empty() => {
                fill_rect(&mut pixmap, bw, ry, inner_w, rh, theme.menu_title_bg_color);
                font.draw_text(
                    &mut pixmap,
                    lbl,
                    bw + pad_x,
                    ry,
                    inner_w - pad_x * 2.0,
                    rh,
                    font_size,
                    theme.menu_title_text_color,
                    theme.menu_title_text_justify,
                );
            }
            MenuItem::Separator {
                ..
            } => {
                let line_y = ry + (rh - theme.menu_separator_width as f32) * 0.5;
                let sep_pad = theme.menu_separator_padding_width as f32;
                fill_rect(
                    &mut pixmap,
                    bw + sep_pad,
                    line_y,
                    (inner_w - sep_pad * 2.0).max(1.0),
                    theme.menu_separator_width as f32,
                    theme.menu_separator_color,
                );
            }
        }
    }

    if bw > 0.0 {
        stroke_rect(&mut pixmap, 0.0, 0.0, w as f32, h as f32, bw, theme.menu_border_color);
    }

    let bytes = pixmap_to_argb8888(&pixmap);
    PixelBuffer::from_slice(&bytes, Fourcc::ARGB8888, (w as i32, h as i32), 1, Transform::Normal)
}
