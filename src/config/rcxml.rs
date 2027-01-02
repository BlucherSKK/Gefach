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
//! Pure-Rust Openbox/gefach `rc.xml` parser using `roxmltree`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::types::Transform;
use roxmltree::{Document, Node};
use tracing::{debug, warn};

use crate::actions::Action;
use crate::config::keybind::{Keybind, KeybindTrigger, default_keybinds};
use crate::config::mousebind::{MouseAction, MouseBind, MouseContext, default_mousebinds};
use crate::config::window_rules::WindowRule;
use crate::dockapps::{
    DockBehavior, DockPanelConfig, DockPosition, DockappEntryConfig, DockappsConfig,
    MAX_DOCKAPP_SIZE, MIN_DOCKAPP_SIZE, normalize_dockapp_name,
};
use crate::pzdc_guard::{DEFAULT_RETRY_MS, MAX_RETRY_MS, MIN_RETRY_MS};
use crate::render::burn::{BurnMyWindowTheme, DEFAULT_BURN_DURATION_MS, MAX_BURN_DURATION_MS};
use crate::view::snap::{
    CubicBezier, DEFAULT_SNAP_OVERLAY_ANIMATION_MS, DEFAULT_SNAP_OVERLAY_CURVE,
    MAX_SNAP_OVERLAY_ANIMATION_MS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TearingMode {
    #[default]
    Disabled,
    Enabled,
    Fullscreen,
    FullscreenForced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlacementPolicy {
    #[default]
    Cascade,
    Automatic,
    Center,
    Cursor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResizeIndicatorMode {
    #[default]
    Never,
    Always,
    NonPixel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TilingEventsMode {
    Never,
    Region,
    Edge,
    #[default]
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowSwitcherOrder {
    #[default]
    Focus,
    Age,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowSwitcherOsdStyle {
    #[default]
    Classic,
    Thumbnail,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WindowSwitcherOutputFilter {
    #[default]
    All,
    Cursor,
    Focused,
    Primary,
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TitlebarButton {
    WindowMenu,
    Iconify,
    Maximize,
    Close,
    Shade,
    AllDesktops,
}

impl TitlebarButton {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "icon" | "menu" | "windowmenu" => Some(Self::WindowMenu),
            "iconify" | "minimize" => Some(Self::Iconify),
            "max" | "maximize" => Some(Self::Maximize),
            "close" => Some(Self::Close),
            "shade" => Some(Self::Shade),
            "desk" | "alldesktops" | "omnipresent" => Some(Self::AllDesktops),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarginOverride {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegionConfig {
    pub name: String,
    pub x_percent: f32,
    pub y_percent: f32,
    pub width_percent: f32,
    pub height_percent: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibinputCategory {
    pub name: String,
    pub natural_scroll: Option<bool>,
    pub tap: Option<bool>,
    pub accel_speed: Option<i32>, // milli-units (-1000..1000)
    pub left_handed: Option<bool>,
    pub middle_emulation: Option<bool>,
    pub scroll_method: Option<String>,
    pub accel_profile: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputTransform {
    #[default]
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl OutputTransform {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "normal" | "0" => Some(Self::Normal),
            "90" | "rotate90" | "vertical" => Some(Self::Rotate90),
            "180" | "rotate180" => Some(Self::Rotate180),
            "270" | "rotate270" => Some(Self::Rotate270),
            "flipped" => Some(Self::Flipped),
            "flipped-90" | "flipped90" => Some(Self::Flipped90),
            "flipped-180" | "flipped180" => Some(Self::Flipped180),
            "flipped-270" | "flipped270" => Some(Self::Flipped270),
            _ => None,
        }
    }

    pub fn to_transform(self) -> Transform {
        match self {
            Self::Normal => Transform::Normal,
            Self::Rotate90 => Transform::_90,
            Self::Rotate180 => Transform::_180,
            Self::Rotate270 => Transform::_270,
            Self::Flipped => Transform::Flipped,
            Self::Flipped90 => Transform::Flipped90,
            Self::Flipped180 => Transform::Flipped180,
            Self::Flipped270 => Transform::Flipped270,
        }
    }

    pub fn from_transform(t: Transform) -> Self {
        match t {
            Transform::Normal => Self::Normal,
            Transform::_90 => Self::Rotate90,
            Transform::_180 => Self::Rotate180,
            Transform::_270 => Self::Rotate270,
            Transform::Flipped => Self::Flipped,
            Transform::Flipped90 => Self::Flipped90,
            Transform::Flipped180 => Self::Flipped180,
            Transform::Flipped270 => Self::Flipped270,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Rotate90 => "90",
            Self::Rotate180 => "180",
            Self::Rotate270 => "270",
            Self::Flipped => "flipped",
            Self::Flipped90 => "flipped-90",
            Self::Flipped180 => "flipped-180",
            Self::Flipped270 => "flipped-270",
        }
    }
}

/// Declarative per-output configuration extension (`<outputs><output ... /></outputs>`).
#[derive(Debug, Clone, PartialEq)]
pub struct OutputConfig {
    pub name: String,
    pub mode: Option<(i32, i32, Option<i32>)>, // (width, height, refresh_mhz)
    pub pos: Option<(i32, i32)>,
    pub transform: OutputTransform,
    pub scale: f64,
    pub primary: bool,
    pub enabled: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            mode: None,
            pos: None,
            transform: OutputTransform::Normal,
            scale: 1.0,
            primary: false,
            enabled: true,
        }
    }
}

impl OutputConfig {
    /// Parse `"1280x720@60"`, `"720x480@75.0"`, or `"1280x720"` into `(w, h, Some(mHz))`.
    pub fn parse_mode(s: &str) -> Option<(i32, i32, Option<i32>)> {
        let trimmed = s.trim();
        let (res, refresh) = match trimmed.split_once('@') {
            Some((r, hz_str)) => {
                let hz_clean = hz_str
                    .trim()
                    .trim_end_matches("Hz")
                    .trim_end_matches("hz")
                    .trim_end_matches("fps");
                let hz: f64 = hz_clean.parse().ok()?;
                (r.trim(), Some((hz * 1000.0).round() as i32))
            }
            None => (trimmed, None),
        };
        let (w_str, h_str) = res.split_once('x').or_else(|| res.split_once('X'))?;
        let w: i32 = w_str.trim().parse().ok()?;
        let h: i32 = h_str.trim().parse().ok()?;
        if w <= 0 || h <= 0 {
            return None;
        }
        Some((w, h, refresh))
    }

    /// Parse `"720,0"` into `(720, 0)`.
    pub fn parse_pos(s: &str) -> Option<(i32, i32)> {
        let (x_str, y_str) = s.trim().split_once(',')?;
        let x: i32 = x_str.trim().parse().ok()?;
        let y: i32 = y_str.trim().parse().ok()?;
        Some((x, y))
    }
}

/// Keyboard layout configured declaratively in `rc.xml` (`<keyboard><layouts>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardLayoutConfig {
    pub code: String,
    pub name: String,
    pub short: String,
}

impl KeyboardLayoutConfig {
    pub fn from_code(code: &str) -> Self {
        let trimmed = code.trim().to_ascii_lowercase();
        let (name, short) = match trimmed.as_str() {
            "us" | "en" => ("English (US)".to_string(), "US".to_string()),
            "ru" | "rus" => ("Russian".to_string(), "RU".to_string()),
            "ua" | "uk" => ("Ukrainian".to_string(), "UA".to_string()),
            "de" => ("German".to_string(), "DE".to_string()),
            "fr" => ("French".to_string(), "FR".to_string()),
            "es" => ("Spanish".to_string(), "ES".to_string()),
            "pl" => ("Polish".to_string(), "PL".to_string()),
            "gb" => ("English (UK)".to_string(), "GB".to_string()),
            "by" | "be" => ("Belarusian".to_string(), "BY".to_string()),
            other => {
                let up = other.to_ascii_uppercase();
                (up.clone(), up)
            }
        };
        Self {
            code: if trimmed == "en" {
                "us".to_string()
            } else {
                trimmed
            },
            name,
            short,
        }
    }
}

/// Environment variable declared in `rc.xml` (`<environment><var ... /></environment>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVarConfig {
    pub name: String,
    pub value: String,
    pub append: bool,
}

/// Startup command declared in `rc.xml` (`<autostart><exec ... /></autostart>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutostartEntry {
    pub command: String,
    pub delay_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeBorderOverwrite {
    pub name: String,
    pub kind: Option<String>,
    pub color: Option<String>,
    pub texture: Option<String>,
    pub color_up: Option<String>,
    pub color_down: Option<String>,
    pub color_left: Option<String>,
    pub color_right: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FontConfig {
    pub family: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: "sans".to_string(),
            size: 10.0,
            bold: false,
            italic: false,
        }
    }
}

/// When the `Xwayland` process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum XwaylandMode {
    /// Spawn `Xwayland` during startup and keep the XWM connection open.
    #[default]
    Always,
    /// Bind the X socket now and spawn `Xwayland` when a client connects.
    Lazy,
    /// Do not listen, and do not advertise `xwayland_shell_v1`.
    Off,
}

impl XwaylandMode {
    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "lazy" => Self::Lazy,
            "no" | "false" | "off" | "0" | "disabled" | "never" => Self::Off,
            _ => Self::Always,
        }
    }
}

/// How window titlebars are handled.
///
/// `None` draws nothing and still tells the client to use server decorations,
/// so GTK/Firefox do not paint their own header either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecorationMode {
    #[default]
    Server,
    Client,
    None,
}

impl DecorationMode {
    pub fn draw_ssd(self) -> bool {
        matches!(self, Self::Server)
    }

    pub fn from_config(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "client" => Self::Client,
            "no" | "none" | "false" | "off" | "0" => Self::None,
            _ => Self::Server,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RcXml {
    // core
    pub decoration: DecorationMode,
    pub hide_maximized_titlebar: bool,
    pub gap: i32,
    /// `<adaptiveSync value="yes">`. Off unless the value is a boolean yes.
    pub adaptive_sync: bool,
    /// `<adaptiveSync notify="yes">`. Default `no`: no D-Bus notice when VRR changes.
    pub adaptive_sync_notify: bool,
    pub allow_tearing: TearingMode,
    pub auto_enable_outputs: bool,
    pub reuse_output_mode: bool,
    pub primary_selection: bool,
    /// `yes` keeps `Xwayland` running, `lazy` starts it on the first X client, `no` disables it.
    pub xwayland: XwaylandMode,
    /// `yes` paints only the frame of the window currently dragged with the pointer.
    pub disable_floating_render: bool,
    /// `<language>` / `<lang>` / `<locale>`. `None` means dockapps follow `LANG`.
    pub language: Option<String>,

    // placement
    pub placement_policy: PlacementPolicy,
    pub cascade_offset_x: i32,
    pub cascade_offset_y: i32,

    // focus
    pub focus_follow_mouse: bool,
    pub focus_follow_mouse_requires_movement: bool,
    pub raise_on_focus: bool,
    pub raise_on_focus_delay_ms: u32,

    // theme
    pub theme_name: Option<String>,
    pub icon_theme_name: Option<String>,
    pub fallback_app_icon: String,
    /// `<theme><overwrite><item name="...">value</item>` pairs. Applied after the themerc.
    pub theme_overwrite: Vec<(String, String)>,
    /// `<theme><overwrite><item name="..." type="color|texture|sidecolor" ... />` entries.
    pub theme_border_overwrites: Vec<ThemeBorderOverwrite>,
    pub corner_radius: i32,
    pub show_title: bool,
    pub keep_border: bool,
    pub drop_shadows: bool,
    pub drop_shadows_on_tiled: bool,
    pub title_buttons_left: Vec<TitlebarButton>,
    pub title_buttons_right: Vec<TitlebarButton>,
    pub font_active_window: FontConfig,
    pub font_inactive_window: FontConfig,
    pub font_menu_header: FontConfig,
    pub font_menu_item: FontConfig,
    pub font_osd: FontConfig,
    pub font_dockapp: Option<FontConfig>,

    // keyboard & mouse
    pub keyboard_layouts: Vec<KeyboardLayoutConfig>,
    pub layout_socket: Option<PathBuf>,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub numlock_enable: Option<bool>,
    pub doubleclick_time_ms: u64,
    pub hide_cursor: bool,
    pub hide_cursor_delay_ms: u64,
    pub keybinds: Vec<Keybind>,
    pub mousebinds: Vec<MouseBind>,

    // resistance & resize
    pub screen_edge_strength: i32,
    pub window_edge_strength: i32,
    pub unsnap_threshold: i32,
    pub unmaximize_threshold: i32,
    pub resize_indicator: ResizeIndicatorMode,
    pub resize_draw_contents: bool,
    pub resize_corner_range: Option<i32>,
    pub resize_minimum_area: i32,

    // snapping
    pub snap_range_inner: i32,
    pub snap_range_outer: i32,
    pub snap_corner_range: i32,
    pub snap_overlay_enabled: bool,
    pub snap_overlay_on_top: bool,
    pub snap_overlay_animation_enabled: bool,
    pub snap_overlay_animation_duration_ms: u64,
    pub snap_overlay_animation_curve: CubicBezier,
    pub snap_top_maximize: bool,
    pub snap_tiling_events_mode: TilingEventsMode,

    // desktops
    pub workspace_popup_time_ms: u64,
    pub workspace_prefix: String,
    pub workspace_initial: Option<String>,
    pub workspace_names: Vec<String>,

    // margins & regions
    pub margins: Vec<MarginOverride>,
    pub regions: Vec<RegionConfig>,
    pub regions_drop_indicator: bool,

    // window switcher
    pub switcher_preview: bool,
    pub switcher_outlines: bool,
    pub switcher_unshade: bool,
    pub switcher_order: WindowSwitcherOrder,
    pub switcher_osd_show: bool,
    pub switcher_osd_style: WindowSwitcherOsdStyle,
    pub switcher_output_filter: WindowSwitcherOutputFilter,
    /// Pixel size of the window-switcher OSD. `None` keeps `font_osd` plus the usual two pixels.
    pub switcher_osd_font_size: Option<f32>,

    // libinput & window rules
    pub libinput_categories: Vec<LibinputCategory>,
    pub window_rules: Vec<WindowRule>,

    // outputs (extension)
    pub outputs: Vec<OutputConfig>,

    // environment & autostart (inline in rc.xml)
    pub environment: Vec<EnvVarConfig>,
    pub autostart: Vec<AutostartEntry>,

    // burn-my-window
    pub burn_my_window_enable_on_open: bool,
    pub burn_my_window_enable_on_close: bool,
    pub burn_my_window_theme: BurnMyWindowTheme,
    pub burn_my_window_duration_ms: u64,

    // dockapps
    pub dockapps: DockappsConfig,

    // PZDCguard degradation
    pub pzdc_guard_graceful_degradation: bool,
    pub pzdc_guard_retry_ms: u64,
}

impl Default for RcXml {
    fn default() -> Self {
        Self {
            decoration: DecorationMode::Server,
            hide_maximized_titlebar: false,
            gap: 0,
            adaptive_sync: false,
            adaptive_sync_notify: false,
            allow_tearing: TearingMode::Disabled,
            auto_enable_outputs: true,
            reuse_output_mode: false,
            primary_selection: true,
            xwayland: XwaylandMode::Always,
            disable_floating_render: false,
            language: None,

            placement_policy: PlacementPolicy::Cascade,
            cascade_offset_x: 40,
            cascade_offset_y: 30,

            focus_follow_mouse: false,
            focus_follow_mouse_requires_movement: true,
            raise_on_focus: false,
            raise_on_focus_delay_ms: 0,

            theme_name: None,
            icon_theme_name: None,
            fallback_app_icon: "gefach".to_string(),
            theme_overwrite: Vec::new(),
            theme_border_overwrites: Vec::new(),
            corner_radius: 8,
            show_title: true,
            keep_border: true,
            drop_shadows: false,
            drop_shadows_on_tiled: false,
            title_buttons_left: vec![TitlebarButton::WindowMenu],
            title_buttons_right: vec![
                TitlebarButton::Iconify,
                TitlebarButton::Maximize,
                TitlebarButton::Close,
            ],
            font_active_window: FontConfig::default(),
            font_inactive_window: FontConfig::default(),
            font_menu_header: FontConfig::default(),
            font_menu_item: FontConfig::default(),
            font_osd: FontConfig::default(),
            font_dockapp: None,

            keyboard_layouts: vec![
                KeyboardLayoutConfig::from_code("us"),
                KeyboardLayoutConfig::from_code("ru"),
            ],
            layout_socket: None,
            repeat_rate: 25,
            repeat_delay: 600,
            numlock_enable: None,
            doubleclick_time_ms: 500,
            hide_cursor: false,
            hide_cursor_delay_ms: 5000,
            keybinds: default_keybinds(),
            mousebinds: default_mousebinds(),

            screen_edge_strength: 20,
            window_edge_strength: 20,
            unsnap_threshold: 20,
            unmaximize_threshold: 150,
            resize_indicator: ResizeIndicatorMode::Never,
            resize_draw_contents: true,
            resize_corner_range: None,
            resize_minimum_area: 8,

            snap_range_inner: 10,
            snap_range_outer: 10,
            snap_corner_range: 50,
            snap_overlay_enabled: true,
            snap_overlay_on_top: true,
            snap_overlay_animation_enabled: true,
            snap_overlay_animation_duration_ms: DEFAULT_SNAP_OVERLAY_ANIMATION_MS,
            snap_overlay_animation_curve: DEFAULT_SNAP_OVERLAY_CURVE,
            snap_top_maximize: true,
            snap_tiling_events_mode: TilingEventsMode::Always,

            workspace_popup_time_ms: 1000,
            workspace_prefix: "Workspace".to_string(),
            workspace_initial: None,
            workspace_names: vec!["Default".to_string()],

            margins: Vec::new(),
            regions: Vec::new(),
            regions_drop_indicator: false,

            switcher_preview: true,
            switcher_outlines: true,
            switcher_unshade: true,
            switcher_order: WindowSwitcherOrder::Focus,
            switcher_osd_show: true,
            switcher_osd_style: WindowSwitcherOsdStyle::Classic,
            switcher_output_filter: WindowSwitcherOutputFilter::All,
            switcher_osd_font_size: None,

            libinput_categories: Vec::new(),
            window_rules: Vec::new(),
            outputs: Vec::new(),
            environment: Vec::new(),
            autostart: Vec::new(),

            burn_my_window_enable_on_open: false,
            burn_my_window_enable_on_close: false,
            burn_my_window_theme: BurnMyWindowTheme::Fire,
            burn_my_window_duration_ms: DEFAULT_BURN_DURATION_MS,

            dockapps: DockappsConfig::default(),

            pzdc_guard_graceful_degradation: true,
            pzdc_guard_retry_ms: DEFAULT_RETRY_MS,
        }
    }
}

impl RcXml {
    /// Pixel size of the window-switcher OSD text and of the icon tied to that text.
    pub fn switcher_osd_font_px(&self) -> f32 {
        self.switcher_osd_font_size.unwrap_or(self.font_osd.size + 2.0).max(6.0)
    }

    /// Load and parse `rc.xml` from disk, returning defaults if missing or invalid.
    pub fn load_from_path(path: &Path) -> Self {
        let mut rc = Self::default();
        if let Ok(content) = fs::read_to_string(path) {
            debug!("Parsing rc.xml from {}", path.display());
            if let Err(err) = rc.merge_xml(&content) {
                warn!("Failed to parse {}: {}", path.display(), err);
            }
        }
        rc
    }

    /// Merge an XML string into this `RcXml` configuration.
    pub fn merge_xml(&mut self, xml: &str) -> Result<(), String> {
        let doc = Document::parse(xml).map_err(|e| format!("XML parse error: {e}"))?;
        let root = doc.root_element();
        for child in root.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "core" => self.parse_core(child),
                "placement" => self.parse_placement(child),
                "focus" => self.parse_focus(child),
                "theme" => self.parse_theme(child),
                "resistance" => self.parse_resistance(child),
                "resize" => self.parse_resize(child),
                "snapping" => self.parse_snapping(child),
                "desktops" => self.parse_desktops(child),
                "margin" => self.parse_margin(child),
                "regions" => self.parse_regions(child),
                "windowSwitcher" => self.parse_window_switcher(child),
                "keyboard" => self.parse_keyboard(child),
                "mouse" => self.parse_mouse(child),
                "libinput" => self.parse_libinput(child),
                "windowRules" => self.parse_window_rules(child),
                "outputs" => self.parse_outputs(child),
                "environment" => self.parse_environment(child),
                "autostart" => self.parse_autostart(child),
                "burnMyWindow" | "burnMyWindows" | "burn-my-window" | "burn-my-windows" => {
                    self.parse_burn_my_window(child)
                }
                "dockapps" | "dockApps" | "dock-apps" => self.parse_dockapps(child),
                "PZDCguard" | "pzdcGuard" | "pzdcguard" | "PZDCGUARD" | "pzdc-guard" => {
                    self.parse_pzdc_guard(child)
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn output_config_for(&self, name: &str) -> Option<&OutputConfig> {
        self.outputs.iter().find(|o| o.name.eq_ignore_ascii_case(name))
    }

    fn parse_core(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "decoration" => {
                    self.decoration = DecorationMode::from_config(text);
                }
                "gap" => {
                    if let Ok(v) = text.parse() {
                        self.gap = v;
                    }
                }
                "adaptiveSync" => {
                    // `value` wins over element text. Text `yes` is `<adaptiveSync value="yes"/>`.
                    let raw = c.attribute("value").unwrap_or(text);
                    self.adaptive_sync = parse_bool(raw, false);
                    self.adaptive_sync_notify =
                        c.attribute("notify").is_some_and(|notify| parse_bool(notify, false));
                }
                "allowTearing" => {
                    self.allow_tearing = match text.to_ascii_lowercase().as_str() {
                        "yes" | "true" | "on" | "1" => TearingMode::Enabled,
                        "fullscreen" => TearingMode::Fullscreen,
                        "fullscreenforced" => TearingMode::FullscreenForced,
                        _ => TearingMode::Disabled,
                    };
                }
                "autoEnableOutputs" => self.auto_enable_outputs = parse_bool(text, true),
                "reuseOutputMode" => self.reuse_output_mode = parse_bool(text, false),
                "primarySelection" => self.primary_selection = parse_bool(text, true),
                "xwayland" => self.xwayland = XwaylandMode::parse(text),
                "disableFloatingRender" => {
                    self.disable_floating_render = parse_bool(text, false);
                }
                "language" | "lang" | "locale" => {
                    let value = c.attribute("value").unwrap_or(text).trim();
                    self.language = (!value.is_empty()).then(|| value.to_string());
                }
                _ => {}
            }
        }
    }

    fn parse_placement(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "policy" => {
                    self.placement_policy = match text.to_ascii_lowercase().as_str() {
                        "automatic" => PlacementPolicy::Automatic,
                        "center" => PlacementPolicy::Center,
                        "cursor" => PlacementPolicy::Cursor,
                        _ => PlacementPolicy::Cascade,
                    };
                }
                "cascadeOffset" => {
                    if let Some(x) = c.attribute("x").and_then(|s| s.parse().ok()) {
                        self.cascade_offset_x = x;
                    }
                    if let Some(y) = c.attribute("y").and_then(|s| s.parse().ok()) {
                        self.cascade_offset_y = y;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_focus(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "followMouse" => self.focus_follow_mouse = parse_bool(text, false),
                "followMouseRequiresMovement" => {
                    self.focus_follow_mouse_requires_movement = parse_bool(text, true);
                }
                "raiseOnFocus" => self.raise_on_focus = parse_bool(text, false),
                "raiseOnFocusDelay" => {
                    if let Ok(v) = text.parse::<i32>() {
                        self.raise_on_focus_delay_ms = v.max(0) as u32;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_theme(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "name" if !text.is_empty() => self.theme_name = Some(text.to_string()),
                "icon" if !text.is_empty() => self.icon_theme_name = Some(text.to_string()),
                "fallbackAppIcon" if !text.is_empty() => {
                    self.fallback_app_icon = text.to_string();
                }
                "overwrite" => {
                    for item in c.children().filter(|n| n.is_element()) {
                        if !item.tag_name().name().eq_ignore_ascii_case("item") {
                            continue;
                        }
                        let name = item.attribute("name").unwrap_or("").trim();
                        if name.is_empty() {
                            continue;
                        }
                        let attr_ci = |wanted: &[&str]| -> Option<String> {
                            item.attributes()
                                .find(|a| {
                                    let n = a.name().to_ascii_lowercase();
                                    wanted.iter().any(|w| n == *w)
                                })
                                .map(|a| a.value().trim().to_string())
                                .filter(|s| !s.is_empty())
                        };
                        let kind = attr_ci(&["type"]);
                        let texture = attr_ci(&["texture"]);
                        let color_attr = attr_ci(&["color"]);
                        let color_up = attr_ci(&["color-up", "color-top"]);
                        let color_down = attr_ci(&["color-down", "color-dowm", "color-bottom"]);
                        let color_left = attr_ci(&["color-left"]);
                        let color_right = attr_ci(&["color-right"]);
                        let is_border_spec = kind.is_some()
                            || texture.is_some()
                            || color_attr.is_some()
                            || color_up.is_some()
                            || color_down.is_some()
                            || color_left.is_some()
                            || color_right.is_some();
                        if is_border_spec {
                            let is_tex =
                                kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("texture"));
                            let fallback_val = item
                                .attribute("value")
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .or_else(|| {
                                    let t = item.text().unwrap_or("").trim();
                                    (!t.is_empty()).then_some(t)
                                })
                                .map(str::to_string);
                            // `color` is intentionally skipped when type="texture".
                            let color = if is_tex {
                                None
                            } else {
                                color_attr.or(fallback_val)
                            };
                            self.theme_border_overwrites.push(ThemeBorderOverwrite {
                                name: name.to_string(),
                                kind,
                                color,
                                texture,
                                color_up,
                                color_down,
                                color_left,
                                color_right,
                            });
                            continue;
                        }
                        let value = item
                            .attribute("value")
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| item.text().unwrap_or("").trim());
                        if value.is_empty() {
                            continue;
                        }
                        self.theme_overwrite.push((name.to_string(), value.to_string()));
                    }
                }
                "cornerRadius" => {
                    if let Ok(v) = text.parse::<i32>() {
                        self.corner_radius = v.max(0);
                    }
                }
                "keepBorder" => self.keep_border = parse_bool(text, true),
                "maximizedDecoration" => {
                    self.hide_maximized_titlebar = text.eq_ignore_ascii_case("none");
                }
                "dropShadows" => self.drop_shadows = parse_bool(text, false),
                "dropShadowsOnTiled" => self.drop_shadows_on_tiled = parse_bool(text, false),
                "titlebar" => {
                    for tc in c.children().filter(|n| n.is_element()) {
                        let ttext = tc.text().unwrap_or("").trim();
                        match tc.tag_name().name() {
                            "showTitle" => self.show_title = parse_bool(ttext, true),
                            "layout" => {
                                let (left, right) = parse_titlebar_layout(ttext);
                                self.title_buttons_left = left;
                                self.title_buttons_right = right;
                            }
                            _ => {}
                        }
                    }
                }
                "font" => {
                    let place = c.attribute("place").unwrap_or("");
                    let mut fc = FontConfig::default();
                    if let Some(n) = c.attribute("name") {
                        fc.family = n.to_string();
                    }
                    if let Some(s) = c.attribute("size").and_then(|s| s.parse().ok()) {
                        fc.size = s;
                    }
                    for fc_node in c.children().filter(|n| n.is_element()) {
                        let ft = fc_node.text().unwrap_or("").trim();
                        match fc_node.tag_name().name() {
                            "name" if !ft.is_empty() => fc.family = ft.to_string(),
                            "size" => {
                                if let Ok(s) = ft.parse::<f32>() {
                                    fc.size = s.max(6.0);
                                }
                            }
                            "weight" => fc.bold = ft.eq_ignore_ascii_case("bold"),
                            "slant" => fc.italic = ft.eq_ignore_ascii_case("italic"),
                            _ => {}
                        }
                    }
                    match place.to_ascii_lowercase().as_str() {
                        "activewindow" => self.font_active_window = fc,
                        "inactivewindow" => self.font_inactive_window = fc,
                        "menuheader" => self.font_menu_header = fc,
                        "menuitem" => self.font_menu_item = fc,
                        "onscreendisplay" | "osd" => self.font_osd = fc,
                        "dockapp" | "dockapps" => self.font_dockapp = Some(fc),
                        "" => {
                            self.font_active_window = fc.clone();
                            self.font_inactive_window = fc.clone();
                            self.font_menu_header = fc.clone();
                            self.font_menu_item = fc.clone();
                            self.font_osd = fc;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_resistance(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "screenEdgeStrength" => {
                    if let Ok(v) = text.parse() {
                        self.screen_edge_strength = v;
                    }
                }
                "windowEdgeStrength" => {
                    if let Ok(v) = text.parse() {
                        self.window_edge_strength = v;
                    }
                }
                "unSnapThreshold" => {
                    if let Ok(v) = text.parse() {
                        self.unsnap_threshold = v;
                    }
                }
                "unMaximizeThreshold" => {
                    if let Ok(v) = text.parse() {
                        self.unmaximize_threshold = v;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_resize(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "popupShow" => {
                    self.resize_indicator = match text.to_ascii_lowercase().as_str() {
                        "always" => ResizeIndicatorMode::Always,
                        "nonpixel" => ResizeIndicatorMode::NonPixel,
                        _ => ResizeIndicatorMode::Never,
                    };
                }
                "drawContents" => self.resize_draw_contents = parse_bool(text, true),
                "cornerRange" => {
                    if let Ok(v) = text.parse() {
                        self.resize_corner_range = Some(v);
                    }
                }
                "minimumArea" => {
                    if let Ok(v) = text.parse::<i32>() {
                        self.resize_minimum_area = v.max(0);
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_snapping(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "range" => {
                    if let Some(inner) = c.attribute("inner").and_then(|s| s.parse().ok()) {
                        self.snap_range_inner = inner;
                    }
                    if let Some(outer) = c.attribute("outer").and_then(|s| s.parse().ok()) {
                        self.snap_range_outer = outer;
                    }
                    if c.attribute("inner").is_none() && c.attribute("outer").is_none() {
                        if let Ok(v) = text.parse() {
                            self.snap_range_inner = v;
                            self.snap_range_outer = v;
                        }
                    }
                }
                "cornerRange" => {
                    if let Ok(v) = text.parse() {
                        self.snap_corner_range = v;
                    }
                }
                "overlay" => {
                    if let Some(en) = c.attribute("enabled") {
                        self.snap_overlay_enabled = parse_bool(en, true);
                    }
                    for oc in c.children().filter(|n| n.is_element()) {
                        match oc.tag_name().name() {
                            "placement" => {
                                self.snap_overlay_on_top =
                                    !oc.text().unwrap_or("").trim().eq_ignore_ascii_case("below");
                            }
                            "animation" => self.parse_snap_animation(oc),
                            _ => {}
                        }
                    }
                }
                "animation" => self.parse_snap_animation(c),
                "topMaximize" => self.snap_top_maximize = parse_bool(text, true),
                "notifyClient" => {
                    self.snap_tiling_events_mode = match text.to_ascii_lowercase().as_str() {
                        "never" => TilingEventsMode::Never,
                        "region" => TilingEventsMode::Region,
                        "edge" => TilingEventsMode::Edge,
                        _ => TilingEventsMode::Always,
                    };
                }
                _ => {}
            }
        }
    }

    fn parse_snap_animation(&mut self, node: Node) {
        let mut saw_attr = false;
        if let Some(en) = node.attribute("enabled") {
            self.snap_overlay_animation_enabled = parse_bool(en, true);
            saw_attr = true;
        }
        if let Some(dur) = node.attribute("duration") {
            if let Ok(ms) = dur.trim().parse::<u64>() {
                self.snap_overlay_animation_duration_ms = ms.min(MAX_SNAP_OVERLAY_ANIMATION_MS);
            }
            saw_attr = true;
        }
        if let Some(curve) = node.attribute("curve") {
            if let Some(parsed) = CubicBezier::parse(curve) {
                self.snap_overlay_animation_curve = parsed;
            }
            saw_attr = true;
        }
        let has_children = node.children().any(|n| n.is_element());
        if !has_children && !saw_attr {
            let text = node.text().unwrap_or("").trim();
            if !text.is_empty() {
                self.snap_overlay_animation_enabled = parse_bool(text, true);
            }
            return;
        }
        for ac in node.children().filter(|n| n.is_element()) {
            let ctext = ac.text().unwrap_or("").trim();
            match ac.tag_name().name() {
                "enabled" => {
                    self.snap_overlay_animation_enabled = parse_bool(ctext, true);
                }
                "duration" => {
                    if let Ok(ms) = ctext.parse::<u64>() {
                        self.snap_overlay_animation_duration_ms =
                            ms.min(MAX_SNAP_OVERLAY_ANIMATION_MS);
                    }
                }
                "curve" => {
                    let from_attrs = (
                        ac.attribute("x1").and_then(|s| s.trim().parse::<f64>().ok()),
                        ac.attribute("y1").and_then(|s| s.trim().parse::<f64>().ok()),
                        ac.attribute("x2").and_then(|s| s.trim().parse::<f64>().ok()),
                        ac.attribute("y2").and_then(|s| s.trim().parse::<f64>().ok()),
                    );
                    if let (Some(x1), Some(y1), Some(x2), Some(y2)) = from_attrs {
                        if x1.is_finite()
                            && y1.is_finite()
                            && x2.is_finite()
                            && y2.is_finite()
                            && (0.0..=1.0).contains(&x1)
                            && (0.0..=1.0).contains(&x2)
                        {
                            self.snap_overlay_animation_curve = CubicBezier::new(x1, y1, x2, y2);
                        }
                    } else if let Some(parsed) = CubicBezier::parse(ctext) {
                        self.snap_overlay_animation_curve = parsed;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_desktops(&mut self, node: Node) {
        let mut number: Option<usize> = node.attribute("number").and_then(|s| s.parse().ok());
        if let Some(p) = node.attribute("popupTime").and_then(|s| s.parse().ok()) {
            self.workspace_popup_time_ms = p;
        }
        if let Some(pref) = node.attribute("prefix") {
            self.workspace_prefix = pref.to_string();
        }
        let mut explicit_names = Vec::new();
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "popupTime" => {
                    if let Ok(v) = text.parse() {
                        self.workspace_popup_time_ms = v;
                    }
                }
                "number" => {
                    if let Ok(v) = text.parse::<usize>() {
                        number = Some(v.max(1));
                    }
                }
                "prefix" if !text.is_empty() => self.workspace_prefix = text.to_string(),
                "initial" if !text.is_empty() => self.workspace_initial = Some(text.to_string()),
                "names" => {
                    for n in
                        c.children().filter(|n| n.is_element() && n.tag_name().name() == "name")
                    {
                        let nt = n.text().unwrap_or("").trim();
                        if !nt.is_empty() {
                            explicit_names.push(nt.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        if !explicit_names.is_empty() {
            self.workspace_names = explicit_names;
        } else if let Some(count) = number {
            // `number` is a single integer, so a fuzzed or typo'd value can ask
            // for 2^64 names. `collect` then panics on capacity overflow.
            let count = count.clamp(1, MAX_WORKSPACES);
            self.workspace_names =
                (1..=count).map(|i| format!("{} {}", self.workspace_prefix, i)).collect();
        }
    }

    fn parse_margin(&mut self, node: Node) {
        let m = MarginOverride {
            top: node.attribute("top").and_then(|s| s.parse().ok()).unwrap_or(0),
            bottom: node.attribute("bottom").and_then(|s| s.parse().ok()).unwrap_or(0),
            left: node.attribute("left").and_then(|s| s.parse().ok()).unwrap_or(0),
            right: node.attribute("right").and_then(|s| s.parse().ok()).unwrap_or(0),
            output: node.attribute("output").map(|s| s.to_string()),
        };
        self.margins.push(m);
    }

    fn parse_regions(&mut self, node: Node) {
        if let Some(di) = node.attribute("dropIndicator") {
            self.regions_drop_indicator = parse_bool(di, false);
        }
        for c in node.children().filter(|n| n.is_element() && n.tag_name().name() == "region") {
            let name = c.attribute("name").unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            let parse_pct = |attr: &str| -> Option<f32> {
                c.attribute(attr)?.trim().trim_end_matches('%').parse::<f32>().ok()
            };
            if let (Some(x), Some(y), Some(w), Some(h)) =
                (parse_pct("x"), parse_pct("y"), parse_pct("width"), parse_pct("height"))
            {
                self.regions.push(RegionConfig {
                    name,
                    x_percent: x,
                    y_percent: y,
                    width_percent: w,
                    height_percent: h,
                });
            }
        }
    }

    fn parse_window_switcher(&mut self, node: Node) {
        if let Some(sz) = node.attribute("fontSize").and_then(parse_osd_font_size) {
            self.switcher_osd_font_size = Some(sz);
        }
        if let Some(v) = node.attribute("preview") {
            self.switcher_preview = parse_bool(v, true);
        }
        if let Some(v) = node.attribute("outlines") {
            self.switcher_outlines = parse_bool(v, true);
        }
        if let Some(v) = node.attribute("unshade") {
            self.switcher_unshade = parse_bool(v, true);
        }
        if let Some(v) = node.attribute("order") {
            self.switcher_order = if v.eq_ignore_ascii_case("age") {
                WindowSwitcherOrder::Age
            } else {
                WindowSwitcherOrder::Focus
            };
        }
        if let Some(show) = node.attribute("show") {
            self.switcher_osd_show = parse_bool(show, true);
        }
        if let Some(out) = node.attribute("output") {
            self.switcher_output_filter = parse_switcher_output_filter(out);
        }
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name().to_ascii_lowercase().as_str() {
                "show" if !text.is_empty() => {
                    self.switcher_osd_show = parse_bool(text, true);
                }
                "preview" if !text.is_empty() => {
                    self.switcher_preview = parse_bool(text, true);
                }
                "outlines" if !text.is_empty() => {
                    self.switcher_outlines = parse_bool(text, true);
                }
                "unshade" if !text.is_empty() => {
                    self.switcher_unshade = parse_bool(text, true);
                }
                "order" if !text.is_empty() => {
                    self.switcher_order = if text.eq_ignore_ascii_case("age") {
                        WindowSwitcherOrder::Age
                    } else {
                        WindowSwitcherOrder::Focus
                    };
                }
                "output" if !text.is_empty() => {
                    self.switcher_output_filter = parse_switcher_output_filter(text);
                }
                "fontsize" if !text.is_empty() => {
                    if let Some(sz) = parse_osd_font_size(text) {
                        self.switcher_osd_font_size = Some(sz);
                    }
                }
                "osd" => {
                    if let Some(sz) = c.attribute("fontSize").and_then(parse_osd_font_size) {
                        self.switcher_osd_font_size = Some(sz);
                    }
                    if let Some(show) = c.attribute("show") {
                        self.switcher_osd_show = parse_bool(show, true);
                    }
                    if let Some(style) = c.attribute("style") {
                        self.switcher_osd_style = if style.eq_ignore_ascii_case("thumbnail") {
                            WindowSwitcherOsdStyle::Thumbnail
                        } else {
                            WindowSwitcherOsdStyle::Classic
                        };
                    }
                    if let Some(out) = c.attribute("output") {
                        self.switcher_output_filter = parse_switcher_output_filter(out);
                    }
                    for oc in c.children().filter(|n| n.is_element()) {
                        let otext = oc.text().unwrap_or("").trim();
                        if otext.is_empty() {
                            continue;
                        }
                        match oc.tag_name().name().to_ascii_lowercase().as_str() {
                            "show" => {
                                self.switcher_osd_show = parse_bool(otext, true);
                            }
                            "style" => {
                                self.switcher_osd_style = if otext.eq_ignore_ascii_case("thumbnail")
                                {
                                    WindowSwitcherOsdStyle::Thumbnail
                                } else {
                                    WindowSwitcherOsdStyle::Classic
                                };
                            }
                            "output" => {
                                self.switcher_output_filter = parse_switcher_output_filter(otext);
                            }
                            "fontsize" => {
                                if let Some(sz) = parse_osd_font_size(otext) {
                                    self.switcher_osd_font_size = Some(sz);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_keyboard(&mut self, node: Node) {
        let has_default =
            node.children().any(|n| n.is_element() && n.tag_name().name() == "default");
        if has_default {
            self.keybinds = default_keybinds();
        } else if node.children().any(|n| n.is_element() && n.tag_name().name() == "keybind") {
            // Keep existing defaults unless none are requested? Gefach clears if <default/> absent.
            self.keybinds.clear();
        }

        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "repeatRate" => {
                    if let Ok(v) = text.parse() {
                        self.repeat_rate = v;
                    }
                }
                "repeatDelay" => {
                    if let Ok(v) = text.parse() {
                        self.repeat_delay = v;
                    }
                }
                "layouts" => {
                    let mut parsed = Vec::new();
                    for lc in
                        c.children().filter(|n| n.is_element() && n.tag_name().name() == "layout")
                    {
                        let Some(code) = lc.attribute("code").or_else(|| lc.attribute("name"))
                        else {
                            continue;
                        };
                        let mut cfg = KeyboardLayoutConfig::from_code(code);
                        if let Some(s) = lc.attribute("short") {
                            if !s.trim().is_empty() {
                                cfg.short = s.trim().to_string();
                            }
                        }
                        if let Some(n) = lc.attribute("name") {
                            if lc.attribute("code").is_some() && !n.trim().is_empty() {
                                cfg.name = n.trim().to_string();
                            }
                        }
                        parsed.push(cfg);
                    }
                    if parsed.is_empty() && !text.is_empty() {
                        for code in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            parsed.push(KeyboardLayoutConfig::from_code(code));
                        }
                    }
                    if !parsed.is_empty() {
                        self.keyboard_layouts = parsed;
                    }
                }
                "layoutSocket" => {
                    if !text.is_empty() {
                        self.layout_socket = Some(PathBuf::from(text));
                    }
                }
                "numlock" => self.numlock_enable = Some(parse_bool(text, false)),
                "keybind" => {
                    let Some(key_spec) = c.attribute("key") else {
                        continue;
                    };
                    let Some(trigger) = Keybind::parse_trigger(key_spec) else {
                        warn!("Ignoring invalid keybind spec: {}", key_spec);
                        continue;
                    };
                    let on_release = matches!(trigger, KeybindTrigger::ModifierChord(_))
                        || c.attribute("onRelease").map(|v| parse_bool(v, false)).unwrap_or(false);
                    let allow_when_locked = c
                        .attribute("allowWhenLocked")
                        .map(|v| parse_bool(v, false))
                        .unwrap_or(false);
                    let actions = parse_actions(c);
                    // Remove any prior binding for the exact same trigger.
                    self.keybinds
                        .retain(|kb| !(kb.trigger == trigger && kb.on_release == on_release));
                    // Empty action list or single None removes binding.
                    if actions.is_empty()
                        || (actions.len() == 1 && matches!(actions[0], Action::None))
                    {
                        continue;
                    }
                    let (modifiers, keysym) = match trigger {
                        KeybindTrigger::Keysym {
                            modifiers,
                            keysym,
                        } => (modifiers, keysym),
                        KeybindTrigger::ModifierChord(modifiers) => (
                            modifiers,
                            crate::config::keybind::KeysymSpec {
                                raw: 0,
                            },
                        ),
                    };
                    self.keybinds.push(Keybind {
                        raw_spec: key_spec.to_string(),
                        trigger,
                        modifiers,
                        keysym,
                        on_release,
                        allow_when_locked,
                        actions,
                    });
                }
                _ => {}
            }
        }
    }

    fn parse_mouse(&mut self, node: Node) {
        let has_default =
            node.children().any(|n| n.is_element() && n.tag_name().name() == "default");
        if has_default {
            self.mousebinds = default_mousebinds();
        } else if node.children().any(|n| n.is_element() && n.tag_name().name() == "context") {
            self.mousebinds.clear();
        }

        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name() {
                "doubleClickTime" => {
                    if let Ok(v) = text.parse::<u64>() {
                        self.doubleclick_time_ms = v;
                    }
                }
                "hideCursor" => self.hide_cursor = parse_bool(text, false),
                "hideCursorDelay" => {
                    if let Ok(v) = text.parse::<u64>() {
                        self.hide_cursor_delay_ms = v;
                    }
                }
                "context" => {
                    let Some(ctx_name) = c.attribute("name") else {
                        continue;
                    };
                    let Some(ctx) = MouseContext::from_name(ctx_name) else {
                        continue;
                    };
                    for mb in c
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "mousebind")
                    {
                        let Some(action_name) = mb.attribute("action") else {
                            continue;
                        };
                        let Some(event) = MouseAction::from_name(action_name) else {
                            continue;
                        };
                        let spec = mb.attribute("button").or_else(|| mb.attribute("direction"));
                        let Some(spec) = spec else {
                            continue;
                        };
                        let parsed = if event == MouseAction::Scroll {
                            MouseBind::parse_scroll_spec(spec)
                        } else {
                            MouseBind::parse_button_spec(spec)
                        };
                        let Some((modifiers, button)) = parsed else {
                            continue;
                        };
                        let actions = parse_actions(mb);
                        self.mousebinds.retain(|b| {
                            !(b.context == ctx
                                && b.modifiers.normalized() == modifiers.normalized()
                                && b.button == button
                                && b.action == event)
                        });
                        if actions.is_empty()
                            || (actions.len() == 1 && matches!(actions[0], Action::None))
                        {
                            continue;
                        }
                        self.mousebinds.push(MouseBind {
                            context: ctx,
                            modifiers,
                            button,
                            action: event,
                            actions,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_libinput(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element() && n.tag_name().name() == "device") {
            let mut cat = LibinputCategory {
                name: c.attribute("category").unwrap_or("default").to_string(),
                natural_scroll: None,
                tap: None,
                accel_speed: None,
                left_handed: None,
                middle_emulation: None,
                scroll_method: None,
                accel_profile: None,
            };
            for field in c.children().filter(|n| n.is_element()) {
                let ft = field.text().unwrap_or("").trim();
                match field.tag_name().name() {
                    "naturalScroll" => cat.natural_scroll = Some(parse_bool(ft, false)),
                    "tap" => cat.tap = Some(parse_bool(ft, false)),
                    "leftHanded" => cat.left_handed = Some(parse_bool(ft, false)),
                    "middleEmulation" => cat.middle_emulation = Some(parse_bool(ft, false)),
                    "accelSpeed" => {
                        if let Ok(v) = ft.parse::<f64>() {
                            cat.accel_speed = Some((v.clamp(-1.0, 1.0) * 1000.0).round() as i32);
                        }
                    }
                    "scrollMethod" => cat.scroll_method = Some(ft.to_string()),
                    "accelProfile" => cat.accel_profile = Some(ft.to_string()),
                    _ => {}
                }
            }
            self.libinput_categories.push(cat);
        }
    }

    fn parse_window_rules(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element() && n.tag_name().name() == "windowRule") {
            let mut rule = WindowRule {
                identifier: c.attribute("identifier").map(|s| s.to_string()),
                title: c.attribute("title").map(|s| s.to_string()),
                match_once: c.attribute("matchOnce").map(|v| parse_bool(v, false)).unwrap_or(false),
                server_decoration: c.attribute("serverDecoration").map(|v| parse_bool(v, true)),
                skip_taskbar: c.attribute("skipTaskbar").map(|v| parse_bool(v, false)),
                ignore_configure_request: c
                    .attribute("ignoreConfigureRequest")
                    .map(|v| parse_bool(v, false)),
                fixed_position: c.attribute("fixedPosition").map(|v| parse_bool(v, false)),
                actions: parse_actions(c),
                matched: false,
            };
            if rule.identifier.is_some() || rule.title.is_some() {
                // Keep actions parsed; drop empty rules with no effect.
                if rule.server_decoration.is_some()
                    || rule.skip_taskbar.is_some()
                    || rule.ignore_configure_request.is_some()
                    || rule.fixed_position.is_some()
                    || !rule.actions.is_empty()
                {
                    rule.matched = false;
                    self.window_rules.push(rule);
                }
            }
        }
    }

    fn parse_outputs(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element() && n.tag_name().name() == "output") {
            let Some(name) = c.attribute("name") else {
                continue;
            };
            let mut cfg = OutputConfig {
                name: name.to_string(),
                ..Default::default()
            };
            if let Some(mode_str) = c.attribute("mode") {
                cfg.mode = OutputConfig::parse_mode(mode_str);
            }
            if let Some(pos_str) = c.attribute("pos") {
                cfg.pos = OutputConfig::parse_pos(pos_str);
            }
            if let Some(tr_str) = c.attribute("transform") {
                if let Some(tr) = OutputTransform::parse(tr_str) {
                    cfg.transform = tr;
                }
            }
            if let Some(scale_str) = c.attribute("scale") {
                if let Ok(sc) = scale_str.parse::<f64>() {
                    if sc > 0.1 {
                        cfg.scale = sc;
                    }
                }
            }
            if let Some(p) = c.attribute("primary") {
                cfg.primary = parse_bool(p, false);
            }
            if let Some(e) = c.attribute("enable") {
                cfg.enabled = parse_bool(e, true);
            }
            // Replace any earlier config for same output name.
            self.outputs.retain(|o| !o.name.eq_ignore_ascii_case(name));
            self.outputs.push(cfg);
        }
    }

    fn parse_environment(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            if !matches!(c.tag_name().name(), "var" | "env" | "set") {
                continue;
            }
            let Some(raw_name) = c.attribute("name") else {
                continue;
            };
            let name = raw_name.trim().to_string();
            if name.is_empty() {
                continue;
            }
            let value = c
                .attribute("value")
                .map(|s| s.to_string())
                .unwrap_or_else(|| c.text().unwrap_or("").trim().to_string());
            let append = c.attribute("append").map(|v| parse_bool(v, false)).unwrap_or(false);
            self.environment.push(EnvVarConfig {
                name,
                value,
                append,
            });
        }
    }

    fn parse_autostart(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            if !matches!(c.tag_name().name(), "exec" | "command" | "run" | "item") {
                continue;
            }
            let command = c
                .attribute("command")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| c.text().unwrap_or("").trim().to_string());
            if command.is_empty() {
                continue;
            }
            let delay_ms =
                c.attribute("delay").and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
            self.autostart.push(AutostartEntry {
                command,
                delay_ms,
            });
        }
    }

    fn parse_burn_my_window(&mut self, node: Node) {
        for attr in node.attributes() {
            let val = attr.value();
            match attr.name().to_ascii_lowercase().as_str() {
                "enable-on-open" | "enableonopen" | "enable_on_open" => {
                    self.burn_my_window_enable_on_open = parse_bool(val, false);
                }
                "enable-on-close" | "enableonclose" | "enable_on_close" => {
                    self.burn_my_window_enable_on_close = parse_bool(val, false);
                }
                "theme" => {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        match BurnMyWindowTheme::parse(trimmed) {
                            Some(parsed) => self.burn_my_window_theme = parsed,
                            None => warn!("Unknown burnMyWindow theme: {}", trimmed),
                        }
                    }
                }
                "duration" => {
                    if let Some(ms) = parse_duration_ms(val) {
                        self.burn_my_window_duration_ms = ms.min(MAX_BURN_DURATION_MS);
                    }
                }
                _ => {}
            }
        }
        for c in node.children().filter(|n| n.is_element()) {
            let raw_text = c.text().unwrap_or("").trim();
            let val_attr = c.attribute("value").map(str::trim).filter(|s| !s.is_empty());
            let text = val_attr.unwrap_or(raw_text);
            match c.tag_name().name().to_ascii_lowercase().as_str() {
                "enable-on-open" | "enableonopen" | "enable_on_open" => {
                    self.burn_my_window_enable_on_open = parse_bool(text, false);
                }
                "enable-on-close" | "enableonclose" | "enable_on_close" => {
                    self.burn_my_window_enable_on_close = parse_bool(text, false);
                }
                "theme" if !text.is_empty() => match BurnMyWindowTheme::parse(text) {
                    Some(parsed) => self.burn_my_window_theme = parsed,
                    None => warn!("Unknown burnMyWindow theme: {}", text),
                },
                "duration" => {
                    if let Some(ms) = parse_duration_ms(text) {
                        self.burn_my_window_duration_ms = ms.min(MAX_BURN_DURATION_MS);
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_pzdc_guard(&mut self, node: Node) {
        for c in node.children().filter(|n| n.is_element()) {
            let text = c.text().unwrap_or("").trim();
            match c.tag_name().name().to_ascii_lowercase().as_str() {
                "gracefuldegradation" | "enabled" => {
                    self.pzdc_guard_graceful_degradation = parse_bool(text, true);
                }
                "retryms" => {
                    if let Ok(v) = text.parse::<u64>() {
                        self.pzdc_guard_retry_ms = v.clamp(MIN_RETRY_MS, MAX_RETRY_MS);
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_dockapps(&mut self, node: Node) {
        let mut saw_enabled = false;
        let mut defaults = DockPanelConfig {
            enabled: self.dockapps.enabled,
            size: self.dockapps.size,
            position: self.dockapps.position,
            output: self.dockapps.output.clone(),
            resistance: self.dockapps.resistance,
            gap: self.dockapps.gap,
            behavior: self.dockapps.behavior,
            items: Vec::new(),
        };
        for attr in node.attributes() {
            apply_dock_setting(
                &mut defaults,
                &attr.name().to_ascii_lowercase(),
                attr.value().trim(),
                &mut saw_enabled,
            );
        }
        // Pass 1: apply outer scalar children so <dock> panels inherit them regardless of order.
        for c in node.children().filter(|n| n.is_element()) {
            let tag = c.tag_name().name().to_ascii_lowercase();
            let raw_text = c.text().unwrap_or("").trim();
            let val_attr = c.attribute("value").map(str::trim).filter(|s| !s.is_empty());
            let text = val_attr.unwrap_or(raw_text);
            apply_dock_setting(&mut defaults, &tag, text, &mut saw_enabled);
        }
        self.dockapps.enabled = defaults.enabled;
        self.dockapps.size = defaults.size;
        self.dockapps.position = defaults.position;
        self.dockapps.output = defaults.output.clone();
        self.dockapps.resistance = defaults.resistance;
        self.dockapps.gap = defaults.gap;
        self.dockapps.behavior = defaults.behavior;

        // Pass 2: collect direct dockapp items and explicit <dock> panels in document order.
        let mut direct_items = Vec::new();
        let mut explicit_docks = Vec::new();
        for c in node.children().filter(|n| n.is_element()) {
            let tag = c.tag_name().name().to_ascii_lowercase();
            match tag.as_str() {
                "dock" => {
                    let mut panel = DockPanelConfig {
                        enabled: true,
                        size: defaults.size,
                        position: defaults.position,
                        output: defaults.output.clone(),
                        resistance: defaults.resistance,
                        gap: defaults.gap,
                        behavior: defaults.behavior,
                        items: Vec::new(),
                    };
                    let mut panel_saw_enabled = false;
                    for attr in c.attributes() {
                        apply_dock_setting(
                            &mut panel,
                            &attr.name().to_ascii_lowercase(),
                            attr.value().trim(),
                            &mut panel_saw_enabled,
                        );
                    }
                    for dc in c.children().filter(|n| n.is_element()) {
                        let dtag = dc.tag_name().name().to_ascii_lowercase();
                        match dtag.as_str() {
                            "dockapp" | "app" | "item" => {
                                if let Some(entry) = parse_dockapp_entry(dc) {
                                    panel.items.push(entry);
                                }
                            }
                            _ => {
                                let raw_text = dc.text().unwrap_or("").trim();
                                let val_attr =
                                    dc.attribute("value").map(str::trim).filter(|s| !s.is_empty());
                                let text = val_attr.unwrap_or(raw_text);
                                apply_dock_setting(&mut panel, &dtag, text, &mut panel_saw_enabled);
                            }
                        }
                    }
                    explicit_docks.push(panel);
                }
                "dockapp" | "app" | "item" => {
                    if let Some(entry) = parse_dockapp_entry(c) {
                        direct_items.push(entry);
                    }
                }
                _ => {}
            }
        }

        if !explicit_docks.is_empty() {
            let mut docks = Vec::with_capacity(explicit_docks.len() + 1);
            if !direct_items.is_empty() {
                docks.push(DockPanelConfig {
                    enabled: true,
                    size: self.dockapps.size,
                    position: self.dockapps.position,
                    output: self.dockapps.output.clone(),
                    resistance: self.dockapps.resistance,
                    gap: self.dockapps.gap,
                    behavior: self.dockapps.behavior,
                    items: direct_items.clone(),
                });
            }
            docks.extend(explicit_docks);
            self.dockapps.items = direct_items;
            self.dockapps.docks = docks;
            if !saw_enabled && self.dockapps.docks.iter().any(|d| d.enabled && !d.items.is_empty())
            {
                self.dockapps.enabled = true;
            }
        } else if !direct_items.is_empty() {
            self.dockapps.items = direct_items.clone();
            self.dockapps.docks = vec![DockPanelConfig {
                enabled: true,
                size: self.dockapps.size,
                position: self.dockapps.position,
                output: self.dockapps.output.clone(),
                resistance: self.dockapps.resistance,
                gap: self.dockapps.gap,
                behavior: self.dockapps.behavior,
                items: direct_items,
            }];
            if !saw_enabled {
                self.dockapps.enabled = true;
            }
        } else if self.dockapps.docks.len() == 1 && !self.dockapps.items.is_empty() {
            let panel = &mut self.dockapps.docks[0];
            panel.size = self.dockapps.size;
            panel.position = self.dockapps.position;
            panel.output = self.dockapps.output.clone();
            panel.resistance = self.dockapps.resistance;
            panel.gap = self.dockapps.gap;
            panel.behavior = self.dockapps.behavior;
        }
    }
}

fn apply_dock_setting(panel: &mut DockPanelConfig, key: &str, val: &str, saw_enabled: &mut bool) {
    match key {
        "enabled" | "enable" => {
            panel.enabled = parse_bool(val, false);
            *saw_enabled = true;
        }
        "size" => {
            if let Ok(sz) = val.parse::<i32>() {
                panel.size = sz.clamp(MIN_DOCKAPP_SIZE, MAX_DOCKAPP_SIZE);
            }
        }
        "position" | "pos" | "anchor" => {
            if let Some(pos) = DockPosition::parse(val) {
                panel.position = pos;
            } else {
                warn!("Unknown dockapps position: {}", val);
            }
        }
        "output" | "monitor" => {
            panel.output = (!val.is_empty()).then(|| val.to_string());
        }
        "resistance" => {
            if let Ok(r) = val.parse::<i32>() {
                panel.resistance = r.max(0);
            }
        }
        "gap" | "spacing" => {
            if let Ok(g) = val.parse::<i32>() {
                panel.gap = g.max(0);
            }
        }
        "behavior" | "behaviour" | "mode" | "layer" => match DockBehavior::parse(val) {
            Some(behavior) => panel.behavior = behavior,
            None => warn!("Unknown dockapps behavior: {}", val),
        },
        _ => {}
    }
}

fn parse_dockapp_entry(node: Node) -> Option<DockappEntryConfig> {
    let raw_text = node.text().unwrap_or("").trim();
    let raw_name = node
        .attribute("name")
        .or_else(|| node.attribute("id"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_text);
    if raw_name.is_empty() {
        return None;
    }
    let mut params = Vec::new();
    for attr in node.attributes() {
        let an = attr.name().to_ascii_lowercase();
        if matches!(an.as_str(), "name" | "id") {
            continue;
        }
        params.push((an, attr.value().trim().to_string()));
    }
    for pc in node.children().filter(|n| n.is_element()) {
        let ptag = pc.tag_name().name().to_ascii_lowercase();
        if ptag == "param" {
            if let Some(pk) = pc.attribute("name").map(str::trim).filter(|s| !s.is_empty()) {
                let pv = pc
                    .attribute("value")
                    .map(str::trim)
                    .unwrap_or_else(|| pc.text().unwrap_or("").trim());
                params.push((pk.to_ascii_lowercase(), pv.to_string()));
            }
        } else {
            let pv = pc
                .attribute("value")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| pc.text().unwrap_or("").trim());
            if !pv.is_empty() {
                params.push((ptag, pv.to_string()));
            }
        }
    }
    Some(DockappEntryConfig {
        name: normalize_dockapp_name(raw_name),
        params,
    })
}

fn parse_duration_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let suffix = bytes.get(bytes.len().saturating_sub(2)..);
    let split = bytes.len() >= 2
        && suffix.is_some_and(|s| s.eq_ignore_ascii_case(b"ms"))
        && trimmed.is_char_boundary(bytes.len() - 2);
    let num = if split {
        trimmed[..trimmed.len() - 2].trim()
    } else {
        trimmed
    };
    num.parse::<u64>().ok()
}

/// Generated workspace names. Explicit `<name>` lists are not capped.
const MAX_WORKSPACES: usize = 256;

fn parse_osd_font_size(raw: &str) -> Option<f32> {
    let size: f32 = raw.trim().parse().ok()?;
    (size >= 6.0).then_some(size)
}

fn parse_switcher_output_filter(raw: &str) -> WindowSwitcherOutputFilter {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "all" => WindowSwitcherOutputFilter::All,
        "cursor" | "pointer" | "mouse" => WindowSwitcherOutputFilter::Cursor,
        "focused" | "active" => WindowSwitcherOutputFilter::Focused,
        "primary" => WindowSwitcherOutputFilter::Primary,
        _ => WindowSwitcherOutputFilter::Named(trimmed.to_string()),
    }
}

pub fn parse_bool(s: &str, default: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "on" | "1" => true,
        "no" | "false" | "off" | "0" => false,
        _ => default,
    }
}

fn parse_titlebar_layout(layout: &str) -> (Vec<TitlebarButton>, Vec<TitlebarButton>) {
    let (left_str, right_str) = match layout.split_once(':') {
        Some((l, r)) => (l, r),
        None => ("", layout),
    };
    let parse_side = |s: &str| -> Vec<TitlebarButton> {
        s.split(',').filter_map(TitlebarButton::from_name).collect()
    };
    (parse_side(left_str), parse_side(right_str))
}

pub fn parse_actions(parent: Node) -> Vec<Action> {
    let mut actions = Vec::new();
    for node in parent.children().filter(|n| n.is_element() && n.tag_name().name() == "action") {
        if let Some(action) = Action::from_xml(node) {
            actions.push(action);
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::mousebind::MouseButton;

    fn merge(xml: &str) -> RcXml {
        let mut rc = RcXml::default();
        rc.merge_xml(xml).expect("xml");
        rc
    }

    #[test]
    fn duration_parser_handles_multibyte_text_without_panicking() {
        assert_eq!(parse_duration_ms("600ms"), Some(600));
        assert_eq!(parse_duration_ms("600 MS"), Some(600));
        assert_eq!(parse_duration_ms("€"), None);
        assert_eq!(parse_duration_ms("12é"), None);
        assert_eq!(parse_duration_ms("10мс"), None);
        assert_eq!(parse_duration_ms("ms"), None);
    }

    #[test]
    fn adaptive_sync_value_yes_and_notify_default_no() {
        let rc = RcXml::default();
        assert!(!rc.adaptive_sync);
        assert!(!rc.adaptive_sync_notify);

        let text = merge(
            r#"<openbox_config><core><adaptiveSync>yes</adaptiveSync></core></openbox_config>"#,
        );
        assert!(text.adaptive_sync);
        assert!(!text.adaptive_sync_notify);

        let value =
            merge(r#"<openbox_config><core><adaptiveSync value="yes"/></core></openbox_config>"#);
        assert!(value.adaptive_sync);
        assert!(!value.adaptive_sync_notify);
        assert_eq!(text.adaptive_sync, value.adaptive_sync);
        assert_eq!(text.adaptive_sync_notify, value.adaptive_sync_notify);

        let both = merge(
            r#"<openbox_config><core><adaptiveSync value="yes" notify="yes"/></core></openbox_config>"#,
        );
        assert!(both.adaptive_sync);
        assert!(both.adaptive_sync_notify);

        let notify_only = merge(
            r#"<openbox_config><core><adaptiveSync notify="yes">yes</adaptiveSync></core></openbox_config>"#,
        );
        assert!(notify_only.adaptive_sync);
        assert!(notify_only.adaptive_sync_notify);

        let off = merge(
            r#"<openbox_config><core><adaptiveSync value="no" notify="yes">yes</adaptiveSync></core></openbox_config>"#,
        );
        assert!(!off.adaptive_sync, "the value attribute wins over element text");
        assert!(off.adaptive_sync_notify);

        let word = merge(
            r#"<openbox_config><core><adaptiveSync>fullscreen</adaptiveSync></core></openbox_config>"#,
        );
        assert!(!word.adaptive_sync);
        assert!(!word.adaptive_sync_notify);

        let noisy = merge(
            r#"<openbox_config><core><adaptiveSync value="YES" notify="NO"/></core></openbox_config>"#,
        );
        assert!(noisy.adaptive_sync);
        assert!(!noisy.adaptive_sync_notify);
    }

    #[test]
    fn core_language_overrides_lang_and_empty_clears_it() {
        let rc = RcXml::default();
        assert!(rc.language.is_none());
        let named = merge(
            r#"<gefach_config><core><language>ru_RU.UTF-8</language></core></gefach_config>"#,
        );
        assert_eq!(named.language.as_deref(), Some("ru_RU.UTF-8"));
        let alias = merge(r#"<gefach_config><core><lang value="de"/></core></gefach_config>"#);
        assert_eq!(alias.language.as_deref(), Some("de"));
        let cleared = merge(r#"<gefach_config><core><locale>  </locale></core></gefach_config>"#);
        assert!(cleared.language.is_none());
    }

    #[test]
    fn disable_floating_render_defaults_to_no() {
        let rc = RcXml::default();
        assert!(!rc.disable_floating_render);

        let rc = merge(
            r#"<openbox_config><core><disableFloatingRender>yes</disableFloatingRender></core></openbox_config>"#,
        );
        assert!(rc.disable_floating_render);

        let rc = merge(
            r#"<openbox_config><core><disableFloatingRender>YES</disableFloatingRender></core></openbox_config>"#,
        );
        assert!(rc.disable_floating_render);

        let rc = merge(
            r#"<openbox_config><core><disableFloatingRender>no</disableFloatingRender></core></openbox_config>"#,
        );
        assert!(!rc.disable_floating_render);
    }

    #[test]
    fn desktop_number_is_capped_and_small_counts_stay() {
        let rc = merge(r#"<openbox_config><desktops number="3"/></openbox_config>"#);
        assert_eq!(rc.workspace_names, vec!["Workspace 1", "Workspace 2", "Workspace 3"]);

        let rc = merge(r#"<openbox_config><desktops number="0"/></openbox_config>"#);
        assert_eq!(rc.workspace_names.len(), 1);

        let rc =
            merge(r#"<openbox_config><desktops number="18446744073709551615"/></openbox_config>"#);
        assert_eq!(rc.workspace_names.len(), MAX_WORKSPACES);
        assert_eq!(rc.workspace_names[0], "Workspace 1");
        assert_eq!(rc.workspace_names.last().map(String::as_str), Some("Workspace 256"));

        let rc = merge(
            r#"<openbox_config><desktops><number>9999999999999999999</number></desktops></openbox_config>"#,
        );
        assert_eq!(rc.workspace_names.len(), MAX_WORKSPACES);

        let rc = merge(
            r#"<openbox_config><desktops number="999999"><names><name>Only</name></names></desktops></openbox_config>"#,
        );
        assert_eq!(rc.workspace_names, vec!["Only".to_string()]);
    }

    #[test]
    fn deep_config_and_huge_theme_numbers_do_not_panic() {
        let nested_if = format!(
            "<openbox_config><keyboard><keybind key=\"A\">{open}<action name=\"Close\"/>{close}</keybind></keyboard></openbox_config>",
            open = "<action name=\"if\"><then>".repeat(80),
            close = "</then></action>".repeat(80),
        );
        let mut rc = RcXml::default();
        rc.merge_xml(&nested_if).expect("nested if");

        let nested_menu = format!(
            "<openbox_menu>{open}{close}</openbox_menu>",
            open = "<menu id=\"a\" label=\"a\">".repeat(150),
            close = "</menu>".repeat(150),
        );
        let mut menu = crate::menu::MenuConfig::default();
        menu.merge_xml(&nested_menu).expect("nested menu");

        let mut theme = crate::theme::Theme::default();
        theme.apply_str(
            "window.titlebar.padding.height: 2147483647\nwindow.button.height: 2147483647\n",
        );
        assert!(theme.titlebar_height >= 18);
    }

    #[test]
    fn snap_overlay_draws_above_windows_by_default() {
        let rc = RcXml::default();
        assert!(rc.snap_overlay_on_top);

        let below = merge(
            r#"<openbox_config><snapping><overlay><placement>below</placement></overlay></snapping></openbox_config>"#,
        );
        assert!(!below.snap_overlay_on_top);

        let below_upper = merge(
            r#"<openbox_config><snapping><overlay><placement>BELOW</placement></overlay></snapping></openbox_config>"#,
        );
        assert!(!below_upper.snap_overlay_on_top);

        let above = merge(
            r#"<openbox_config><snapping><overlay><placement>above</placement></overlay></snapping></openbox_config>"#,
        );
        assert!(above.snap_overlay_on_top);
    }

    #[test]
    fn snap_overlay_animation_defaults_and_overrides() {
        let rc = RcXml::default();
        assert!(rc.snap_overlay_animation_enabled);
        assert_eq!(rc.snap_overlay_animation_duration_ms, DEFAULT_SNAP_OVERLAY_ANIMATION_MS);
        assert_eq!(rc.snap_overlay_animation_curve, DEFAULT_SNAP_OVERLAY_CURVE);

        let disabled_text = merge(
            r#"<openbox_config><snapping><animation>no</animation></snapping></openbox_config>"#,
        );
        assert!(!disabled_text.snap_overlay_animation_enabled);

        let disabled_attr = merge(
            r#"<openbox_config><snapping><overlay><animation enabled="false" duration="350" curve="cubic-bezier(0.2, 0.4, 0.6, 0.8)"/></overlay></snapping></openbox_config>"#,
        );
        assert!(!disabled_attr.snap_overlay_animation_enabled);
        assert_eq!(disabled_attr.snap_overlay_animation_duration_ms, 350);
        assert_eq!(
            disabled_attr.snap_overlay_animation_curve,
            CubicBezier::new(0.2, 0.4, 0.6, 0.8)
        );

        let children = merge(
            r#"<openbox_config><snapping><animation><enabled>yes</enabled><duration>999999</duration><curve x1="0.1" y1="-0.2" x2="0.9" y2="1.2"/></animation></snapping></openbox_config>"#,
        );
        assert!(children.snap_overlay_animation_enabled);
        assert_eq!(children.snap_overlay_animation_duration_ms, MAX_SNAP_OVERLAY_ANIMATION_MS);
        assert_eq!(children.snap_overlay_animation_curve, CubicBezier::new(0.1, -0.2, 0.9, 1.2));

        let invalid_curve = merge(
            r#"<openbox_config><snapping><animation curve="cubic-bezier(2.0, 0.0, 0.5, 1.0)"><curve>bogus</curve></animation></snapping></openbox_config>"#,
        );
        assert_eq!(invalid_curve.snap_overlay_animation_curve, DEFAULT_SNAP_OVERLAY_CURVE);
    }

    #[test]
    fn burn_my_window_defaults_and_overrides() {
        let rc = RcXml::default();
        assert!(!rc.burn_my_window_enable_on_open);
        assert!(!rc.burn_my_window_enable_on_close);
        assert_eq!(rc.burn_my_window_theme, BurnMyWindowTheme::Fire);
        assert_eq!(rc.burn_my_window_duration_ms, DEFAULT_BURN_DURATION_MS);

        let text_yes = merge(r#"<gefach_config><burnMyWindow>yes</burnMyWindow></gefach_config>"#);
        assert!(!text_yes.burn_my_window_enable_on_open);
        assert!(!text_yes.burn_my_window_enable_on_close);

        let legacy_enable_ignored = merge(
            r#"<gefach_config>
                <burnMyWindow enable="yes" enabled="yes">
                    <enable>yes</enable>
                    <enabled>yes</enabled>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert!(!legacy_enable_ignored.burn_my_window_enable_on_open);
        assert!(!legacy_enable_ignored.burn_my_window_enable_on_close);

        let children = merge(
            r#"<gefach_config>
                <burnMyWindow>
                    <enable-on-open>yes</enable-on-open>
                    <enable-on-close>no</enable-on-close>
                    <theme>doom-fire</theme>
                    <duration>750ms</duration>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert!(children.burn_my_window_enable_on_open);
        assert!(!children.burn_my_window_enable_on_close);
        assert_eq!(children.burn_my_window_theme, BurnMyWindowTheme::DoomFire);
        assert_eq!(children.burn_my_window_duration_ms, 750);

        let fire_child = merge(
            r#"<gefach_config>
                <burnMyWindow theme="doom_fire">
                    <theme>fire</theme>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert_eq!(fire_child.burn_my_window_theme, BurnMyWindowTheme::Fire);

        let attrs_and_override = merge(
            r#"<gefach_config>
                <burn-my-window enable-on-open="yes" enable-on-close="yes" theme="doom-fire" duration="400">
                    <enable-on-open value="no"/>
                    <duration>0</duration>
                </burn-my-window>
            </gefach_config>"#,
        );
        assert!(!attrs_and_override.burn_my_window_enable_on_open);
        assert!(attrs_and_override.burn_my_window_enable_on_close);
        assert_eq!(attrs_and_override.burn_my_window_theme, BurnMyWindowTheme::DoomFire);
        assert_eq!(attrs_and_override.burn_my_window_duration_ms, 0);

        let aliases_and_clamping = merge(
            r#"<openbox_config>
                <burnMyWindows enableOnOpen="true" duration="999999">
                    <enable_on_close>true</enable_on_close>
                    <theme>unknown-effect</theme>
                </burnMyWindows>
            </openbox_config>"#,
        );
        assert!(aliases_and_clamping.burn_my_window_enable_on_open);
        assert!(aliases_and_clamping.burn_my_window_enable_on_close);
        assert_eq!(aliases_and_clamping.burn_my_window_theme, BurnMyWindowTheme::Fire);
        assert_eq!(aliases_and_clamping.burn_my_window_duration_ms, MAX_BURN_DURATION_MS);

        let unknown_preserves_doom = merge(
            r#"<gefach_config>
                <burnMyWindow theme="doom_fire">
                    <theme>unknown-effect</theme>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert_eq!(unknown_preserves_doom.burn_my_window_theme, BurnMyWindowTheme::DoomFire);

        let camel_and_snake_override = merge(
            r#"<gefach_config>
                <burnMyWindow enable_on_open="yes" enableOnClose="no">
                    <enableOnOpen value="no"/>
                    <enableOnClose>yes</enableOnClose>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert!(!camel_and_snake_override.burn_my_window_enable_on_open);
        assert!(camel_and_snake_override.burn_my_window_enable_on_close);

        let neg_ignored = merge(
            r#"<gefach_config>
                <burn-my-windows>
                    <duration>-50</duration>
                </burn-my-windows>
            </gefach_config>"#,
        );
        assert_eq!(neg_ignored.burn_my_window_duration_ms, DEFAULT_BURN_DURATION_MS);

        let invalid_dur_ignored = merge(
            r#"<gefach_config>
                <burnMyWindow duration="500">
                    <duration>fast</duration>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert_eq!(invalid_dur_ignored.burn_my_window_duration_ms, 500);

        let docs_rc = merge(include_str!("../../docs/rc.xml"));
        assert!(!docs_rc.burn_my_window_enable_on_open);
        assert!(!docs_rc.burn_my_window_enable_on_close);
        assert_eq!(docs_rc.burn_my_window_theme, BurnMyWindowTheme::Fire);
        assert_eq!(docs_rc.burn_my_window_duration_ms, DEFAULT_BURN_DURATION_MS);

        for (raw, expected) in [
            ("rgbwarp", BurnMyWindowTheme::RgbWarp),
            ("rgb-warp", BurnMyWindowTheme::RgbWarp),
            ("rgb_warp", BurnMyWindowTheme::RgbWarp),
            ("incinerate", BurnMyWindowTheme::Incinerate),
            ("matrix", BurnMyWindowTheme::Matrix),
            ("glide", BurnMyWindowTheme::Glide),
            ("broken-glass", BurnMyWindowTheme::BrokenGlass),
            ("broken_glass", BurnMyWindowTheme::BrokenGlass),
            ("brokenglass", BurnMyWindowTheme::BrokenGlass),
            ("apparition", BurnMyWindowTheme::Apparition),
            ("aperture-panels", BurnMyWindowTheme::AperturePanels),
            ("aperture_panels", BurnMyWindowTheme::AperturePanels),
            ("aperturepanels", BurnMyWindowTheme::AperturePanels),
        ] {
            let parsed =
                merge(&format!(r#"<gefach_config><burnMyWindow theme="{raw}"/></gefach_config>"#));
            assert_eq!(parsed.burn_my_window_theme, expected, "theme={raw}");
        }

        let unknown_preserves_new = merge(
            r#"<gefach_config>
                <burnMyWindow theme="aperture-panels">
                    <theme>not-a-theme</theme>
                </burnMyWindow>
            </gefach_config>"#,
        );
        assert_eq!(unknown_preserves_new.burn_my_window_theme, BurnMyWindowTheme::AperturePanels);
    }

    #[test]
    fn enum_and_small_parser_helpers() {
        for (name, want) in [
            ("icon", TitlebarButton::WindowMenu),
            ("menu", TitlebarButton::WindowMenu),
            ("windowmenu", TitlebarButton::WindowMenu),
            ("iconify", TitlebarButton::Iconify),
            ("minimize", TitlebarButton::Iconify),
            ("max", TitlebarButton::Maximize),
            ("maximize", TitlebarButton::Maximize),
            ("close", TitlebarButton::Close),
            ("shade", TitlebarButton::Shade),
            ("desk", TitlebarButton::AllDesktops),
            ("alldesktops", TitlebarButton::AllDesktops),
            ("omnipresent", TitlebarButton::AllDesktops),
        ] {
            assert_eq!(TitlebarButton::from_name(name), Some(want), "{name}");
        }
        assert_eq!(TitlebarButton::from_name(" Close "), Some(TitlebarButton::Close));
        assert_eq!(TitlebarButton::from_name("unknown"), None);

        for (raw, parsed, s, tr) in [
            ("normal", OutputTransform::Normal, "normal", Transform::Normal),
            ("0", OutputTransform::Normal, "normal", Transform::Normal),
            ("90", OutputTransform::Rotate90, "90", Transform::_90),
            ("rotate90", OutputTransform::Rotate90, "90", Transform::_90),
            ("vertical", OutputTransform::Rotate90, "90", Transform::_90),
            ("180", OutputTransform::Rotate180, "180", Transform::_180),
            ("rotate180", OutputTransform::Rotate180, "180", Transform::_180),
            ("270", OutputTransform::Rotate270, "270", Transform::_270),
            ("rotate270", OutputTransform::Rotate270, "270", Transform::_270),
            ("flipped", OutputTransform::Flipped, "flipped", Transform::Flipped),
            ("flipped-90", OutputTransform::Flipped90, "flipped-90", Transform::Flipped90),
            ("flipped90", OutputTransform::Flipped90, "flipped-90", Transform::Flipped90),
            ("flipped-180", OutputTransform::Flipped180, "flipped-180", Transform::Flipped180),
            ("flipped180", OutputTransform::Flipped180, "flipped-180", Transform::Flipped180),
            ("flipped-270", OutputTransform::Flipped270, "flipped-270", Transform::Flipped270),
            ("flipped270", OutputTransform::Flipped270, "flipped-270", Transform::Flipped270),
        ] {
            assert_eq!(OutputTransform::parse(raw), Some(parsed), "{raw}");
            assert_eq!(parsed.as_str(), s, "{raw}");
            assert_eq!(parsed.to_transform(), tr, "{raw}");
            assert_eq!(OutputTransform::from_transform(tr), parsed, "{raw}");
        }
        assert_eq!(OutputTransform::parse("bogus"), None);

        assert_eq!(OutputConfig::parse_mode("1280x720"), Some((1280, 720, None)));
        assert_eq!(OutputConfig::parse_mode(" 1280X720@60Hz "), Some((1280, 720, Some(60_000))));
        assert_eq!(OutputConfig::parse_mode("720x480@59.94fps"), Some((720, 480, Some(59_940))));
        assert_eq!(OutputConfig::parse_mode("800x600@60.0"), Some((800, 600, Some(60_000))));
        assert_eq!(OutputConfig::parse_mode("0x600"), None);
        assert_eq!(OutputConfig::parse_mode("800x0"), None);
        assert_eq!(OutputConfig::parse_mode("800x600@bad"), None);
        assert_eq!(OutputConfig::parse_mode("800"), None);

        assert_eq!(OutputConfig::parse_pos("-10,20"), Some((-10, 20)));
        assert_eq!(OutputConfig::parse_pos("10"), None);

        assert_eq!(KeyboardLayoutConfig::from_code("en").code, "us");
        assert_eq!(KeyboardLayoutConfig::from_code("EN").name, "English (US)");
        assert_eq!(KeyboardLayoutConfig::from_code("ru").short, "RU");
        assert_eq!(KeyboardLayoutConfig::from_code("zz").name, "ZZ");
        assert_eq!(KeyboardLayoutConfig::from_code("zz").short, "ZZ");

        assert_eq!(XwaylandMode::parse("lazy"), XwaylandMode::Lazy);
        assert_eq!(XwaylandMode::parse("off"), XwaylandMode::Off);
        assert_eq!(XwaylandMode::parse("yes"), XwaylandMode::Always);

        assert!(DecorationMode::Server.draw_ssd());
        assert!(!DecorationMode::Client.draw_ssd());
        assert!(!DecorationMode::None.draw_ssd());
        assert_eq!(DecorationMode::from_config("client"), DecorationMode::Client);
        assert_eq!(DecorationMode::from_config("none"), DecorationMode::None);
        assert_eq!(DecorationMode::from_config("server"), DecorationMode::Server);

        assert_eq!(parse_switcher_output_filter(""), WindowSwitcherOutputFilter::All);
        assert_eq!(parse_switcher_output_filter(" ALL "), WindowSwitcherOutputFilter::All);
        assert_eq!(parse_switcher_output_filter("mouse"), WindowSwitcherOutputFilter::Cursor);
        assert_eq!(parse_switcher_output_filter("active"), WindowSwitcherOutputFilter::Focused);
        assert_eq!(parse_switcher_output_filter("primary"), WindowSwitcherOutputFilter::Primary);
        assert_eq!(
            parse_switcher_output_filter(" DP-1 "),
            WindowSwitcherOutputFilter::Named("DP-1".into())
        );

        assert_eq!(
            parse_titlebar_layout("icon,shade:max,close"),
            (
                vec![TitlebarButton::WindowMenu, TitlebarButton::Shade],
                vec![TitlebarButton::Maximize, TitlebarButton::Close]
            )
        );
        assert_eq!(
            parse_titlebar_layout("close,maximize"),
            (vec![], vec![TitlebarButton::Close, TitlebarButton::Maximize])
        );

        let rc = RcXml::default();
        assert_eq!(rc.switcher_osd_font_px(), 12.0);
        let mut sized = RcXml::default();
        sized.font_osd.size = 20.0;
        assert_eq!(sized.switcher_osd_font_px(), 22.0);
        sized.switcher_osd_font_size = Some(15.0);
        assert_eq!(sized.switcher_osd_font_px(), 15.0);
        sized.switcher_osd_font_size = Some(2.0);
        assert_eq!(sized.switcher_osd_font_px(), 6.0);
    }

    #[test]
    fn core_placement_focus_resistance_resize_and_snapping_sections() {
        let tearing = |value: &str| {
            merge(&format!(
                "<openbox_config><core><allowTearing>{value}</allowTearing></core></openbox_config>"
            ))
            .allow_tearing
        };
        for yes in ["yes", "true", "ON", "1"] {
            assert_eq!(tearing(yes), TearingMode::Enabled, "{yes}");
        }
        assert_eq!(tearing("fullscreen"), TearingMode::Fullscreen);
        assert_eq!(tearing("fullscreenforced"), TearingMode::FullscreenForced);
        assert_eq!(tearing("no"), TearingMode::Disabled);

        let core = merge(
            r#"<openbox_config><core>
                <gap>12</gap>
                <autoEnableOutputs>no</autoEnableOutputs>
                <reuseOutputMode>yes</reuseOutputMode>
                <primarySelection>no</primarySelection>
                <xwayland>lazy</xwayland>
            </core></openbox_config>"#,
        );
        assert_eq!(core.gap, 12);
        assert!(!core.auto_enable_outputs);
        assert!(core.reuse_output_mode);
        assert!(!core.primary_selection);
        assert_eq!(core.xwayland, XwaylandMode::Lazy);

        for (xml, want) in [
            ("automatic", PlacementPolicy::Automatic),
            ("center", PlacementPolicy::Center),
            ("cursor", PlacementPolicy::Cursor),
            ("cascade", PlacementPolicy::Cascade),
        ] {
            let rc = merge(&format!(
                "<openbox_config><placement><policy>{xml}</policy></placement></openbox_config>"
            ));
            assert_eq!(rc.placement_policy, want);
        }
        let placement = merge(
            r#"<openbox_config><placement><cascadeOffset x="11" y="-7"/></placement></openbox_config>"#,
        );
        assert_eq!((placement.cascade_offset_x, placement.cascade_offset_y), (11, -7));

        let focus = merge(
            r#"<openbox_config><focus>
                <followMouse>yes</followMouse>
                <followMouseRequiresMovement>no</followMouseRequiresMovement>
                <raiseOnFocus>yes</raiseOnFocus>
                <raiseOnFocusDelay>250</raiseOnFocusDelay>
            </focus></openbox_config>"#,
        );
        assert!(focus.focus_follow_mouse);
        assert!(!focus.focus_follow_mouse_requires_movement);
        assert!(focus.raise_on_focus);
        assert_eq!(focus.raise_on_focus_delay_ms, 250);

        let resistance = merge(
            r#"<openbox_config><resistance>
                <screenEdgeStrength>13</screenEdgeStrength>
                <windowEdgeStrength>27</windowEdgeStrength>
                <unSnapThreshold>33</unSnapThreshold>
                <unMaximizeThreshold>44</unMaximizeThreshold>
            </resistance></openbox_config>"#,
        );
        assert_eq!(resistance.screen_edge_strength, 13);
        assert_eq!(resistance.window_edge_strength, 27);
        assert_eq!(resistance.unsnap_threshold, 33);
        assert_eq!(resistance.unmaximize_threshold, 44);

        let resize = merge(
            r#"<openbox_config><resize>
                <popupShow>always</popupShow>
                <drawContents>no</drawContents>
                <cornerRange>17</cornerRange>
                <minimumArea>-3</minimumArea>
            </resize></openbox_config>"#,
        );
        assert_eq!(resize.resize_indicator, ResizeIndicatorMode::Always);
        assert!(!resize.resize_draw_contents);
        assert_eq!(resize.resize_corner_range, Some(17));
        assert_eq!(resize.resize_minimum_area, 0);
        let nonpixel = merge(
            r#"<openbox_config><resize><popupShow>nonpixel</popupShow></resize></openbox_config>"#,
        );
        assert_eq!(nonpixel.resize_indicator, ResizeIndicatorMode::NonPixel);

        let range_text =
            merge(r#"<openbox_config><snapping><range>15</range></snapping></openbox_config>"#);
        assert_eq!((range_text.snap_range_inner, range_text.snap_range_outer), (15, 15));
        let range_attrs = merge(
            r#"<openbox_config><snapping><range inner="4" outer="9"/></snapping></openbox_config>"#,
        );
        assert_eq!((range_attrs.snap_range_inner, range_attrs.snap_range_outer), (4, 9));
        // Only inner attribute + text is provided: attribute wins and outer stays default.
        let range_partial = merge(
            r#"<openbox_config><snapping><range inner="5">7</range></snapping></openbox_config>"#,
        );
        assert_eq!((range_partial.snap_range_inner, range_partial.snap_range_outer), (5, 10));

        let snap = merge(
            r#"<openbox_config><snapping>
                <cornerRange>23</cornerRange>
                <topMaximize>no</topMaximize>
                <notifyClient>region</notifyClient>
                <overlay enabled="no"><animation><enabled>no</enabled></animation></overlay>
            </snapping></openbox_config>"#,
        );
        assert_eq!(snap.snap_corner_range, 23);
        assert!(!snap.snap_top_maximize);
        assert_eq!(snap.snap_tiling_events_mode, TilingEventsMode::Region);
        assert!(!snap.snap_overlay_enabled);
        assert!(!snap.snap_overlay_animation_enabled);

        for (text, want) in [
            ("never", TilingEventsMode::Never),
            ("edge", TilingEventsMode::Edge),
            ("always", TilingEventsMode::Always),
        ] {
            let rc = merge(&format!(
                "<openbox_config><snapping><notifyClient>{text}</notifyClient></snapping></openbox_config>"
            ));
            assert_eq!(rc.snap_tiling_events_mode, want, "{text}");
        }

        // Each curve conjunction rejects a single bad coordinate.
        let valid = "<curve x1=\"0.2\" y1=\"0.3\" x2=\"0.7\" y2=\"0.8\"/>";
        let rc = merge(&format!(
            "<openbox_config><snapping><animation>{valid}</animation></snapping></openbox_config>"
        ));
        assert_eq!(rc.snap_overlay_animation_curve, CubicBezier::new(0.2, 0.3, 0.7, 0.8));
        for (attrs, name) in [
            ("x1=\"NaN\" y1=\"0.3\" x2=\"0.7\" y2=\"0.8\"", "x1 nan"),
            ("x1=\"0.2\" y1=\"NaN\" x2=\"0.7\" y2=\"0.8\"", "y1 nan"),
            ("x1=\"0.2\" y1=\"0.3\" x2=\"NaN\" y2=\"0.8\"", "x2 nan"),
            ("x1=\"0.2\" y1=\"0.3\" x2=\"0.7\" y2=\"NaN\"", "y2 nan"),
            ("x1=\"2.0\" y1=\"0.3\" x2=\"0.7\" y2=\"0.8\"", "x1 range"),
            ("x1=\"0.2\" y1=\"0.3\" x2=\"2.0\" y2=\"0.8\"", "x2 range"),
        ] {
            let rc = merge(&format!(
                "<openbox_config><snapping><animation><curve {attrs}/></animation></snapping></openbox_config>"
            ));
            assert_eq!(rc.snap_overlay_animation_curve, DEFAULT_SNAP_OVERLAY_CURVE, "{name}");
        }
    }

    #[test]
    fn theme_section_parses_overwrites_buttons_fonts_and_defaults() {
        let nonempty = merge(
            r#"<openbox_config><theme>
                <name>MyTheme</name>
                <icon>Icons</icon>
                <fallbackAppIcon>fallback-icon</fallbackAppIcon>
                <cornerRadius>4</cornerRadius>
                <keepBorder>no</keepBorder>
                <maximizedDecoration>none</maximizedDecoration>
                <dropShadows>yes</dropShadows>
                <dropShadowsOnTiled>yes</dropShadowsOnTiled>
                <titlebar>
                    <showTitle>no</showTitle>
                    <layout>icon,shade:max,close</layout>
                </titlebar>
            </theme></openbox_config>"#,
        );
        assert_eq!(nonempty.theme_name.as_deref(), Some("MyTheme"));
        assert_eq!(nonempty.icon_theme_name.as_deref(), Some("Icons"));
        assert_eq!(nonempty.fallback_app_icon, "fallback-icon");
        assert_eq!(nonempty.corner_radius, 4);
        assert!(!nonempty.keep_border);
        assert!(nonempty.hide_maximized_titlebar);
        assert!(nonempty.drop_shadows);
        assert!(nonempty.drop_shadows_on_tiled);
        assert!(!nonempty.show_title);
        assert_eq!(
            nonempty.title_buttons_left,
            vec![TitlebarButton::WindowMenu, TitlebarButton::Shade]
        );
        assert_eq!(
            nonempty.title_buttons_right,
            vec![TitlebarButton::Maximize, TitlebarButton::Close]
        );

        let empty = merge(
            r#"<openbox_config><theme>
                <name>  </name><icon> </icon><fallbackAppIcon>  </fallbackAppIcon>
            </theme></openbox_config>"#,
        );
        assert!(empty.theme_name.is_none());
        assert!(empty.icon_theme_name.is_none());
        assert_eq!(empty.fallback_app_icon, "gefach");
        assert_eq!(
            merge(
                "<openbox_config><theme><cornerRadius>-4</cornerRadius></theme></openbox_config>"
            )
            .corner_radius,
            0
        );

        let overwrite = merge(
            r##"<openbox_config><theme><overwrite>
                <item name="plain" value="v"/>
                <item name="text">hello</item>
                <item name="skip-other" type="color"/>
                <item name="coloronly" color="#112233"/>
                <item name="uponly" color-up="#111111"/>
                <item name="downonly" color-down="#222222"/>
                <item name="leftonly" color-left="#333333"/>
                <item name="rightonly" color-right="#444444"/>
                <item name="fallback_attr" type="color" value=" ">#ff0000</item>
                <item name="no_fallback" type="color">   </item>
                <item name="texcolor" type="texture" texture="x.png" color="#abc">fallback</item>
                <not-item name="ignored" value="x"/>
                <item value="nameless"/>
            </overwrite></theme></openbox_config>"##,
        );
        assert_eq!(
            overwrite.theme_overwrite,
            vec![("plain".to_string(), "v".to_string()), ("text".to_string(), "hello".to_string())]
        );
        let names: Vec<&str> =
            overwrite.theme_border_overwrites.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "skip-other",
                "coloronly",
                "uponly",
                "downonly",
                "leftonly",
                "rightonly",
                "fallback_attr",
                "no_fallback",
                "texcolor"
            ]
        );
        let by = |name: &str| {
            overwrite
                .theme_border_overwrites
                .iter()
                .find(|o| o.name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
        };
        assert_eq!(by("coloronly").color.as_deref(), Some("#112233"));
        assert_eq!(by("uponly").color_up.as_deref(), Some("#111111"));
        assert_eq!(by("downonly").color_down.as_deref(), Some("#222222"));
        assert_eq!(by("leftonly").color_left.as_deref(), Some("#333333"));
        assert_eq!(by("rightonly").color_right.as_deref(), Some("#444444"));
        assert_eq!(by("fallback_attr").color.as_deref(), Some("#ff0000"));
        assert_eq!(by("no_fallback").color, None);
        assert_eq!(by("texcolor").color, None);
        assert_eq!(by("texcolor").texture.as_deref(), Some("x.png"));

        let fonts = merge(
            r#"<openbox_config><theme>
                <font place="activewindow" name="Attr" size="20">
                    <name>Arial</name><size>12</size><weight>bold</weight><slant>italic</slant>
                </font>
                <font place="inactivewindow" name="Inactive"/>
                <font place="menuheader" name="Header"/>
                <font place="menuitem" name="Item"/>
                <font place="onscreendisplay" name="Osd"/>
                <font place="dockapp" name="Dock"/>
            </theme></openbox_config>"#,
        );
        assert_eq!(fonts.font_active_window.family, "Arial");
        assert_eq!(fonts.font_active_window.size, 12.0);
        assert!(fonts.font_active_window.bold);
        assert!(fonts.font_active_window.italic);
        assert_eq!(fonts.font_inactive_window.family, "Inactive");
        assert_eq!(fonts.font_menu_header.family, "Header");
        assert_eq!(fonts.font_menu_item.family, "Item");
        assert_eq!(fonts.font_osd.family, "Osd");
        assert_eq!(fonts.font_dockapp.as_ref().map(|f| f.family.as_str()), Some("Dock"));

        let no_child_name = merge(
            r#"<openbox_config><theme><font place="activewindow" name="Attr"><name> </name></font></theme></openbox_config>"#,
        );
        assert_eq!(no_child_name.font_active_window.family, "Attr");
        let all_places = merge(
            r#"<openbox_config><theme><font><name>Global</name><size>3</size></font></theme></openbox_config>"#,
        );
        assert_eq!(all_places.font_active_window.family, "Global");
        assert_eq!(all_places.font_active_window.size, 6.0);
        assert_eq!(all_places.font_inactive_window.family, "Global");
        assert_eq!(all_places.font_menu_header.family, "Global");
        assert_eq!(all_places.font_menu_item.family, "Global");
        assert_eq!(all_places.font_osd.family, "Global");
    }

    #[test]
    fn desktops_margins_regions_and_window_switcher_sections() {
        let desktops = merge(
            r#"<openbox_config><desktops popupTime="400" prefix="Attr">
                <popupTime>600</popupTime>
                <prefix>Desk</prefix>
                <initial>Two</initial>
                <names>
                    <name> One </name>
                    <other>Nope</other>
                    <name>Two</name>
                </names>
            </desktops></openbox_config>"#,
        );
        assert_eq!(desktops.workspace_popup_time_ms, 600);
        assert_eq!(desktops.workspace_prefix, "Desk");
        assert_eq!(desktops.workspace_initial.as_deref(), Some("Two"));
        assert_eq!(desktops.workspace_names, vec!["One".to_string(), "Two".to_string()]);

        let defaults = RcXml::default();
        let empty = merge(
            r#"<openbox_config><desktops><prefix>  </prefix><initial> </initial></desktops></openbox_config>"#,
        );
        assert_eq!(empty.workspace_prefix, defaults.workspace_prefix);
        assert!(empty.workspace_initial.is_none());

        let regions = merge(
            r#"<openbox_config>
                <margin top="1" bottom="2" left="3" right="4" output="HDMI-1"/>
                <margin/>
                <regions dropIndicator="yes">
                    <region name="r" x="10%" y="20%" width="30%" height="40%"/>
                    <region name="" x="1" y="2" width="3" height="4"/>
                    <region name="partial" x="1" y="2" width="3"/>
                    <other name="other" x="1" y="2" width="3" height="4"/>
                </regions>
            </openbox_config>"#,
        );
        assert_eq!(regions.margins.len(), 2);
        assert_eq!(regions.margins[0].top, 1);
        assert_eq!(regions.margins[0].bottom, 2);
        assert_eq!(regions.margins[0].left, 3);
        assert_eq!(regions.margins[0].right, 4);
        assert_eq!(regions.margins[0].output.as_deref(), Some("HDMI-1"));
        assert_eq!(
            (
                regions.margins[1].top,
                regions.margins[1].bottom,
                regions.margins[1].left,
                regions.margins[1].right,
                regions.margins[1].output.clone()
            ),
            (0, 0, 0, 0, None)
        );
        assert!(regions.regions_drop_indicator);
        assert_eq!(regions.regions.len(), 1);
        assert_eq!(regions.regions[0].name, "r");
        assert_eq!(
            (
                regions.regions[0].x_percent,
                regions.regions[0].y_percent,
                regions.regions[0].width_percent,
                regions.regions[0].height_percent
            ),
            (10.0, 20.0, 30.0, 40.0)
        );

        let nonempty = merge(
            r#"<openbox_config><windowSwitcher>
                <show>no</show>
                <preview>no</preview>
                <outlines>no</outlines>
                <unshade>no</unshade>
                <order>age</order>
                <output>cursor</output>
                <fontsize>14</fontsize>
            </windowSwitcher></openbox_config>"#,
        );
        assert!(!nonempty.switcher_osd_show);
        assert!(!nonempty.switcher_preview);
        assert!(!nonempty.switcher_outlines);
        assert!(!nonempty.switcher_unshade);
        assert_eq!(nonempty.switcher_order, WindowSwitcherOrder::Age);
        assert_eq!(nonempty.switcher_output_filter, WindowSwitcherOutputFilter::Cursor);
        assert_eq!(nonempty.switcher_osd_font_size, Some(14.0));

        let empty_children = merge(
            r#"<openbox_config><windowSwitcher show="no" preview="no" outlines="no" unshade="no" order="age" output="cursor" fontSize="14">
                <show> </show><preview/><outlines> </outlines><unshade> </unshade>
                <order> </order><output> </output><fontsize> </fontsize>
            </windowSwitcher></openbox_config>"#,
        );
        assert!(!empty_children.switcher_osd_show);
        assert!(!empty_children.switcher_preview);
        assert!(!empty_children.switcher_outlines);
        assert!(!empty_children.switcher_unshade);
        assert_eq!(empty_children.switcher_order, WindowSwitcherOrder::Age);
        assert_eq!(empty_children.switcher_output_filter, WindowSwitcherOutputFilter::Cursor);
        assert_eq!(empty_children.switcher_osd_font_size, Some(14.0));

        let osd_attrs = merge(
            r#"<openbox_config><windowSwitcher>
                <osd fontSize="18" show="no" style="thumbnail" output="primary"/>
            </windowSwitcher></openbox_config>"#,
        );
        assert_eq!(osd_attrs.switcher_osd_font_size, Some(18.0));
        assert!(!osd_attrs.switcher_osd_show);
        assert_eq!(osd_attrs.switcher_osd_style, WindowSwitcherOsdStyle::Thumbnail);
        assert_eq!(osd_attrs.switcher_output_filter, WindowSwitcherOutputFilter::Primary);

        let osd_children = merge(
            r#"<openbox_config><windowSwitcher><osd>
                <show>no</show>
                <style>thumbnail</style>
                <output>focused</output>
                <fontsize>16</fontsize>
            </osd></windowSwitcher></openbox_config>"#,
        );
        assert!(!osd_children.switcher_osd_show);
        assert_eq!(osd_children.switcher_osd_style, WindowSwitcherOsdStyle::Thumbnail);
        assert_eq!(osd_children.switcher_output_filter, WindowSwitcherOutputFilter::Focused);
        assert_eq!(osd_children.switcher_osd_font_size, Some(16.0));
    }

    #[test]
    fn keyboard_section_layouts_defaults_and_bindings() {
        let keyboard = merge(
            r#"<openbox_config><keyboard>
                <repeatRate>40</repeatRate>
                <repeatDelay>250</repeatDelay>
                <layouts>
                    <layout code="de" short="D" name="Deutsch"/>
                    <layout name="fr"/>
                    <layout code="es" name="Spanish Custom"/>
                    <other code="pl"/>
                </layouts>
                <layoutSocket>/tmp/gefach-layout.sock</layoutSocket>
                <numlock>yes</numlock>
            </keyboard></openbox_config>"#,
        );
        assert_eq!(keyboard.repeat_rate, 40);
        assert_eq!(keyboard.repeat_delay, 250);
        assert_eq!(keyboard.keyboard_layouts.len(), 3);
        assert_eq!(keyboard.keyboard_layouts[0].code, "de");
        assert_eq!(keyboard.keyboard_layouts[0].short, "D");
        assert_eq!(keyboard.keyboard_layouts[0].name, "Deutsch");
        assert_eq!(keyboard.keyboard_layouts[1].code, "fr");
        assert_eq!(keyboard.keyboard_layouts[1].name, "French");
        assert_eq!(keyboard.keyboard_layouts[2].code, "es");
        assert_eq!(keyboard.keyboard_layouts[2].name, "Spanish Custom");
        assert_eq!(
            keyboard.layout_socket,
            Some(std::path::PathBuf::from("/tmp/gefach-layout.sock"))
        );
        assert_eq!(keyboard.numlock_enable, Some(true));
        let mut no_numlock = RcXml::default();
        no_numlock.keyboard_layouts.clear();
        no_numlock
            .merge_xml(
                "<openbox_config><keyboard><numlock>no</numlock></keyboard></openbox_config>",
            )
            .unwrap();
        assert_eq!(no_numlock.numlock_enable, Some(false));

        let blank_name = merge(
            r#"<openbox_config><keyboard><layouts><layout code="fr" name=" "/></layouts></keyboard></openbox_config>"#,
        );
        assert_eq!(blank_name.keyboard_layouts.len(), 1);
        assert_eq!(blank_name.keyboard_layouts[0].name, "French");

        let fallback_text = merge(
            r#"<openbox_config><keyboard><layouts>it<layout code="de"/></layouts></keyboard></openbox_config>"#,
        );
        assert_eq!(fallback_text.keyboard_layouts.len(), 1);
        assert_eq!(fallback_text.keyboard_layouts[0].code, "de");

        let custom_bind = merge(
            r#"<openbox_config><keyboard><keybind key="A"><action name="Close"/></keybind></keyboard></openbox_config>"#,
        );
        assert_eq!(custom_bind.keybinds.len(), 1);
        assert_eq!(custom_bind.keybinds[0].raw_spec, "A");

        let mut restored = RcXml::default();
        restored.keybinds.clear();
        restored
            .merge_xml("<openbox_config><keyboard><default/></keyboard></openbox_config>")
            .unwrap();
        assert_eq!(restored.keybinds.len(), default_keybinds().len());

        let keeps_defaults = merge(
            r#"<openbox_config><keyboard><repeatRate>30</repeatRate></keyboard></openbox_config>"#,
        );
        assert_eq!(keeps_defaults.keybinds.len(), default_keybinds().len());
    }

    #[test]
    fn mouse_section_scalars_contexts_retain_and_actions() {
        let scalars = merge(
            r#"<openbox_config><mouse>
                <doubleClickTime>300</doubleClickTime>
                <hideCursor>yes</hideCursor>
                <hideCursorDelay>1200</hideCursorDelay>
            </mouse></openbox_config>"#,
        );
        assert_eq!(scalars.doubleclick_time_ms, 300);
        assert!(scalars.hide_cursor);
        assert_eq!(scalars.hide_cursor_delay_ms, 1200);

        let mut restored = RcXml::default();
        restored.mousebinds.clear();
        restored.merge_xml("<openbox_config><mouse><default/></mouse></openbox_config>").unwrap();
        assert_eq!(restored.mousebinds.len(), default_mousebinds().len());

        let context_only = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Press" button="Left"><action name="Close"/></mousebind>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(context_only.mousebinds.len(), 1);
        assert_eq!(context_only.mousebinds[0].context, MouseContext::Root);
        assert_eq!(context_only.mousebinds[0].button, MouseButton::Left);
        assert_eq!(context_only.mousebinds[0].action, MouseAction::Press);

        let keep_defaults = merge(
            r#"<openbox_config><mouse><doubleClickTime>300</doubleClickTime></mouse></openbox_config>"#,
        );
        assert_eq!(keep_defaults.mousebinds.len(), default_mousebinds().len());

        let context_filter = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Press" button="Left"><action name="Close"/></mousebind>
                <other action="Press" button="Right"><action name="Exit"/></other>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(context_filter.mousebinds.len(), 1);
        assert_eq!(context_filter.mousebinds[0].button, MouseButton::Left);

        let scroll_and_press = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Scroll" direction="Left"><action name="Close"/></mousebind>
                <mousebind action="Press" button="Left"><action name="Exit"/></mousebind>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(scroll_and_press.mousebinds.len(), 2);
        assert_eq!(scroll_and_press.mousebinds[0].action, MouseAction::Scroll);
        assert_eq!(scroll_and_press.mousebinds[0].button, MouseButton::ScrollLeft);
        assert_eq!(scroll_and_press.mousebinds[1].action, MouseAction::Press);
        assert_eq!(scroll_and_press.mousebinds[1].button, MouseButton::Left);

        let replace = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Press" button="Left"><action name="Close"/></mousebind>
                <mousebind action="Press" button="Left"><action name="Exit"/></mousebind>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(replace.mousebinds.len(), 1);
        assert!(matches!(replace.mousebinds[0].actions.as_slice(), [Action::Exit]));

        let keep_different = |first: &str, second: &str| {
            merge(&format!(
                "<openbox_config><mouse><context name=\"Root\">{first}{second}</context></mouse></openbox_config>"
            ))
            .mousebinds
            .len()
        };
        let close = r#"<mousebind action="Press" button="Left"><action name="Close"/></mousebind>"#;
        let exit = r#"<mousebind action="Press" button="Left"><action name="Exit"/></mousebind>"#;
        // Different modifiers are preserved.
        assert_eq!(
            keep_different(
                r#"<mousebind action="Press" button="A-Left"><action name="Close"/></mousebind>"#,
                exit
            ),
            2
        );
        // Different buttons are preserved.
        assert_eq!(
            keep_different(
                r#"<mousebind action="Press" button="Right"><action name="Close"/></mousebind>"#,
                exit
            ),
            2
        );
        // Different actions are preserved.
        assert_eq!(
            keep_different(
                r#"<mousebind action="Click" button="Left"><action name="Close"/></mousebind>"#,
                exit
            ),
            2
        );
        let _ = close;

        let no_actions = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Press" button="Left"/>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(no_actions.mousebinds.len(), 0);

        let none_only = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Press" button="Left"><action name="none"/></mousebind>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(none_only.mousebinds.len(), 0);

        let none_plus = merge(
            r#"<openbox_config><mouse><context name="Root">
                <mousebind action="Press" button="Left">
                    <action name="none"/><action name="Close"/>
                </mousebind>
            </context></mouse></openbox_config>"#,
        );
        assert_eq!(none_plus.mousebinds.len(), 1);
        assert_eq!(none_plus.mousebinds[0].actions.len(), 2);
    }

    #[test]
    fn libinput_window_rules_and_outputs_sections() {
        let libinput = merge(
            r#"<openbox_config><libinput>
                <device category="touchpad">
                    <naturalScroll>yes</naturalScroll>
                    <tap>yes</tap>
                    <leftHanded>yes</leftHanded>
                    <middleEmulation>yes</middleEmulation>
                    <accelSpeed>0.5</accelSpeed>
                    <scrollMethod>twofinger</scrollMethod>
                    <accelProfile>adaptive</accelProfile>
                </device>
                <other category="bad"><tap>yes</tap></other>
                <device><accelSpeed>-2.5</accelSpeed></device>
            </libinput></openbox_config>"#,
        );
        assert_eq!(libinput.libinput_categories.len(), 2);
        let first = &libinput.libinput_categories[0];
        assert_eq!(first.name, "touchpad");
        assert_eq!(first.natural_scroll, Some(true));
        assert_eq!(first.tap, Some(true));
        assert_eq!(first.left_handed, Some(true));
        assert_eq!(first.middle_emulation, Some(true));
        assert_eq!(first.accel_speed, Some(500));
        assert_eq!(first.scroll_method.as_deref(), Some("twofinger"));
        assert_eq!(first.accel_profile.as_deref(), Some("adaptive"));
        assert_eq!(libinput.libinput_categories[1].name, "default");
        assert_eq!(libinput.libinput_categories[1].accel_speed, Some(-1000));

        let rule = |inner: &str| {
            merge(&format!("<openbox_config><windowRules>{inner}</windowRules></openbox_config>"))
        };
        let identifier_only = rule(
            r#"<windowRule identifier="app" serverDecoration="no"/><other identifier="bad" skipTaskbar="yes"/>"#,
        );
        assert_eq!(identifier_only.window_rules.len(), 1);
        assert_eq!(identifier_only.window_rules[0].server_decoration, Some(false));

        let title_only = rule(r#"<windowRule title="Win" skipTaskbar="yes"/>"#);
        assert_eq!(title_only.window_rules.len(), 1);
        assert_eq!(title_only.window_rules[0].skip_taskbar, Some(true));

        let ignore_only = rule(r#"<windowRule identifier="a" ignoreConfigureRequest="yes"/>"#);
        assert_eq!(ignore_only.window_rules.len(), 1);
        assert_eq!(ignore_only.window_rules[0].ignore_configure_request, Some(true));

        let fixed_only = rule(r#"<windowRule identifier="a" fixedPosition="yes"/>"#);
        assert_eq!(fixed_only.window_rules.len(), 1);
        assert_eq!(fixed_only.window_rules[0].fixed_position, Some(true));

        let action_only = rule(r#"<windowRule identifier="a"><action name="Close"/></windowRule>"#);
        assert_eq!(action_only.window_rules.len(), 1);
        assert_eq!(action_only.window_rules[0].actions.len(), 1);

        let empty_rule = rule(r#"<windowRule identifier="a"/>"#);
        assert!(empty_rule.window_rules.is_empty());

        let outputs = merge(
            r#"<openbox_config><outputs>
                <output name="DP-1" mode="1280x720@60" pos="10,20" transform="90" scale="2.0" primary="yes" enable="no"/>
                <output name="HDMI-1" scale="0.1"/>
                <output name="DP-2" scale="0.2"/>
                <other name="BAD"/>
                <output mode="no-name"/>
            </outputs></openbox_config>"#,
        );
        assert_eq!(outputs.outputs.len(), 3);
        let dp1 = &outputs.outputs[0];
        assert_eq!(dp1.name, "DP-1");
        assert_eq!(dp1.mode, Some((1280, 720, Some(60_000))));
        assert_eq!(dp1.pos, Some((10, 20)));
        assert_eq!(dp1.transform, OutputTransform::Rotate90);
        assert_eq!(dp1.scale, 2.0);
        assert!(dp1.primary);
        assert!(!dp1.enabled);
        assert_eq!(outputs.outputs[1].name, "HDMI-1");
        assert_eq!(outputs.outputs[1].scale, 1.0);
        assert_eq!(outputs.outputs[2].name, "DP-2");
        assert_eq!(outputs.outputs[2].scale, 0.2);
    }

    #[test]
    fn burn_and_dockapps_sections_edge_cases() {
        let burn = merge(
            r#"<openbox_config><burnMyWindow>
                <enable-on-open value=" ">yes</enable-on-open>
            </burnMyWindow></openbox_config>"#,
        );
        assert!(burn.burn_my_window_enable_on_open);

        let parsed = merge(
            r#"<openbox_config><dockapps enable="yes" size="80" pos="top-left" output="HDMI-1" resistance="4" gap="3" behavior="above">
                <dockapp name="gefach-dockapp-gfclock" fmt="%H"/>
            </dockapps></openbox_config>"#,
        );
        assert!(parsed.dockapps.enabled);
        assert_eq!(parsed.dockapps.size, 80);
        assert_eq!(parsed.dockapps.output.as_deref(), Some("HDMI-1"));
        assert_eq!(parsed.dockapps.resistance, 4);
        assert_eq!(parsed.dockapps.gap, 3);
        assert_eq!(parsed.dockapps.behavior, DockBehavior::Above);
        assert_eq!(parsed.dockapps.items.len(), 1);
        assert_eq!(parsed.dockapps.items[0].name, "gfclock");
        assert_eq!(parsed.dockapps.items[0].params, vec![("fmt".to_string(), "%H".to_string())]);
        assert_eq!(parsed.dockapps.docks.len(), 1);

        let mut panel = DockPanelConfig::default();
        let mut saw_enabled = false;
        apply_dock_setting(&mut panel, "enable", "no", &mut saw_enabled);
        assert!(!panel.enabled);
        assert!(saw_enabled);
        apply_dock_setting(&mut panel, "enabled", "yes", &mut saw_enabled);
        assert!(panel.enabled);
        apply_dock_setting(&mut panel, "output", "HDMI-1", &mut saw_enabled);
        assert_eq!(panel.output.as_deref(), Some("HDMI-1"));
        apply_dock_setting(&mut panel, "monitor", "", &mut saw_enabled);
        assert_eq!(panel.output, None);

        let outer_fallback = merge(
            r#"<openbox_config><dockapps><size value=" ">48</size><dockapp name="a"/></dockapps></openbox_config>"#,
        );
        assert_eq!(outer_fallback.dockapps.size, 48);
        assert_eq!(outer_fallback.dockapps.docks[0].size, 48);

        let dock_fallback = merge(
            r#"<openbox_config><dockapps><dock><size value=" ">48</size><dockapp name="a"/></dock></dockapps></openbox_config>"#,
        );
        assert_eq!(dock_fallback.dockapps.docks.len(), 1);
        assert_eq!(dock_fallback.dockapps.docks[0].size, 48);

        let both = merge(
            r#"<openbox_config><dockapps>
                <dock><dockapp name="a"/></dock>
                <dockapp name="b"/>
            </dockapps></openbox_config>"#,
        );
        assert_eq!(both.dockapps.docks.len(), 2);
        assert_eq!(both.dockapps.docks[0].items[0].name, "b");
        assert_eq!(both.dockapps.docks[1].items[0].name, "a");
        assert!(both.dockapps.enabled);

        let disabled_outer = merge(
            r#"<openbox_config><dockapps enabled="no"><dock><dockapp name="a"/></dock></dockapps></openbox_config>"#,
        );
        assert!(!disabled_outer.dockapps.enabled);

        let disabled_panel = merge(
            r#"<openbox_config><dockapps><dock enabled="no"><dockapp name="a"/></dock></dockapps></openbox_config>"#,
        );
        assert!(!disabled_panel.dockapps.enabled);

        let empty_panel =
            merge(r#"<openbox_config><dockapps><dock enabled="yes"/></dockapps></openbox_config>"#);
        assert!(!empty_panel.dockapps.enabled);

        let direct =
            merge(r#"<openbox_config><dockapps><dockapp name="a"/></dockapps></openbox_config>"#);
        assert!(direct.dockapps.enabled);
        assert_eq!(direct.dockapps.docks.len(), 1);

        let mut reparsed = RcXml::default();
        reparsed
            .merge_xml(
                r#"<openbox_config><dockapps><dockapp name="a"/></dockapps></openbox_config>"#,
            )
            .unwrap();
        reparsed
            .merge_xml(
                r#"<openbox_config><dockapps><size>48</size><gap>7</gap><resistance>5</resistance><output>DP-1</output><position>top-start</position><behavior>below</behavior></dockapps></openbox_config>"#,
            )
            .unwrap();
        assert_eq!(reparsed.dockapps.size, 48);
        assert_eq!(reparsed.dockapps.docks[0].size, 48);
        assert_eq!(reparsed.dockapps.docks[0].gap, 7);
        assert_eq!(reparsed.dockapps.docks[0].resistance, 5);
        assert_eq!(reparsed.dockapps.docks[0].output.as_deref(), Some("DP-1"));
        assert_eq!(reparsed.dockapps.docks[0].behavior, DockBehavior::Below);
        assert_eq!(reparsed.dockapps.docks[0].position.as_str(), "top-start");

        let mut explicit = RcXml::default();
        explicit
            .merge_xml(r#"<openbox_config><dockapps><dock><dockapp name="a"/></dock></dockapps></openbox_config>"#)
            .unwrap();
        assert_eq!(explicit.dockapps.items.len(), 0);
        let before = explicit.dockapps.docks[0].size;
        explicit
            .merge_xml(r#"<openbox_config><dockapps><size>48</size></dockapps></openbox_config>"#)
            .unwrap();
        assert_eq!(explicit.dockapps.size, 48);
        assert_eq!(explicit.dockapps.docks[0].size, before);

        let entry = merge(
            r#"<openbox_config><dockapps><dock><dockapp name="gfclock" fmt="%H">
                <param name="tz">UTC</param>
                <param name=" ">skip</param>
                <clock value=" ">12:30</clock>
                <empty>   </empty>
                <filled>ok</filled>
            </dockapp></dock></dockapps></openbox_config>"#,
        );
        let item = &entry.dockapps.docks[0].items[0];
        assert_eq!(item.name, "gfclock");
        let params: Vec<(&str, &str)> =
            item.params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            params,
            vec![("fmt", "%H"), ("tz", "UTC"), ("clock", "12:30"), ("filled", "ok")]
        );

        // parse_actions ignores non-action elements even when they carry a name attribute.
        let doc = Document::parse(
            r#"<root><action name="Exit"/><other name="Close"/><action name="none"/></root>"#,
        )
        .unwrap();
        let actions = parse_actions(doc.root_element());
        assert_eq!(actions, vec![Action::Exit, Action::None]);
    }

    #[test]
    fn pzdc_guard_section_defaults_overrides_and_aliases() {
        let defaults = RcXml::default();
        assert!(defaults.pzdc_guard_graceful_degradation);
        assert_eq!(defaults.pzdc_guard_retry_ms, DEFAULT_RETRY_MS);

        let parsed = merge(
            r#"<gefach_config><PZDCguard>
                <gracefulDegradation>no</gracefulDegradation>
                <retryMs>3500</retryMs>
            </PZDCguard></gefach_config>"#,
        );
        assert!(!parsed.pzdc_guard_graceful_degradation);
        assert_eq!(parsed.pzdc_guard_retry_ms, 3500);

        let alias = merge(
            r#"<gefach_config><pzdcGuard>
                <enabled>yes</enabled>
                <retryMs>1</retryMs>
            </pzdcGuard></gefach_config>"#,
        );
        assert!(alias.pzdc_guard_graceful_degradation);
        assert_eq!(alias.pzdc_guard_retry_ms, MIN_RETRY_MS);

        let clamp_hi = merge(
            r#"<gefach_config><pzdc-guard><retryMs>999999999</retryMs></pzdc-guard></gefach_config>"#,
        );
        assert_eq!(clamp_hi.pzdc_guard_retry_ms, MAX_RETRY_MS);
    }
}
