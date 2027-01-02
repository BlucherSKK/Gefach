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
//! Configuration types for the `<dockapps>` block in `rc.xml`.

pub const DEFAULT_DOCKAPP_SIZE: i32 = 64;
pub const MIN_DOCKAPP_SIZE: i32 = 24;
pub const MAX_DOCKAPP_SIZE: i32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DockEdge {
    Top,
    Bottom,
    Left,
    #[default]
    Right,
}

impl DockEdge {
    pub fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DockAnchor {
    Start,
    Quarter,
    #[default]
    Center,
    ThreeQuarters,
    End,
}

/// One of the 20 dock positions: 4 side centers + 8 quarter/three-quarter + 8 start/end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DockPosition {
    pub edge: DockEdge,
    pub anchor: DockAnchor,
}

impl Default for DockPosition {
    fn default() -> Self {
        Self {
            edge: DockEdge::Right,
            anchor: DockAnchor::Center,
        }
    }
}

impl DockPosition {
    pub const ALL: [Self; 20] = [
        // 4 middle positions
        Self {
            edge: DockEdge::Top,
            anchor: DockAnchor::Center,
        },
        Self {
            edge: DockEdge::Bottom,
            anchor: DockAnchor::Center,
        },
        Self {
            edge: DockEdge::Left,
            anchor: DockAnchor::Center,
        },
        Self {
            edge: DockEdge::Right,
            anchor: DockAnchor::Center,
        },
        // 8 quarter / three-quarter positions
        Self {
            edge: DockEdge::Top,
            anchor: DockAnchor::Quarter,
        },
        Self {
            edge: DockEdge::Top,
            anchor: DockAnchor::ThreeQuarters,
        },
        Self {
            edge: DockEdge::Bottom,
            anchor: DockAnchor::Quarter,
        },
        Self {
            edge: DockEdge::Bottom,
            anchor: DockAnchor::ThreeQuarters,
        },
        Self {
            edge: DockEdge::Left,
            anchor: DockAnchor::Quarter,
        },
        Self {
            edge: DockEdge::Left,
            anchor: DockAnchor::ThreeQuarters,
        },
        Self {
            edge: DockEdge::Right,
            anchor: DockAnchor::Quarter,
        },
        Self {
            edge: DockEdge::Right,
            anchor: DockAnchor::ThreeQuarters,
        },
        // 8 start / end positions
        Self {
            edge: DockEdge::Top,
            anchor: DockAnchor::Start,
        },
        Self {
            edge: DockEdge::Top,
            anchor: DockAnchor::End,
        },
        Self {
            edge: DockEdge::Bottom,
            anchor: DockAnchor::Start,
        },
        Self {
            edge: DockEdge::Bottom,
            anchor: DockAnchor::End,
        },
        Self {
            edge: DockEdge::Left,
            anchor: DockAnchor::Start,
        },
        Self {
            edge: DockEdge::Left,
            anchor: DockAnchor::End,
        },
        Self {
            edge: DockEdge::Right,
            anchor: DockAnchor::Start,
        },
        Self {
            edge: DockEdge::Right,
            anchor: DockAnchor::End,
        },
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
        let (edge_str, anchor_str) = match norm.split_once('-') {
            Some((e, a)) => (e, a),
            None => (norm.as_str(), "center"),
        };
        let edge = match edge_str {
            "top" | "up" => DockEdge::Top,
            "bottom" | "down" => DockEdge::Bottom,
            "left" => DockEdge::Left,
            "right" => DockEdge::Right,
            _ => return None,
        };
        let anchor = match anchor_str {
            "center" | "middle" | "mid" => DockAnchor::Center,
            "quarter" | "1/4" | "25" | "q1" | "one-quarter" => DockAnchor::Quarter,
            "three-quarters" | "threequarters" | "3/4" | "75" | "q3" | "three-quarter" => {
                DockAnchor::ThreeQuarters
            }
            "start" | "begin" => DockAnchor::Start,
            "end" => DockAnchor::End,
            "left" if edge.is_horizontal() => DockAnchor::Start,
            "right" if edge.is_horizontal() => DockAnchor::End,
            "top" | "up" if !edge.is_horizontal() => DockAnchor::Start,
            "bottom" | "down" if !edge.is_horizontal() => DockAnchor::End,
            _ => return None,
        };
        Some(Self {
            edge,
            anchor,
        })
    }

    pub fn as_str(self) -> &'static str {
        match (self.edge, self.anchor) {
            (DockEdge::Top, DockAnchor::Start) => "top-start",
            (DockEdge::Top, DockAnchor::Quarter) => "top-quarter",
            (DockEdge::Top, DockAnchor::Center) => "top-center",
            (DockEdge::Top, DockAnchor::ThreeQuarters) => "top-three-quarters",
            (DockEdge::Top, DockAnchor::End) => "top-end",
            (DockEdge::Bottom, DockAnchor::Start) => "bottom-start",
            (DockEdge::Bottom, DockAnchor::Quarter) => "bottom-quarter",
            (DockEdge::Bottom, DockAnchor::Center) => "bottom-center",
            (DockEdge::Bottom, DockAnchor::ThreeQuarters) => "bottom-three-quarters",
            (DockEdge::Bottom, DockAnchor::End) => "bottom-end",
            (DockEdge::Left, DockAnchor::Start) => "left-start",
            (DockEdge::Left, DockAnchor::Quarter) => "left-quarter",
            (DockEdge::Left, DockAnchor::Center) => "left-center",
            (DockEdge::Left, DockAnchor::ThreeQuarters) => "left-three-quarters",
            (DockEdge::Left, DockAnchor::End) => "left-end",
            (DockEdge::Right, DockAnchor::Start) => "right-start",
            (DockEdge::Right, DockAnchor::Quarter) => "right-quarter",
            (DockEdge::Right, DockAnchor::Center) => "right-center",
            (DockEdge::Right, DockAnchor::ThreeQuarters) => "right-three-quarters",
            (DockEdge::Right, DockAnchor::End) => "right-end",
        }
    }
}

