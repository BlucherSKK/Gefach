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
//! Openbox/gefach `themerc` theme loader and defaults matching `docs/themerc`.

pub mod color;
pub mod font;
pub mod render;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use tracing::debug;

use crate::config::rcxml::TitlebarButton;
use crate::config::{data_dirs, find_config_file};
use color::Rgba;
use font::Justification;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GradientKind {
    #[default]
    Solid,
    Vertical,
    SplitVertical,
}

#[derive(Debug, Clone)]
pub struct TitleBg {
    pub gradient: GradientKind,
    pub color: Rgba,
    pub color_to: Option<Rgba>,
    pub color_split_to: Option<Rgba>,
    pub color_to_split_to: Option<Rgba>,
}

#[derive(Debug, Clone)]
pub struct WindowTheme {
    pub border_color: Rgba,
    pub title_bg: TitleBg,
    pub label_text_color: Rgba,
    pub button_unpressed_color: Rgba,
    pub button_colors: HashMap<TitlebarButton, Rgba>,
    pub shadow_size: i32,
    pub shadow_color: Rgba,
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub border_width: i32,
    pub titlebar_padding_width: i32,
    pub titlebar_padding_height: i32,
    pub titlebar_height: i32,
    pub window_label_text_justify: Justification,
    pub window_button_width: i32,
    pub window_button_height: i32,
    pub window_button_spacing: i32,
    pub window_button_hover_bg_color: Rgba,
    pub window_button_hover_bg_corner_radius: i32,
    pub toggled_keybind_color: Rgba,

    pub active: WindowTheme,
    pub inactive: WindowTheme,

    // menu
    pub menu_overlap_x: i32,
    pub menu_overlap_y: i32,
    pub menu_min_width: i32,
    pub menu_max_width: i32,
    pub menu_border_width: i32,
    pub menu_border_color: Rgba,
    pub menu_items_bg_color: Rgba,
    pub menu_items_text_color: Rgba,
    pub menu_items_active_bg_color: Rgba,
    pub menu_items_active_text_color: Rgba,
    pub menu_items_padding_x: i32,
    pub menu_items_padding_y: i32,
    pub menu_separator_width: i32,
    pub menu_separator_padding_width: i32,
    pub menu_separator_padding_height: i32,
    pub menu_separator_color: Rgba,
    pub menu_title_bg_color: Rgba,
    pub menu_title_text_color: Rgba,
    pub menu_title_text_justify: Justification,

    // osd
    pub osd_bg_color: Rgba,
    pub osd_border_color: Rgba,
    pub osd_border_width: i32,
    pub osd_label_text_color: Rgba,
    pub osd_switcher_width: i32,
    pub osd_switcher_padding: i32,
    pub osd_switcher_item_padding_x: i32,
    pub osd_switcher_item_padding_y: i32,
    pub osd_switcher_item_active_border_width: i32,
    pub osd_switcher_item_active_border_color: Rgba,
    pub osd_switcher_item_active_bg_color: Rgba,
    /// Inactive switcher row. `None` means the OSD background shows through.
    pub osd_switcher_item_bg_color: Option<Rgba>,
    osd_set: OsdSet,
    /// Canonical names set by their own key. An Openbox alias does not replace them.
    set_keys: HashSet<String>,
    pub osd_workspace_box_width: i32,
    pub osd_workspace_box_height: i32,
    pub osd_workspace_box_border_width: i32,

    // snapping overlay
    pub snap_overlay_region_bg_color: Rgba,
    pub snap_overlay_edge_bg_color: Rgba,
    pub snap_overlay_region_border_width: i32,
    pub snap_overlay_edge_border_width: i32,
    pub snap_overlay_region_border_color: Rgba,
    pub snap_overlay_edge_border_color: Rgba,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            border_width: 1,
            titlebar_padding_width: 0,
            titlebar_padding_height: 0,
            titlebar_height: 26,
            window_label_text_justify: Justification::Center,
            window_button_width: 26,
            window_button_height: 26,
            window_button_spacing: 0,
            window_button_hover_bg_color: Rgba::new(0x80, 0x80, 0x80, 0x20),
            window_button_hover_bg_corner_radius: 0,
            toggled_keybind_color: Rgba::rgb(0xff, 0x00, 0x00),

