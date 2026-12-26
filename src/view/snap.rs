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
//! Edge snapping, region snapping, and magnetic edge resistance calculations.

use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::config::rcxml::{RcXml, RegionConfig};
use crate::view::ssd::SsdMetrics;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Maximize,
}

impl SnapEdge {
    pub fn from_direction(direction: &str) -> Option<Self> {
        match direction.trim().to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" | "top" => Some(Self::Top),
            "down" | "bottom" => Some(Self::Bottom),
            "top-left" | "topleft" => Some(Self::TopLeft),
            "top-right" | "topright" => Some(Self::TopRight),
            "bottom-left" | "bottomleft" => Some(Self::BottomLeft),
            "bottom-right" | "bottomright" => Some(Self::BottomRight),
            _ => None,
        }
    }

    pub fn combine(self, direction: &str) -> Self {
        let dir = direction.trim().to_ascii_lowercase();
        match (self, dir.as_str()) {
            (Self::Left, "up" | "top") | (Self::Top, "left") => Self::TopLeft,
            (Self::Left, "down" | "bottom") | (Self::Bottom, "left") => Self::BottomLeft,
            (Self::Right, "up" | "top") | (Self::Top, "right") => Self::TopRight,
            (Self::Right, "down" | "bottom") | (Self::Bottom, "right") => Self::BottomRight,
            (Self::TopLeft, "down" | "bottom") | (Self::BottomLeft, "up" | "top") => Self::Left,
            (Self::TopRight, "down" | "bottom") | (Self::BottomRight, "up" | "top") => Self::Right,
            (Self::TopLeft, "right") | (Self::TopRight, "left") => Self::Top,
            (Self::BottomLeft, "right") | (Self::BottomRight, "left") => Self::Bottom,
            _ => Self::from_direction(&dir).unwrap_or(self),
        }
    }
}

/// Compute the target outer frame rectangle for snapping to a screen edge/corner.
pub fn snap_outer_geometry(
    edge: SnapEdge,
    usable: Rectangle<i32, Logical>,
    gap: i32,
) -> Rectangle<i32, Logical> {
    let g = gap.max(0);
    let x = usable.loc.x + g;
    let y = usable.loc.y + g;
    let w = (usable.size.w - g * 2).max(100);
    let h = (usable.size.h - g * 2).max(100);
    let half_w = ((w - g) / 2).max(50);
    let half_h = ((h - g) / 2).max(50);

    match edge {
        SnapEdge::Maximize => Rectangle::new(Point::from((x, y)), Size::from((w, h))),
        SnapEdge::Left => Rectangle::new(Point::from((x, y)), Size::from((half_w, h))),
        SnapEdge::Right => {
            Rectangle::new(Point::from((x + w - half_w, y)), Size::from((half_w, h)))
        }
        SnapEdge::Top => Rectangle::new(Point::from((x, y)), Size::from((w, half_h))),
        SnapEdge::Bottom => {
            Rectangle::new(Point::from((x, y + h - half_h)), Size::from((w, half_h)))
        }
        SnapEdge::TopLeft => Rectangle::new(Point::from((x, y)), Size::from((half_w, half_h))),
        SnapEdge::TopRight => {
            Rectangle::new(Point::from((x + w - half_w, y)), Size::from((half_w, half_h)))
        }
        SnapEdge::BottomLeft => {
            Rectangle::new(Point::from((x, y + h - half_h)), Size::from((half_w, half_h)))
        }
        SnapEdge::BottomRight => Rectangle::new(
            Point::from((x + w - half_w, y + h - half_h)),
            Size::from((half_w, half_h)),
        ),
    }
}

/// Convert an outer frame rect into a client-content rect given SSD metrics.
pub fn outer_to_client_rect(
    outer: Rectangle<i32, Logical>,
    metrics: SsdMetrics,
) -> Rectangle<i32, Logical> {
    Rectangle::new(
        Point::from((
            outer.loc.x + metrics.border_width,
            outer.loc.y + metrics.border_width + metrics.titlebar_height,
        )),
        Size::from((
            (outer.size.w - metrics.border_width * 2).max(1),
            (outer.size.h - metrics.border_width * 2 - metrics.titlebar_height).max(1),
        )),
    )
}

/// Compute outer rectangle for a percent-based `<region>` on the given usable area.
pub fn region_outer_geometry(
    region: &RegionConfig,
    usable: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let x = usable.loc.x + ((usable.size.w as f32 * region.x_percent) / 100.0).round() as i32;
    let y = usable.loc.y + ((usable.size.h as f32 * region.y_percent) / 100.0).round() as i32;
    let w = ((usable.size.w as f32 * region.width_percent) / 100.0).round().max(50.0) as i32;
    let h = ((usable.size.h as f32 * region.height_percent) / 100.0).round().max(50.0) as i32;
    Rectangle::new(Point::from((x, y)), Size::from((w, h)))
}

/// Detect whether the pointer is inside a snap edge trigger zone during interactive window move.
pub fn detect_snap_edge(
    cursor: Point<f64, Logical>,
    usable: Rectangle<i32, Logical>,
    rc: &RcXml,
) -> Option<SnapEdge> {
    let range = rc.snap_range_outer;
    if range <= 0 {
        return None;
    }
    let cr = rc.snap_corner_range.max(range);
    let left = usable.loc.x as f64;
    let right = (usable.loc.x + usable.size.w) as f64;
    let top = usable.loc.y as f64;
    let bottom = (usable.loc.y + usable.size.h) as f64;

    if cursor.x <= left + range as f64 {
        if cursor.y <= top + cr as f64 {
            return Some(SnapEdge::TopLeft);
        } else if cursor.y >= bottom - cr as f64 {
            return Some(SnapEdge::BottomLeft);
        }
        return Some(SnapEdge::Left);
    }
    if cursor.x >= right - range as f64 {
        if cursor.y <= top + cr as f64 {
            return Some(SnapEdge::TopRight);
        } else if cursor.y >= bottom - cr as f64 {
            return Some(SnapEdge::BottomRight);
        }
        return Some(SnapEdge::Right);
    }
    if cursor.y <= top + range as f64 {
        return Some(if rc.snap_top_maximize {
            SnapEdge::Maximize
        } else {
            SnapEdge::Top
        });
    }
    if cursor.y >= bottom - range as f64 {
        return Some(SnapEdge::Bottom);
    }
    None
}

/// Apply screen-edge magnetic resistance when moving a window outer rect.
pub fn apply_screen_edge_resistance(
    proposed_outer: Rectangle<i32, Logical>,
    usable: Rectangle<i32, Logical>,
    strength: i32,
) -> Point<i32, Logical> {
    if strength <= 0 {
        return proposed_outer.loc;
    }
    let mut x = proposed_outer.loc.x;
    let mut y = proposed_outer.loc.y;
    let right = x + proposed_outer.size.w;
    let bottom = y + proposed_outer.size.h;
    let u_left = usable.loc.x;
    let u_top = usable.loc.y;
    let u_right = u_left + usable.size.w;
    let u_bottom = u_top + usable.size.h;

    if (x - u_left).abs() <= strength {
        x = u_left;
    } else if (right - u_right).abs() <= strength {
        x = u_right - proposed_outer.size.w;
    }

    if (y - u_top).abs() <= strength {
        y = u_top;
    } else if (bottom - u_bottom).abs() <= strength {
        y = u_bottom - proposed_outer.size.h;
    }

    Point::from((x, y))
}