/// Normalize a dockapp module name (`gefach-dockapp-gfclock` -> `gfclock`, `gfsreensaver` -> `gfscreensaver`).
pub fn normalize_dockapp_name(raw: &str) -> String {
    let mut name = raw.trim().to_ascii_lowercase();
    if let Some(stripped) = name.strip_prefix("gefach-dockapp-") {
        name = stripped.to_string();
    }
    if name == "gfsreensaver" {
        return "gfscreensaver".to_string();
    }
    name
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockappEntryConfig {
    pub name: String,
    pub params: Vec<(String, String)>,
}

/// How the dock shares the screen with windows.
///
/// `Reserve` keeps today's edge inset (`size + resistance`) and asks windows to
/// clear it. `ReserveBelowFullscreen` and `ReserveBelowFocusedFullscreen` keep
/// reserving edge space, but drop the dock below windows while a fullscreen
/// window is open on its monitor (either always or only while focused).
/// `Below` and `Above` do not reserve space: the dock is painted under or over
/// windows and does not move them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockBehavior {
    #[default]
    Reserve,
    ReserveBelowFullscreen,
    ReserveBelowFocusedFullscreen,
    Below,
    Above,
}

impl DockBehavior {
    /// Words only. Numeric `1` / `2` / `3` are not accepted.
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
        match norm.as_str() {
            "reserve" | "resist" | "resize" | "windows" | "default" => Some(Self::Reserve),
            "reserve-below-fullscreen"
            | "below-fullscreen"
            | "under-fullscreen"
            | "fullscreen-below"
            | "reserve-under-fullscreen" => Some(Self::ReserveBelowFullscreen),
            "reserve-below-focused-fullscreen"
            | "below-focused-fullscreen"
            | "under-focused-fullscreen"
            | "focused-fullscreen-below"
            | "reserve-under-focused-fullscreen"
            | "reserve-below-active-fullscreen"
            | "below-active-fullscreen" => Some(Self::ReserveBelowFocusedFullscreen),
            "below" | "under" | "bottom" => Some(Self::Below),
            "above" | "over" | "top" => Some(Self::Above),
            _ => None,
        }
    }

    pub fn reserves(self) -> bool {
        matches!(
            self,
            Self::Reserve | Self::ReserveBelowFullscreen | Self::ReserveBelowFocusedFullscreen
        )
    }

    /// `Below` paints under windows. The other modes paint over them when no fullscreen overrides.
    pub fn draws_above(self) -> bool {
        !matches!(self, Self::Below)
    }

    pub fn draws_above_with_fullscreen(
        self,
        has_fullscreen: bool,
        has_focused_fullscreen: bool,
    ) -> bool {
        match self {
            Self::Below => false,
            Self::Reserve | Self::Above => true,
            Self::ReserveBelowFullscreen => !has_fullscreen,
            Self::ReserveBelowFocusedFullscreen => !has_focused_fullscreen,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockPanelConfig {
    pub enabled: bool,
    pub size: i32,
    pub position: DockPosition,
    pub output: Option<String>,
    pub resistance: i32,
    pub gap: i32,
    pub behavior: DockBehavior,
    pub items: Vec<DockappEntryConfig>,
}

impl Default for DockPanelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            size: DEFAULT_DOCKAPP_SIZE,
            position: DockPosition::default(),
            output: None,
            resistance: 0,
            gap: 0,
            behavior: DockBehavior::Reserve,
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockappsConfig {
    pub enabled: bool,
    pub size: i32,
    pub position: DockPosition,
    pub output: Option<String>,
    pub resistance: i32,
    pub gap: i32,
    pub behavior: DockBehavior,
    pub items: Vec<DockappEntryConfig>,
    pub docks: Vec<DockPanelConfig>,
}

impl Default for DockappsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            size: DEFAULT_DOCKAPP_SIZE,
            position: DockPosition::default(),
            output: None,
            resistance: 0,
            gap: 0,
            behavior: DockBehavior::Reserve,
            items: Vec::new(),
            docks: Vec::new(),
        }
    }
}

impl DockappsConfig {
    pub fn resolved_docks(&self) -> Vec<DockPanelConfig> {
        if !self.enabled {
            return Vec::new();
        }
        if !self.docks.is_empty() {
            return self
                .docks
                .iter()
                .filter(|d| d.enabled && !d.items.is_empty())
                .cloned()
                .collect();
        }
        if !self.items.is_empty() {
            return vec![DockPanelConfig {
                enabled: true,
                size: self.size,
                position: self.position,
                output: self.output.clone(),
                resistance: self.resistance,
                gap: self.gap,
                behavior: self.behavior,
                items: self.items.clone(),
            }];
        }
        Vec::new()
    }
}