            active: WindowTheme {
                border_color: Rgba::rgb(0xaa, 0xaa, 0xaa),
                title_bg: TitleBg {
                    gradient: GradientKind::Solid,
                    color: Rgba::rgb(0xe1, 0xde, 0xdb),
                    color_to: None,
                    color_split_to: None,
                    color_to_split_to: None,
                },
                label_text_color: Rgba::rgb(0x00, 0x00, 0x00),
                button_unpressed_color: Rgba::rgb(0x00, 0x00, 0x00),
                button_colors: HashMap::new(),
                shadow_size: 60,
                shadow_color: Rgba::new(0x00, 0x00, 0x00, 0x60),
            },
            inactive: WindowTheme {
                border_color: Rgba::rgb(0xaa, 0xaa, 0xaa),
                title_bg: TitleBg {
                    gradient: GradientKind::Solid,
                    color: Rgba::rgb(0xf6, 0xf5, 0xf4),
                    color_to: None,
                    color_split_to: None,
                    color_to_split_to: None,
                },
                label_text_color: Rgba::rgb(0x00, 0x00, 0x00),
                button_unpressed_color: Rgba::rgb(0x00, 0x00, 0x00),
                button_colors: HashMap::new(),
                shadow_size: 40,
                shadow_color: Rgba::new(0x00, 0x00, 0x00, 0x40),
            },

            menu_overlap_x: 0,
            menu_overlap_y: 0,
            menu_min_width: 20,
            menu_max_width: 260,
            menu_border_width: 1,
            menu_border_color: Rgba::rgb(0xaa, 0xaa, 0xaa),
            menu_items_bg_color: Rgba::rgb(0xfc, 0xfb, 0xfa),
            menu_items_text_color: Rgba::rgb(0x00, 0x00, 0x00),
            menu_items_active_bg_color: Rgba::rgb(0xe1, 0xde, 0xdb),
            menu_items_active_text_color: Rgba::rgb(0x00, 0x00, 0x00),
            menu_items_padding_x: 7,
            menu_items_padding_y: 4,
            menu_separator_width: 1,
            menu_separator_padding_width: 6,
            menu_separator_padding_height: 3,
            menu_separator_color: Rgba::rgb(0x88, 0x88, 0x88),
            menu_title_bg_color: Rgba::rgb(0x58, 0x9b, 0xda),
            menu_title_text_color: Rgba::rgb(0xff, 0xff, 0xff),
            menu_title_text_justify: Justification::Center,

            osd_bg_color: Rgba::rgb(0xe1, 0xde, 0xdb),
            osd_border_color: Rgba::rgb(0x00, 0x00, 0x00),
            osd_border_width: 1,
            osd_label_text_color: Rgba::rgb(0x00, 0x00, 0x00),
            osd_switcher_width: 600,
            osd_switcher_padding: 4,
            osd_switcher_item_padding_x: 10,
            osd_switcher_item_padding_y: 3,
            osd_switcher_item_active_border_width: 2,
            osd_switcher_item_active_border_color: Rgba::rgb(0x70, 0x6f, 0x6d),
            osd_switcher_item_active_bg_color: Rgba::rgb(0xbf, 0xbc, 0xba),
            osd_switcher_item_bg_color: None,
            osd_set: OsdSet::default(),
            set_keys: HashSet::new(),
            osd_workspace_box_width: 20,
            osd_workspace_box_height: 20,
            osd_workspace_box_border_width: 2,

            snap_overlay_region_bg_color: Rgba::new(0x80, 0x80, 0xb3, 0x80),
            snap_overlay_edge_bg_color: Rgba::new(0x80, 0x80, 0xb3, 0x80),
            snap_overlay_region_border_width: 1,
            snap_overlay_edge_border_width: 1,
            snap_overlay_region_border_color: Rgba::rgb(0xdd, 0xdd, 0xa6),
            snap_overlay_edge_border_color: Rgba::rgb(0xdd, 0xdd, 0xa6),
        }
    }
}

