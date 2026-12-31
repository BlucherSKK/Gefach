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

pub mod border;
pub mod color;
pub mod font;
pub mod render;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use tracing::{debug, warn};

use crate::config::rcxml::{ThemeBorderOverwrite, TitlebarButton};
use crate::config::{data_dirs, find_config_file};
use border::{BorderStyle, BorderTexture};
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
    pub border: BorderStyle,
    pub title_bg: TitleBg,
    pub label_text_color: Rgba,
    pub button_unpressed_color: Rgba,
    pub button_colors: HashMap<TitlebarButton, Rgba>,
    pub shadow_size: i32,
    pub shadow_color: Rgba,
}

#[derive(Debug, Clone)]
pub struct DockappTheme {
    pub border: BorderStyle,
    pub border_width: i32,
    pub bg_color: Rgba,
    pub font_color: Rgba,
    pub font_name: Option<String>,
    pub font_size: Option<f32>,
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

    // dockapps
    pub dockapp: DockappTheme,
    dockapp_set: DockappStyleSet,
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
                border: BorderStyle::Color(Rgba::rgb(0xaa, 0xaa, 0xaa)),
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
                border: BorderStyle::Color(Rgba::rgb(0xaa, 0xaa, 0xaa)),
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

            dockapp: DockappTheme {
                border: BorderStyle::Color(Rgba::rgb(0xaa, 0xaa, 0xaa)),
                border_width: 1,
                bg_color: Rgba::rgb(0xe1, 0xde, 0xdb),
                font_color: Rgba::rgb(0x00, 0x00, 0x00),
                font_name: None,
                font_size: None,
            },
            dockapp_set: DockappStyleSet::default(),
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
            theme.refresh_titlebar_height();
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
                            theme.apply_str_with_base(&text, path.parent());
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
                theme.apply_str_with_base(&text, override_path.parent());
            }
        }

        theme.refresh_titlebar_height();
        theme
    }

    pub fn apply_str(&mut self, text: &str) {
        self.apply_str_with_base(text, None);
    }

    pub fn apply_str_with_base(&mut self, text: &str, base_dir: Option<&Path>) {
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
            self.apply_line(&k, v, base_dir);
        }
        self.refresh_titlebar_height();
        self.finish_osd();
        self.finish_dockapp();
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
            if self.apply_entry(&k, value.trim(), None) {
                self.set_keys.insert(k);
            }
        }
        self.refresh_titlebar_height();
        self.finish_osd();
        self.finish_dockapp();
    }

    /// Apply structured `<item name="..." type="color|texture|sidecolor" ... />` border overwrites.
    pub fn apply_border_overwrites(
        &mut self,
        items: &[ThemeBorderOverwrite],
        base_dir: Option<&Path>,
    ) {
        for item in items {
            let key = item.name.trim().to_ascii_lowercase();
            let fallback = match key.as_str() {
                "window.active.border" => self.active.border.primary_color(),
                "window.inactive.border" => self.inactive.border.primary_color(),
                "dockapp.border" => self.dockapp.border.primary_color(),
                _ => continue,
            };
            let Some(style) = build_border_style(item, base_dir, fallback) else {
                continue;
            };
            match key.as_str() {
                "window.active.border" => {
                    self.active.border = style;
                    self.set_keys.insert(key);
                }
                "window.inactive.border" => {
                    self.inactive.border = style;
                    self.set_keys.insert(key);
                }
                "dockapp.border" => {
                    self.dockapp.border = style;
                    self.dockapp_set.border = true;
                    self.set_keys.insert(key);
                }
                _ => {}
            }
        }
        self.finish_osd();
        self.finish_dockapp();
    }

    fn refresh_titlebar_height(&mut self) {
        let pad = self.titlebar_padding_height.saturating_mul(2);
        self.titlebar_height = self.window_button_height.saturating_add(pad).max(18);
    }

    fn apply_line(&mut self, k: &str, v: &str, base_dir: Option<&Path>) {
        if self.apply_entry(k, v, base_dir) {
            self.set_keys.insert(k.to_string());
        }
        for target in openbox_aliases(k) {
            if self.set_keys.contains(*target) {
                continue;
            }
            if self.apply_entry(target, v, base_dir) {
                self.set_keys.insert((*target).to_string());
            }
        }
    }

    fn apply_entry(&mut self, k: &str, v: &str, base_dir: Option<&Path>) -> bool {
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
            "window.active.border" => {
                let fallback = self.active.border.primary_color();
                if let Some(b) = BorderStyle::parse_themerc(v, base_dir, fallback) {
                    self.active.border = b;
                }
            }
            "window.inactive.border" => {
                let fallback = self.inactive.border.primary_color();
                if let Some(b) = BorderStyle::parse_themerc(v, base_dir, fallback) {
                    self.inactive.border = b;
                }
            }
            "dockapp.border" => {
                let fallback = self.dockapp.border.primary_color();
                if let Some(b) = BorderStyle::parse_themerc(v, base_dir, fallback) {
                    self.dockapp.border = b;
                    self.dockapp_set.border = true;
                }
            }
            "dockapp.border.width" => {
                if let Some(n) = parse_i() {
                    self.dockapp.border_width = n.max(0);
                    self.dockapp_set.border_width = true;
                }
            }
            "dockapp.bg.color" => {
                if let Some(c) = parse_c() {
                    self.dockapp.bg_color = c;
                    self.dockapp_set.bg = true;
                }
            }
            "dockapp.font.color" | "dockapp.label.text.color" => {
                if let Some(c) = parse_c() {
                    self.dockapp.font_color = c;
                    self.dockapp_set.font_color = true;
                }
            }
            "dockapp.font.name" | "dockapp.font" => {
                if !v.is_empty() {
                    self.dockapp.font_name = Some(v.to_string());
                    self.dockapp_set.font_name = true;
                }
            }
            "dockapp.font.size" => {
                if let Ok(sz) = v.parse::<f32>() {
                    if sz.is_finite() {
                        self.dockapp.font_size = Some(sz.clamp(6.0, 128.0));
                        self.dockapp_set.font_size = true;
                    }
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
    /// Fill dockapp defaults from the Openbox-3 / window theme when not overridden.
    fn finish_dockapp(&mut self) {
        if !self.dockapp_set.border {
            self.dockapp.border = self.active.border.clone();
        }
        if !self.dockapp_set.border_width {
            self.dockapp.border_width = self.border_width;
        }
        if !self.dockapp_set.bg {
            self.dockapp.bg_color = self.active.title_bg.color;
        }
        if !self.dockapp_set.font_color {
            self.dockapp.font_color = self.active.label_text_color;
        }
    }
}

fn build_border_style(
    item: &ThemeBorderOverwrite,
    base_dir: Option<&Path>,
    fallback: Rgba,
) -> Option<BorderStyle> {
    let inferred_kind = item
        .kind
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if item.texture.is_some() {
                "texture".to_string()
            } else if item.color_up.is_some()
                || item.color_down.is_some()
                || item.color_left.is_some()
                || item.color_right.is_some()
            {
                "sidecolor".to_string()
            } else {
                "color".to_string()
            }
        });

    match inferred_kind.as_str() {
        "color" => {
            let raw = item.color.as_deref()?;
            Rgba::parse(raw).map(BorderStyle::Color)
        }
        "texture" => {
            // `color` attribute is intentionally ignored for type="texture".
            let spec = item.texture.as_deref()?;
            match BorderTexture::load(spec, base_dir) {
                Some(texture) => Some(BorderStyle::Texture {
                    texture,
                    fallback,
                }),
                None => {
                    warn!("Skipping invalid border texture for '{}'", item.name);
                    None
                }
            }
        }
        "sidecolor" => {
            let base = item.color.as_deref().and_then(Rgba::parse).unwrap_or(fallback);
            let up = item.color_up.as_deref().and_then(Rgba::parse).unwrap_or(base);
            let down = item.color_down.as_deref().and_then(Rgba::parse).unwrap_or(base);
            let left = item.color_left.as_deref().and_then(Rgba::parse).unwrap_or(base);
            let right = item.color_right.as_deref().and_then(Rgba::parse).unwrap_or(base);
            Some(BorderStyle::SideColor {
                up,
                down,
                left,
                right,
            })
        }
        other => {
            warn!("Unknown border type '{}' for '{}'", other, item.name);
            None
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
        assert_eq!(theme.active.border, BorderStyle::Color(Rgba::rgb(0, 0, 0)));
        assert_eq!(theme.inactive.border, BorderStyle::Color(Rgba::rgb(0, 0, 0)));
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
        assert_eq!(theme.active.border, BorderStyle::Color(Rgba::rgb(0, 0, 0)));
    }

    #[test]
    fn overwrite_sets_a_canonical_name() {
        let mut theme = Theme::default();
        theme.apply_str("border.color: #000000\n");
        theme.apply_overwrite(&[("osd.border.color".to_string(), "#4b4c65".to_string())]);
        assert_eq!(theme.osd_border_color, Rgba::rgb(0x4b, 0x4c, 0x65));
        assert_eq!(theme.active.border, BorderStyle::Color(Rgba::rgb(0, 0, 0)));
    }

    #[test]
    fn legacy_border_color_keys_are_ignored_in_overwrite_and_dockapp_inherits_theme() {
        let mut theme = Theme::default();
        theme.apply_str(
            "border.width: 3\n\
             window.active.title.bg.color: #123456\n\
             window.active.label.text.color: #fedcba\n\
             window.active.border: #336699\n",
        );
        assert_eq!(theme.dockapp.border_width, 3);
        assert_eq!(theme.dockapp.bg_color, Rgba::rgb(0x12, 0x34, 0x56));
        assert_eq!(theme.dockapp.font_color, Rgba::rgb(0xfe, 0xdc, 0xba));
        assert_eq!(theme.dockapp.border, BorderStyle::Color(Rgba::rgb(0x33, 0x66, 0x99)));

        // Legacy canonical name is ignored in <overwrite>
        theme.apply_overwrite(&[("window.active.border.color".to_string(), "#ff0000".to_string())]);
        assert_eq!(theme.active.border, BorderStyle::Color(Rgba::rgb(0x33, 0x66, 0x99)));

        // Explicit dockapp override wins
        theme.apply_overwrite(&[
            ("dockapp.bg.color".to_string(), "#111111".to_string()),
            ("dockapp.font.color".to_string(), "#eeeeee".to_string()),
            ("dockapp.font.name".to_string(), "DejaVu Sans Mono".to_string()),
            ("dockapp.font.size".to_string(), "11".to_string()),
            ("dockapp.border.width".to_string(), "2".to_string()),
        ]);
        assert_eq!(theme.dockapp.bg_color, Rgba::rgb(0x11, 0x11, 0x11));
        assert_eq!(theme.dockapp.font_color, Rgba::rgb(0xee, 0xee, 0xee));
        assert_eq!(theme.dockapp.font_name.as_deref(), Some("DejaVu Sans Mono"));
        assert_eq!(theme.dockapp.font_size, Some(11.0));
        assert_eq!(theme.dockapp.border_width, 2);
    }

    #[test]
    fn border_overwrite_supports_color_sidecolor_and_texture_ignoring_color() {
        let mut theme = Theme::default();
        theme.apply_border_overwrites(
            &[ThemeBorderOverwrite {
                name: "window.active.border".to_string(),
                kind: Some("sidecolor".to_string()),
                color: None,
                texture: None,
                color_up: Some("#ff0000".to_string()),
                color_down: Some("#00ff00".to_string()),
                color_left: Some("#0000ff".to_string()),
                color_right: Some("yellow".to_string()),
            }],
            None,
        );
        assert_eq!(
            theme.active.border,
            BorderStyle::SideColor {
                up: Rgba::rgb(255, 0, 0),
                down: Rgba::rgb(0, 255, 0),
                left: Rgba::rgb(0, 0, 255),
                right: Rgba::rgb(255, 255, 0),
            }
        );

        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[10, 20, 30, 255]).unwrap();
        }
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut b64 = String::new();
        for c in png_bytes.chunks(3) {
            let b0 = c[0] as u32;
            let b1 = if c.len() > 1 {
                c[1] as u32
            } else {
                0
            };
            let b2 = if c.len() > 2 {
                c[2] as u32
            } else {
                0
            };
            let n = (b0 << 16) | (b1 << 8) | b2;
            b64.push(T[((n >> 18) & 63) as usize] as char);
            b64.push(T[((n >> 12) & 63) as usize] as char);
            b64.push(if c.len() > 1 {
                T[((n >> 6) & 63) as usize] as char
            } else {
                '='
            });
            b64.push(if c.len() > 2 {
                T[(n & 63) as usize] as char
            } else {
                '='
            });
        }

        theme.apply_border_overwrites(
            &[ThemeBorderOverwrite {
                name: "window.inactive.border".to_string(),
                kind: Some("texture".to_string()),
                color: Some("#ff00ff".to_string()),
                texture: Some(format!("data:image/png;base64,{b64}")),
                color_up: None,
                color_down: None,
                color_left: None,
                color_right: None,
            }],
            None,
        );
        match &theme.inactive.border {
            BorderStyle::Texture {
                texture,
                fallback,
            } => {
                assert_eq!((texture.width, texture.height), (1, 1));
                assert_eq!(texture.pixel(0, 0), [10, 20, 30, 255]);
                assert_ne!(*fallback, Rgba::rgb(255, 0, 255));
            }
            other => panic!("expected texture border, got {other:?}"),
        }
    }
}

/// Openbox-3 keys that fill a Gefach style object when that object was not set by its own name.
fn openbox_aliases(key: &str) -> &'static [&'static str] {
    match key {
        "borderwidth" => &["border.width", "osd.border.width", "dockapp.border.width"],
        "border.width" => &["osd.border.width", "dockapp.border.width"],
        "border.color" => &[
            "window.active.border",
            "window.inactive.border",
            "osd.border.color",
            "menu.border.color",
            "dockapp.border",
        ],
        "window.active.border.color" => {
            &["window.active.border", "osd.border.color", "dockapp.border"]
        }
        "window.inactive.border.color" => &["window.inactive.border"],
        "window.active.border" => &["osd.border.color", "dockapp.border"],
        "window.active.title.bg.color" => &["osd.bg.color", "dockapp.bg.color"],
        "window.active.label.text.color" => &["osd.label.text.color", "dockapp.font.color"],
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

#[derive(Debug, Clone, Copy, Default)]
struct DockappStyleSet {
    border: bool,
    border_width: bool,
    bg: bool,
    font_color: bool,
    font_name: bool,
    font_size: bool,
}