impl Theme {
    /// Load named theme from XDG data dirs, then apply `themerc-override` from config dir.
    pub fn load(
        theme_name: Option<&str>,
        explicit_config_dir: Option<&Path>,
        merge_config: bool,
    ) -> Self {
        let mut theme = Self::default();
        // `<name>default</name>` keeps the built-in values. The user styles them with `<overwrite>`.
        if theme_name.is_some_and(|name| name.trim().eq_ignore_ascii_case("default")) {
            theme.titlebar_height =
                (theme.window_button_height + 2 * theme.titlebar_padding_height).max(18);
            return theme;
        }

        if let Some(name) = theme_name {
            for base in data_dirs() {
                let candidates = [
                    base.join("themes").join(name).join("gefach/themerc"),
                    base.join("themes").join(name).join("openbox-3/themerc"),
                ];
                let mut found = false;
                for path in candidates {
                    if path.is_file() {
                        if let Ok(text) = fs::read_to_string(&path) {
                            debug!("Loading theme from {}", path.display());
                            theme.apply_str(&text);
                            found = true;
                            break;
                        }
                    }
                }
                if found {
                    break;
                }
            }
        }

        if let Some(override_path) =
            find_config_file("themerc-override", explicit_config_dir, merge_config)
        {
            if let Ok(text) = fs::read_to_string(&override_path) {
                debug!("Applying theme override from {}", override_path.display());
                theme.apply_str(&text);
            }
        }

        theme.titlebar_height =
            (theme.window_button_height + 2 * theme.titlebar_padding_height).max(18);
        theme
    }

    pub fn apply_str(&mut self, text: &str) {
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, val)) = line.split_once(':') else {
                continue;
            };
            let k = key.trim().to_ascii_lowercase();
            let v = val.trim();
            self.apply_line(&k, v);
        }
        self.titlebar_height =
            (self.window_button_height + 2 * self.titlebar_padding_height).max(18);
        self.finish_osd();
    }

    pub fn button_color(&self, active: bool, btn: TitlebarButton) -> Rgba {
        let wt = if active {
            &self.active
        } else {
            &self.inactive
        };
        wt.button_colors.get(&btn).copied().unwrap_or(wt.button_unpressed_color)
    }

    /// Set canonical style objects from `<theme><overwrite>`. Unknown names are skipped.
    pub fn apply_overwrite(&mut self, items: &[(String, String)]) {
        for (name, value) in items {
            let k = name.trim().to_ascii_lowercase();
            if self.apply_entry(&k, value.trim()) {
                self.set_keys.insert(k);
            }
        }
        self.titlebar_height =
            (self.window_button_height + 2 * self.titlebar_padding_height).max(18);
        self.finish_osd();
    }

    fn apply_line(&mut self, k: &str, v: &str) {
        if self.apply_entry(k, v) {
            self.set_keys.insert(k.to_string());
        }
        for target in openbox_aliases(k) {
            if self.set_keys.contains(*target) {
                continue;
            }
            if self.apply_entry(target, v) {
                self.set_keys.insert((*target).to_string());
            }
        }
    }

    fn apply_entry(&mut self, k: &str, v: &str) -> bool {
        let parse_i = || v.parse::<i32>().ok();
        let parse_c = || {
            let first = v.split(',').next().unwrap_or(v);
            Rgba::parse(first)
        };
        let parse_grad = |s: &str| {
            let low = s.to_ascii_lowercase();
            if low.contains("splitvertical") {
                GradientKind::SplitVertical
            } else if low.contains("vertical") {
                GradientKind::Vertical
            } else {
                GradientKind::Solid
            }
        };

        match k {
            "border.width" => {
                if let Some(n) = parse_i() {
                    self.border_width = n.max(0);
                }
            }
            "window.titlebar.padding.width" => {
                if let Some(n) = parse_i() {
                    self.titlebar_padding_width = n.max(0);
                }
            }
            "window.titlebar.padding.height" => {
                if let Some(n) = parse_i() {
                    self.titlebar_padding_height = n.max(0);
                }
            }
            "window.active.border.color" => {
                if let Some(c) = parse_c() {
                    self.active.border_color = c;
                }
            }
            "window.inactive.border.color" => {
                if let Some(c) = parse_c() {
                    self.inactive.border_color = c;
                }
            }
            "window.active.indicator.toggled-keybind.color" => {
                if let Some(c) = parse_c() {
                    self.toggled_keybind_color = c;
                }
            }
            "window.active.title.bg" => self.active.title_bg.gradient = parse_grad(v),
            "window.inactive.title.bg" => self.inactive.title_bg.gradient = parse_grad(v),
            "window.*.title.bg" => {
                let g = parse_grad(v);
                self.active.title_bg.gradient = g;
                self.inactive.title_bg.gradient = g;
            }
            "window.active.title.bg.color" => {
                if let Some(c) = parse_c() {
                    self.active.title_bg.color = c;
                }
            }
            "window.inactive.title.bg.color" => {
                if let Some(c) = parse_c() {
                    self.inactive.title_bg.color = c;
                }
            }
            "window.active.title.bg.colorto" => {
                self.active.title_bg.color_to = parse_c();
            }
            "window.inactive.title.bg.colorto" => {
                self.inactive.title_bg.color_to = parse_c();
            }
            "window.active.title.bg.color.splitto" => {
                self.active.title_bg.color_split_to = parse_c();
            }
            "window.inactive.title.bg.color.splitto" => {
                self.inactive.title_bg.color_split_to = parse_c();
            }
            "window.active.title.bg.colorto.splitto" => {
                self.active.title_bg.color_to_split_to = parse_c();
            }
            "window.inactive.title.bg.colorto.splitto" => {
                self.inactive.title_bg.color_to_split_to = parse_c();
            }
            "window.active.label.text.color" => {
                if let Some(c) = parse_c() {
                    self.active.label_text_color = c;
                }
            }
            "window.inactive.label.text.color" => {
                if let Some(c) = parse_c() {
                    self.inactive.label_text_color = c;
                }
            }
            "window.label.text.justify" => self.window_label_text_justify = Justification::parse(v),
            "window.button.width" => {
                if let Some(n) = parse_i() {
                    self.window_button_width = n.max(12);
                }
            }
            "window.button.height" => {
                if let Some(n) = parse_i() {
                    self.window_button_height = n.max(12);
                }
            }
            "window.button.spacing" => {
                if let Some(n) = parse_i() {
                    self.window_button_spacing = n.max(0);
                }
            }
            "window.button.hover.bg.color" => {
                if let Some(c) = parse_c() {
                    self.window_button_hover_bg_color = c;
                }
            }
            "window.button.hover.bg.corner-radius" => {
                if let Some(n) = parse_i() {
                    self.window_button_hover_bg_corner_radius = n.max(0);
                }
            }
            "window.active.button.unpressed.image.color" => {
                if let Some(c) = parse_c() {
                    self.active.button_unpressed_color = c;
                }
            }
            "window.inactive.button.unpressed.image.color" => {
                if let Some(c) = parse_c() {
                    self.inactive.button_unpressed_color = c;
                }
            }
            "window.active.shadow.size" => {
                if let Some(n) = parse_i() {
                    self.active.shadow_size = n.max(0);
                }
            }
            "window.inactive.shadow.size" => {
                if let Some(n) = parse_i() {
                    self.inactive.shadow_size = n.max(0);
                }
            }
            "window.active.shadow.color" => {
                if let Some(c) = parse_c() {
                    self.active.shadow_color = c;
                }
            }
            "window.inactive.shadow.color" => {
                if let Some(c) = parse_c() {
                    self.inactive.shadow_color = c;
                }
            }
            "menu.overlap.x" => {
                if let Some(n) = parse_i() {
                    self.menu_overlap_x = n;
                }
            }
            "menu.overlap.y" => {
                if let Some(n) = parse_i() {
                    self.menu_overlap_y = n;
                }
            }
            "menu.width.min" => {
                if let Some(n) = parse_i() {
                    self.menu_min_width = n.max(20);
                }
            }
            "menu.width.max" => {
                if let Some(n) = parse_i() {
                    self.menu_max_width = n.max(self.menu_min_width);
                }
            }
            "menu.border.width" => {
                if let Some(n) = parse_i() {
                    self.menu_border_width = n.max(0);
                }
            }
            "menu.border.color" => {
                if let Some(c) = parse_c() {
                    self.menu_border_color = c;
                }
            }
            "menu.items.bg.color" => {
                if let Some(c) = parse_c() {
                    self.menu_items_bg_color = c;
                }
            }
            "menu.items.text.color" => {
                if let Some(c) = parse_c() {
                    self.menu_items_text_color = c;
                }
            }
            "menu.items.active.bg.color" => {
                if let Some(c) = parse_c() {
                    self.menu_items_active_bg_color = c;
                }
            }
            "menu.items.active.text.color" => {
                if let Some(c) = parse_c() {
                    self.menu_items_active_text_color = c;
                }
            }
            "menu.items.padding.x" => {
                if let Some(n) = parse_i() {
                    self.menu_items_padding_x = n.max(0);
                }
            }
            "menu.items.padding.y" => {
                if let Some(n) = parse_i() {
                    self.menu_items_padding_y = n.max(0);
                }
            }
            "menu.separator.width" => {
                if let Some(n) = parse_i() {
                    self.menu_separator_width = n.max(1);
                }
            }
            "menu.separator.padding.width" => {
                if let Some(n) = parse_i() {
                    self.menu_separator_padding_width = n.max(0);
                }
            }
            "menu.separator.padding.height" => {
                if let Some(n) = parse_i() {
                    self.menu_separator_padding_height = n.max(0);
                }
            }
            "menu.separator.color" => {
                if let Some(c) = parse_c() {
                    self.menu_separator_color = c;
                }
            }
            "menu.title.bg.color" => {
                if let Some(c) = parse_c() {
                    self.menu_title_bg_color = c;
                }
            }
            "menu.title.text.color" => {
                if let Some(c) = parse_c() {
                    self.menu_title_text_color = c;
                }
            }
            "menu.title.text.justify" => self.menu_title_text_justify = Justification::parse(v),
            "osd.bg.color" => {
                if let Some(c) = parse_c() {
                    self.osd_bg_color = c;
                    self.osd_set.bg = true;
                }
            }
            "osd.border.color" => {
                if let Some(c) = parse_c() {
                    self.osd_border_color = c;
                    self.osd_set.border_color = true;
                }
            }
            "osd.border.width" => {
                if let Some(n) = parse_i() {
                    self.osd_border_width = n.max(0);
                    self.osd_set.border_width = true;
                }
            }
            "osd.label.text.color" => {
                if let Some(c) = parse_c() {
                    self.osd_label_text_color = c;
                    self.osd_set.label = true;
                }
            }
            "osd.hilight.bg.color" => {
                if let Some(c) = parse_c() {
                    self.osd_switcher_item_active_bg_color = c;
                    self.osd_set.item_active_bg = true;
                }
            }
            "osd.unhilight.bg.color" => {
                if let Some(c) = parse_c() {
                    self.osd_switcher_item_bg_color = Some(c);
                }
            }
            "osd.window-switcher.style-classic.width" => {
                if let Some(n) = parse_i() {
                    self.osd_switcher_width = n.max(200);
                }
            }
            "osd.window-switcher.style-classic.padding" => {
                if let Some(n) = parse_i() {
                    self.osd_switcher_padding = n.max(0);
                }
            }
            "osd.window-switcher.style-classic.item.active.bg.color" => {
                if let Some(c) = parse_c() {
                    self.osd_switcher_item_active_bg_color = c;
                    self.osd_set.item_active_bg = true;
                }
            }
            "osd.window-switcher.style-classic.item.active.border.color" => {
                if let Some(c) = parse_c() {
                    self.osd_switcher_item_active_border_color = c;
                    self.osd_set.item_active_border = true;
                }
            }
            "osd.window-switcher.style-classic.item.active.border.width" => {
                if let Some(n) = parse_i() {
                    self.osd_switcher_item_active_border_width = n.max(0);
                }
            }
            "osd.workspace-switcher.boxes.width" => {
                if let Some(n) = parse_i() {
                    self.osd_workspace_box_width = n.max(8);
                }
            }
            "osd.workspace-switcher.boxes.height" => {
                if let Some(n) = parse_i() {
                    self.osd_workspace_box_height = n.max(8);
                }
            }
            "osd.workspace-switcher.boxes.border.width" => {
                if let Some(n) = parse_i() {
                    self.osd_workspace_box_border_width = n.max(0);
                }
            }
            "snapping.overlay.region.bg.color" => {
                if let Some(c) = parse_c() {
                    self.snap_overlay_region_bg_color = c;
                }
            }
            "snapping.overlay.edge.bg.color" => {
                if let Some(c) = parse_c() {
                    self.snap_overlay_edge_bg_color = c;
                }
            }
            "snapping.overlay.region.border.width" => {
                if let Some(n) = parse_i() {
                    self.snap_overlay_region_border_width = n.max(0);
                }
            }
            "snapping.overlay.edge.border.width" => {
                if let Some(n) = parse_i() {
                    self.snap_overlay_edge_border_width = n.max(0);
                }
            }
            "snapping.overlay.region.border.color" => {
                if let Some(c) = parse_c() {
                    self.snap_overlay_region_border_color = c;
                }
            }
            "snapping.overlay.edge.border.color" => {
                if let Some(c) = parse_c() {
                    self.snap_overlay_edge_border_color = c;
                }
            }
            _ => {
                // Per-button image colors: window.{active,inactive}.button.<type>.unpressed.image.color
                if let Some(rest) = k.strip_prefix("window.") {
                    let (wt_active, rest) = if let Some(r) = rest.strip_prefix("active.button.") {
                        (true, r)
                    } else if let Some(r) = rest.strip_prefix("inactive.button.") {
                        (false, r)
                    } else {
                        return false;
                    };
                    if let Some(btn_name) = rest.strip_suffix(".unpressed.image.color") {
                        if let (Some(btn), Some(c)) =
                            (TitlebarButton::from_name(btn_name), parse_c())
                        {
                            if wt_active {
                                self.active.button_colors.insert(btn, c);
                            } else {
                                self.inactive.button_colors.insert(btn, c);
                            }
                            return true;
                        }
                    }
                }
                return false;
            }
        }
        true
    }

    /// Themes that only style titlebars still color the OSD. Labwc uses the same fallbacks.
    fn finish_osd(&mut self) {
        if !self.osd_set.bg {
            self.osd_bg_color = self.active.title_bg.color;
        }
        if !self.osd_set.label {
            self.osd_label_text_color = self.active.label_text_color;
        }
        if !self.osd_set.border_color {
            self.osd_border_color = self.osd_label_text_color;
        }
        if !self.osd_set.border_width {
            self.osd_border_width = self.border_width;
        }
        if !self.osd_set.item_active_border {
            self.osd_switcher_item_active_border_color =
                self.osd_label_text_color.with_alpha_percent(50);
        }
        if !self.osd_set.item_active_bg {
            let tint = self.osd_label_text_color.with_alpha_percent(15);
            self.osd_switcher_item_active_bg_color = self.osd_bg_color.over(tint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_name_skips_theme_files() {
        let theme = Theme::load(Some(" Default "), None, false);
        let stock = Theme::default();
        assert_eq!(theme.active.title_bg.color, stock.active.title_bg.color);
        assert_eq!(theme.osd_border_color, stock.osd_border_color);
        assert_eq!(theme.border_width, stock.border_width);
        assert!(theme.set_keys.is_empty());
    }

    #[test]
    fn osd_inherits_active_title_when_themerc_omits_osd() {
        let mut theme = Theme::default();
        theme.apply_str(
            "window.active.title.bg.color: #2f3050\n\
             window.active.label.text.color: #ffffff\n\
             border.width: 2\n",
        );
        assert_eq!(theme.osd_bg_color, Rgba::rgb(0x2f, 0x30, 0x50));
        assert_eq!(theme.osd_label_text_color, Rgba::rgb(255, 255, 255));
        assert_eq!(theme.osd_border_color, Rgba::rgb(255, 255, 255));
        assert_eq!(theme.osd_border_width, 2);
        assert_ne!(theme.osd_switcher_item_active_bg_color, Rgba::rgb(0xbf, 0xbc, 0xba));
    }

    #[test]
    fn explicit_osd_and_hilight_colors_win() {
        let mut theme = Theme::default();
        theme.apply_str(
            "window.active.title.bg.color: #2f3050\n\
             osd.bg.color: #112233\n\
             osd.hilight.bg.color: #4A90D9\n\
             osd.unhilight.bg.color: #747474\n",
        );
        assert_eq!(theme.osd_bg_color, Rgba::rgb(0x11, 0x22, 0x33));
        assert_eq!(theme.osd_switcher_item_active_bg_color, Rgba::rgb(0x4a, 0x90, 0xd9));
        assert_eq!(theme.osd_switcher_item_bg_color, Some(Rgba::rgb(0x74, 0x74, 0x74)));
    }

    #[test]
    fn openbox_border_colors_fill_the_switcher_instead_of_the_label() {
        let mut theme = Theme::default();
        theme.apply_str(
            "window.active.title.bg.color: #2f3050\n\
             window.active.label.text.color: #ffffff\n\
             menu.items.bg.color: #66677b\n\
             menu.items.active.bg.color: #1c1e2d\n\
             menu.items.active.bg.border.color: #4b4c65\n\
             menu.title.bg.border.color: black\n\
             borderWidth: 1\n\
             border.color: #000000\n",
        );
        assert_eq!(theme.active.border_color, Rgba::rgb(0, 0, 0));
        assert_eq!(theme.inactive.border_color, Rgba::rgb(0, 0, 0));
        assert_eq!(theme.menu_border_color, Rgba::rgb(0, 0, 0));
        assert_eq!(theme.border_width, 1);
        assert_eq!(theme.osd_bg_color, Rgba::rgb(0x2f, 0x30, 0x50));
        assert_eq!(theme.osd_label_text_color, Rgba::rgb(255, 255, 255));
        assert_eq!(theme.osd_border_color, Rgba::rgb(0, 0, 0));
        assert_eq!(theme.osd_border_width, 1);
        assert_eq!(theme.osd_switcher_item_active_bg_color, Rgba::rgb(0x1c, 0x1e, 0x2d));
        assert_eq!(theme.osd_switcher_item_active_border_color, Rgba::rgb(0x4b, 0x4c, 0x65));
        assert_eq!(theme.osd_switcher_item_bg_color, Some(Rgba::rgb(0x66, 0x67, 0x7b)));
    }

    #[test]
    fn explicit_osd_border_beats_a_later_openbox_border_color() {
        let mut theme = Theme::default();
        theme.apply_str(
            "osd.border.color: #112233\n\
             border.color: #000000\n",
        );
        assert_eq!(theme.osd_border_color, Rgba::rgb(0x11, 0x22, 0x33));
        assert_eq!(theme.active.border_color, Rgba::rgb(0, 0, 0));
    }

    #[test]
    fn overwrite_sets_a_canonical_name() {
        let mut theme = Theme::default();
        theme.apply_str("border.color: #000000\n");
        theme.apply_overwrite(&[("osd.border.color".to_string(), "#4b4c65".to_string())]);
        assert_eq!(theme.osd_border_color, Rgba::rgb(0x4b, 0x4c, 0x65));
        assert_eq!(theme.active.border_color, Rgba::rgb(0, 0, 0));
    }
}

/// Openbox-3 keys that fill a Gefach style object when that object was not set by its own name.
fn openbox_aliases(key: &str) -> &'static [&'static str] {
    match key {
        "borderwidth" => &["border.width", "osd.border.width"],
        "border.width" => &["osd.border.width"],
        "border.color" => &[
            "window.active.border.color",
            "window.inactive.border.color",
            "osd.border.color",
            "menu.border.color",
        ],
        "window.active.border.color" => &["osd.border.color"],
        "window.active.title.bg.color" => &["osd.bg.color"],
        "window.active.label.text.color" => &["osd.label.text.color"],
        "menu.items.bg.color" => &["osd.unhilight.bg.color"],
        "menu.items.active.bg.color" => &["osd.hilight.bg.color"],
        "menu.items.active.bg.border.color" => {
            &["osd.window-switcher.style-classic.item.active.border.color"]
        }
        "menu.title.bg.border.color" => &["menu.border.color"],
        "padding.width" => &["window.titlebar.padding.width"],
        _ => &[],
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct OsdSet {
    bg: bool,
    border_color: bool,
    border_width: bool,
    label: bool,
    item_active_bg: bool,
    item_active_border: bool,
}
