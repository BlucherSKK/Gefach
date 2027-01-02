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

use std::time::{Duration, Instant};

use crate::types::{Logical, Point, Rectangle, Size};

use crate::config::rcxml::{RcXml, RegionConfig};
use crate::view::ssd::SsdMetrics;

pub const DEFAULT_SNAP_OVERLAY_ANIMATION_MS: u64 = 200;
pub const MAX_SNAP_OVERLAY_ANIMATION_MS: u64 = 10_000;
pub const DEFAULT_SNAP_OVERLAY_CURVE: CubicBezier = CubicBezier::new(0.5, 0.2, 0.8, 0.5);

/// CSS `cubic-bezier(x1, y1, x2, y2)` easing curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezier {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl Default for CubicBezier {
    fn default() -> Self {
        DEFAULT_SNAP_OVERLAY_CURVE
    }
}

impl CubicBezier {
    pub const fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self {
            x1,
            y1,
            x2,
            y2,
        }
    }

    /// Parse `cubic-bezier(x1, y1, x2, y2)` (case-insensitive) or bare `x1, y1, x2, y2`.
    /// Requires 4 finite floats with `x1` and `x2` inside `[0.0, 1.0]`.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let inner = if let Some((prefix, rest)) = s.split_once('(') {
            if !prefix.trim().eq_ignore_ascii_case("cubic-bezier") {
                return None;
            }
            rest.strip_suffix(')')?
        } else {
            s
        };
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() != 4 {
            return None;
        }
        let x1: f64 = parts[0].parse().ok()?;
        let y1: f64 = parts[1].parse().ok()?;
        let x2: f64 = parts[2].parse().ok()?;
        let y2: f64 = parts[3].parse().ok()?;
        if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
            return None;
        }
        if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
            return None;
        }
        Some(Self::new(x1, y1, x2, y2))
    }

    fn sample_x(self, u: f64) -> f64 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * self.x1 + 3.0 * inv * u * u * self.x2 + u * u * u
    }

    fn sample_y(self, u: f64) -> f64 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * self.y1 + 3.0 * inv * u * u * self.y2 + u * u * u
    }

    /// Evaluate the easing curve at normalized time `t`.
    pub fn eval(self, t: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        let mut lo = 0.0;
        let mut hi = 1.0;
        let mut mid = 0.5;
        for _ in 0..32 {
            if self.sample_x(mid) < t {
                lo = mid;
            } else {
                hi = mid;
            }
            mid = 0.5 * (lo + hi);
        }
        self.sample_y(mid)
    }
}

/// Place a rectangle of `size` anchored to the midpoint of `edge` (or its corner) inside `target`.
pub fn anchored_snap_rect(
    edge: SnapEdge,
    target: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let tx = target.loc.x;
    let ty = target.loc.y;
    let tw = target.size.w;
    let th = target.size.h;
    let w = size.w;
    let h = size.h;
    let (x, y) = match edge {
        SnapEdge::Left => (tx, ty + (th - h) / 2),
        SnapEdge::Right => (tx + tw - w, ty + (th - h) / 2),
        SnapEdge::Top | SnapEdge::Maximize => (tx + (tw - w) / 2, ty),
        SnapEdge::Bottom => (tx + (tw - w) / 2, ty + th - h),
        SnapEdge::TopLeft => (tx, ty),
        SnapEdge::TopRight => (tx + tw - w, ty),
        SnapEdge::BottomLeft => (tx, ty + th - h),
        SnapEdge::BottomRight => (tx + tw - w, ty + th - h),
    };
    Rectangle::new(Point::from((x, y)), size)
}

/// Active snap preview overlay together with its appear-animation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapPreview {
    pub edge: SnapEdge,
    pub target: Rectangle<i32, Logical>,
    pub started_at: Instant,
    pub animation_done: bool,
}

impl SnapPreview {
    pub fn start(
        edge: SnapEdge,
        target: Rectangle<i32, Logical>,
        now: Instant,
        rc: &RcXml,
    ) -> Self {
        let animation_done =
            !rc.snap_overlay_animation_enabled || rc.snap_overlay_animation_duration_ms == 0;
        Self {
            edge,
            target,
            started_at: now,
            animation_done,
        }
    }

    pub fn settled(edge: SnapEdge, target: Rectangle<i32, Logical>) -> Self {
        Self {
            edge,
            target,
            started_at: Instant::now(),
            animation_done: true,
        }
    }

    /// Return `(rect, opacity_scale, still_animating)` at `now`.
    pub fn frame_at(&self, now: Instant, rc: &RcXml) -> (Rectangle<i32, Logical>, f32, bool) {
        if self.animation_done
            || !rc.snap_overlay_animation_enabled
            || rc.snap_overlay_animation_duration_ms == 0
        {
            return (self.target, 1.0, false);
        }
        let elapsed = now.saturating_duration_since(self.started_at);
        let dur = Duration::from_millis(rc.snap_overlay_animation_duration_ms);
        if elapsed >= dur {
            return (self.target, 1.0, false);
        }
        let t = (elapsed.as_secs_f64() / dur.as_secs_f64()).clamp(0.0, 1.0);
        let p = rc.snap_overlay_animation_curve.eval(t);
        let scale = (0.5 + 0.5 * p).max(0.01);
        let w = ((self.target.size.w as f64) * scale).round().max(1.0) as i32;
        let h = ((self.target.size.h as f64) * scale).round().max(1.0) as i32;
        let rect = anchored_snap_rect(self.edge, self.target, Size::from((w, h)));
        let alpha = (p as f32).clamp(0.0, 1.0);
        (rect, alpha, true)
    }
}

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

/// Per-edge magnetic screen resistance strengths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EdgeResistance {
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

impl EdgeResistance {
    pub const fn uniform(strength: i32) -> Self {
        Self {
            left: strength,
            right: strength,
            top: strength,
            bottom: strength,
        }
    }
}

/// Apply per-edge screen-edge magnetic resistance when moving a window outer rect.
pub fn apply_screen_edge_resistance_per_edge(
    proposed_outer: Rectangle<i32, Logical>,
    usable: Rectangle<i32, Logical>,
    strength: EdgeResistance,
) -> Point<i32, Logical> {
    let mut x = proposed_outer.loc.x;
    let mut y = proposed_outer.loc.y;
    let right = x + proposed_outer.size.w;
    let bottom = y + proposed_outer.size.h;
    let u_left = usable.loc.x;
    let u_top = usable.loc.y;
    let u_right = u_left + usable.size.w;
    let u_bottom = u_top + usable.size.h;

    // Relaxing `> 0` to `>= 0` is equivalent: a zero-strength edge only
    // matches when already aligned, and snapping it returns the same coordinate.
    if strength.left > 0 && (x - u_left).abs() <= strength.left {
        x = u_left;
    } else if strength.right > 0 && (right - u_right).abs() <= strength.right {
        x = u_right - proposed_outer.size.w;
    }

    if strength.top > 0 && (y - u_top).abs() <= strength.top {
        y = u_top;
    } else if strength.bottom > 0 && (bottom - u_bottom).abs() <= strength.bottom {
        y = u_bottom - proposed_outer.size.h;
    }

    Point::from((x, y))
}

/// Apply screen-edge magnetic resistance when moving a window outer rect.
pub fn apply_screen_edge_resistance(
    proposed_outer: Rectangle<i32, Logical>,
    usable: Rectangle<i32, Logical>,
    strength: i32,
) -> Point<i32, Logical> {
    apply_screen_edge_resistance_per_edge(proposed_outer, usable, EdgeResistance::uniform(strength))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new(Point::from((x, y)), Size::from((w, h)))
    }

    #[test]
    fn snap_edge_from_direction_and_combine() {
        let valid = [
            (" left ", SnapEdge::Left),
            ("RIGHT", SnapEdge::Right),
            ("up", SnapEdge::Top),
            (" Top ", SnapEdge::Top),
            ("down", SnapEdge::Bottom),
            ("Bottom", SnapEdge::Bottom),
            ("top-left", SnapEdge::TopLeft),
            ("TopLeft", SnapEdge::TopLeft),
            ("top-right", SnapEdge::TopRight),
            ("topright", SnapEdge::TopRight),
            ("bottom-left", SnapEdge::BottomLeft),
            ("bottomleft", SnapEdge::BottomLeft),
            ("bottom-right", SnapEdge::BottomRight),
            ("bottomright", SnapEdge::BottomRight),
        ];
        for (input, expected) in valid {
            assert_eq!(SnapEdge::from_direction(input), Some(expected), "{input:?}");
        }
        for invalid in ["", "center", "diagonal", "maximize"] {
            assert_eq!(SnapEdge::from_direction(invalid), None, "{invalid:?}");
        }

        // All 8 combine arms (both directions in each or-pattern)
        assert_eq!(SnapEdge::Left.combine("up"), SnapEdge::TopLeft);
        assert_eq!(SnapEdge::Left.combine("top"), SnapEdge::TopLeft);
        assert_eq!(SnapEdge::Top.combine("left"), SnapEdge::TopLeft);

        assert_eq!(SnapEdge::Left.combine("down"), SnapEdge::BottomLeft);
        assert_eq!(SnapEdge::Left.combine("bottom"), SnapEdge::BottomLeft);
        assert_eq!(SnapEdge::Bottom.combine("left"), SnapEdge::BottomLeft);

        assert_eq!(SnapEdge::Right.combine("up"), SnapEdge::TopRight);
        assert_eq!(SnapEdge::Right.combine("top"), SnapEdge::TopRight);
        assert_eq!(SnapEdge::Top.combine("right"), SnapEdge::TopRight);

        assert_eq!(SnapEdge::Right.combine("down"), SnapEdge::BottomRight);
        assert_eq!(SnapEdge::Right.combine("bottom"), SnapEdge::BottomRight);
        assert_eq!(SnapEdge::Bottom.combine("right"), SnapEdge::BottomRight);

        assert_eq!(SnapEdge::TopLeft.combine("down"), SnapEdge::Left);
        assert_eq!(SnapEdge::TopLeft.combine("bottom"), SnapEdge::Left);
        assert_eq!(SnapEdge::BottomLeft.combine("up"), SnapEdge::Left);
        assert_eq!(SnapEdge::BottomLeft.combine("top"), SnapEdge::Left);

        assert_eq!(SnapEdge::TopRight.combine("down"), SnapEdge::Right);
        assert_eq!(SnapEdge::TopRight.combine("bottom"), SnapEdge::Right);
        assert_eq!(SnapEdge::BottomRight.combine("up"), SnapEdge::Right);
        assert_eq!(SnapEdge::BottomRight.combine("top"), SnapEdge::Right);

        assert_eq!(SnapEdge::TopLeft.combine("right"), SnapEdge::Top);
        assert_eq!(SnapEdge::TopRight.combine("left"), SnapEdge::Top);

        assert_eq!(SnapEdge::BottomLeft.combine("right"), SnapEdge::Bottom);
        assert_eq!(SnapEdge::BottomRight.combine("left"), SnapEdge::Bottom);

        // Fallback to from_direction, then self
        assert_eq!(SnapEdge::Left.combine(" RIGHT "), SnapEdge::Right);
        assert_eq!(SnapEdge::TopRight.combine("bogus"), SnapEdge::TopRight);
    }

    #[test]
    fn snap_outer_geometry_all_edges_and_clamping() {
        let usable = rect(50, 80, 1000, 600);
        // gap = 10 -> x=60, y=90, w=980, h=580, half_w=485, half_h=285
        let cases = [
            (SnapEdge::Maximize, rect(60, 90, 980, 580)),
            (SnapEdge::Left, rect(60, 90, 485, 580)),
            (SnapEdge::Right, rect(555, 90, 485, 580)),
            (SnapEdge::Top, rect(60, 90, 980, 285)),
            (SnapEdge::Bottom, rect(60, 385, 980, 285)),
            (SnapEdge::TopLeft, rect(60, 90, 485, 285)),
            (SnapEdge::TopRight, rect(555, 90, 485, 285)),
            (SnapEdge::BottomLeft, rect(60, 385, 485, 285)),
            (SnapEdge::BottomRight, rect(555, 385, 485, 285)),
        ];
        for (edge, expected) in cases {
            assert_eq!(snap_outer_geometry(edge, usable, 10), expected, "{edge:?}");
        }

        // Negative gap clamped to 0
        assert_eq!(
            snap_outer_geometry(SnapEdge::Maximize, usable, -20),
            snap_outer_geometry(SnapEdge::Maximize, usable, 0)
        );
        assert_eq!(snap_outer_geometry(SnapEdge::Maximize, usable, -20), usable);

        // Tiny usable clamps w/h to 100 and half_w/half_h to 50
        let tiny = rect(10, 20, 80, 80);
        assert_eq!(snap_outer_geometry(SnapEdge::Maximize, tiny, 10), rect(20, 30, 100, 100));
        assert_eq!(snap_outer_geometry(SnapEdge::TopLeft, tiny, 10), rect(20, 30, 50, 50));
    }

    #[test]
    fn outer_to_client_and_region_geometry() {
        let metrics = SsdMetrics {
            border_width: 5,
            titlebar_height: 30,
            hit_margin: 9,
            corner_range: 18,
        };
        assert_eq!(
            outer_to_client_rect(rect(100, 200, 400, 300), metrics),
            rect(105, 235, 390, 260)
        );
        assert_eq!(outer_to_client_rect(rect(100, 200, 4, 10), metrics), rect(105, 235, 1, 1));

        let usable = rect(50, 80, 1000, 600);
        let region = RegionConfig {
            name: "r".into(),
            x_percent: 10.0,
            y_percent: 25.0,
            width_percent: 40.0,
            height_percent: 50.0,
        };
        assert_eq!(region_outer_geometry(&region, usable), rect(150, 230, 400, 300));

        let tiny = RegionConfig {
            name: "tiny".into(),
            x_percent: 0.0,
            y_percent: 0.0,
            width_percent: 1.0,
            height_percent: 1.0,
        };
        assert_eq!(region_outer_geometry(&tiny, usable), rect(50, 80, 50, 50));
    }

    #[test]
    fn detect_snap_edge_all_zones_and_boundaries() {
        let usable = rect(100, 50, 800, 600); // right=900, bottom=650
        let mut rc = RcXml::default();
        rc.snap_range_outer = 0;
        rc.snap_corner_range = 30;
        rc.snap_top_maximize = true;
        assert_eq!(detect_snap_edge(Point::from((100.0, 50.0)), usable, &rc), None);

        rc.snap_range_outer = -5;
        assert_eq!(detect_snap_edge(Point::from((100.0, 50.0)), usable, &rc), None);

        rc.snap_range_outer = 10;
        // Straight edges + exact boundaries (<= and >=)
        assert_eq!(
            detect_snap_edge(Point::from((110.0, 350.0)), usable, &rc),
            Some(SnapEdge::Left)
        );
        assert_eq!(detect_snap_edge(Point::from((110.5, 350.0)), usable, &rc), None);

        assert_eq!(
            detect_snap_edge(Point::from((890.0, 350.0)), usable, &rc),
            Some(SnapEdge::Right)
        );
        assert_eq!(detect_snap_edge(Point::from((889.5, 350.0)), usable, &rc), None);

        assert_eq!(
            detect_snap_edge(Point::from((500.0, 60.0)), usable, &rc),
            Some(SnapEdge::Maximize)
        );
        assert_eq!(detect_snap_edge(Point::from((500.0, 60.5)), usable, &rc), None);

        rc.snap_top_maximize = false;
        assert_eq!(detect_snap_edge(Point::from((500.0, 60.0)), usable, &rc), Some(SnapEdge::Top));

        assert_eq!(
            detect_snap_edge(Point::from((500.0, 640.0)), usable, &rc),
            Some(SnapEdge::Bottom)
        );
        assert_eq!(detect_snap_edge(Point::from((500.0, 639.5)), usable, &rc), None);

        // Corners at exact boundary + 0.5px past corner_range -> straight edge
        assert_eq!(
            detect_snap_edge(Point::from((110.0, 80.0)), usable, &rc),
            Some(SnapEdge::TopLeft)
        );
        assert_eq!(detect_snap_edge(Point::from((110.0, 80.5)), usable, &rc), Some(SnapEdge::Left));
        assert_eq!(
            detect_snap_edge(Point::from((110.0, 620.0)), usable, &rc),
            Some(SnapEdge::BottomLeft)
        );
        assert_eq!(
            detect_snap_edge(Point::from((110.0, 619.5)), usable, &rc),
            Some(SnapEdge::Left)
        );
        assert_eq!(
            detect_snap_edge(Point::from((890.0, 80.0)), usable, &rc),
            Some(SnapEdge::TopRight)
        );
        assert_eq!(
            detect_snap_edge(Point::from((890.0, 80.5)), usable, &rc),
            Some(SnapEdge::Right)
        );
        assert_eq!(
            detect_snap_edge(Point::from((890.0, 620.0)), usable, &rc),
            Some(SnapEdge::BottomRight)
        );
        assert_eq!(
            detect_snap_edge(Point::from((890.0, 619.5)), usable, &rc),
            Some(SnapEdge::Right)
        );

        // snap_corner_range < snap_range_outer uses max(corner, range)
        rc.snap_corner_range = 5;
        assert_eq!(
            detect_snap_edge(Point::from((105.0, 58.0)), usable, &rc),
            Some(SnapEdge::TopLeft)
        );
        assert_eq!(detect_snap_edge(Point::from((105.0, 60.5)), usable, &rc), Some(SnapEdge::Left));

        assert_eq!(detect_snap_edge(Point::from((500.0, 350.0)), usable, &rc), None);
    }

    #[test]
    fn apply_screen_edge_resistance_all_edges() {
        let usable = rect(100, 50, 800, 600); // right=900, bottom=650
        let size = Size::from((200, 150));
        let prop = |x: i32, y: i32| Rectangle::new(Point::from((x, y)), size);

        assert_eq!(apply_screen_edge_resistance(prop(105, 55), usable, 0), Point::from((105, 55)));
        assert_eq!(apply_screen_edge_resistance(prop(105, 55), usable, -5), Point::from((105, 55)));

        // Left edge (100)
        assert_eq!(
            apply_screen_edge_resistance(prop(120, 300), usable, 20),
            Point::from((100, 300))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(80, 300), usable, 20),
            Point::from((100, 300))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(121, 300), usable, 20),
            Point::from((121, 300))
        );
        assert_eq!(apply_screen_edge_resistance(prop(79, 300), usable, 20), Point::from((79, 300)));

        // Right edge (900 - 200 = 700)
        assert_eq!(
            apply_screen_edge_resistance(prop(720, 300), usable, 20),
            Point::from((700, 300))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(680, 300), usable, 20),
            Point::from((700, 300))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(721, 300), usable, 20),
            Point::from((721, 300))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(679, 300), usable, 20),
            Point::from((679, 300))
        );

        // Top edge (50)
        assert_eq!(apply_screen_edge_resistance(prop(300, 70), usable, 20), Point::from((300, 50)));
        assert_eq!(apply_screen_edge_resistance(prop(300, 30), usable, 20), Point::from((300, 50)));
        assert_eq!(apply_screen_edge_resistance(prop(300, 71), usable, 20), Point::from((300, 71)));
        assert_eq!(apply_screen_edge_resistance(prop(300, 29), usable, 20), Point::from((300, 29)));

        // Bottom edge (650 - 150 = 500)
        assert_eq!(
            apply_screen_edge_resistance(prop(300, 520), usable, 20),
            Point::from((300, 500))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(300, 480), usable, 20),
            Point::from((300, 500))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(300, 521), usable, 20),
            Point::from((300, 521))
        );
        assert_eq!(
            apply_screen_edge_resistance(prop(300, 479), usable, 20),
            Point::from((300, 479))
        );
    }

    #[test]
    fn cubic_bezier_parse_and_eval() {
        assert_eq!(
            CubicBezier::parse("cubic-bezier(0.5, 0.2, 0.8, 0.5)"),
            Some(DEFAULT_SNAP_OVERLAY_CURVE)
        );
        assert_eq!(
            CubicBezier::parse("  CUBIC-BEZIER( 0.5 , 0.2 , 0.8 , 0.5 ) "),
            Some(DEFAULT_SNAP_OVERLAY_CURVE)
        );
        assert_eq!(CubicBezier::parse("0.5, 0.2, 0.8, 0.5"), Some(DEFAULT_SNAP_OVERLAY_CURVE));
        assert_eq!(CubicBezier::parse("0.5 0.2 0.8 0.5"), Some(DEFAULT_SNAP_OVERLAY_CURVE));
        assert_eq!(
            CubicBezier::parse("cubic-bezier(0.2, -0.3, 0.8, 1.4)"),
            Some(CubicBezier::new(0.2, -0.3, 0.8, 1.4))
        );

        for bad in [
            "",
            "ease(0.5, 0.2, 0.8, 0.5)",
            "cubic-bezier(0.5, 0.2, 0.8)",
            "cubic-bezier(0.5, 0.2, 0.8, 0.5, 1.0)",
            "cubic-bezier(-0.1, 0.2, 0.8, 0.5)",
            "cubic-bezier(0.5, 0.2, 1.1, 0.5)",
            "cubic-bezier(NaN, 0.2, 0.8, 0.5)",
            "cubic-bezier(0.5, inf, 0.8, 0.5)",
            "cubic-bezier(0.5, 0.2, NaN, 0.5)",
            "cubic-bezier(0.5, 0.2, 0.8, NaN)",
            "cubic-bezier(0.5, 0.2, 0.8, -inf)",
        ] {
            assert_eq!(CubicBezier::parse(bad), None, "{bad:?}");
        }

        // Default curve at u = 0.25, 0.5, 0.75:
        // x(0.25)=0.3390625 -> y=0.1703125; x(0.5)=0.6125 -> y=0.3875; x(0.75)=0.8296875 -> y=0.6609375.
        let c = DEFAULT_SNAP_OVERLAY_CURVE;
        assert_eq!(c.eval(0.0), 0.0);
        assert_eq!(c.eval(-0.5), 0.0);
        assert_eq!(c.eval(1.0), 1.0);
        assert_eq!(c.eval(1.5), 1.0);
        assert!((c.eval(0.3390625) - 0.1703125).abs() < 1e-7);
        let mid_y = c.eval(0.6125);
        assert!((mid_y - 0.3875).abs() < 1e-7);
        // Exact midpoint u=0.5 hits `sample_x(mid) == t`, so `<` approaches from below (`< 0.3875`)
        // while `<=` would approach from above (`> 0.3875`).
        assert!(mid_y < 0.3875);
        assert!((c.eval(0.8296875) - 0.6609375).abs() < 1e-7);

        let linear = CubicBezier::new(0.0, 0.0, 1.0, 1.0);
        for t in [0.1, 0.25, 0.5, 0.75, 0.9] {
            assert!((linear.eval(t) - t).abs() < 1e-5, "linear({t})");
        }
    }

    #[test]
    fn snap_preview_animation_anchors_size_and_opacity() {
        let rc = RcXml::default();
        let target = rect(100, 50, 400, 200);
        let start = Instant::now();

        let expected_t0 = [
            (SnapEdge::Left, rect(100, 100, 200, 100)),
            (SnapEdge::Right, rect(300, 100, 200, 100)),
            (SnapEdge::Top, rect(200, 50, 200, 100)),
            (SnapEdge::Maximize, rect(200, 50, 200, 100)),
            (SnapEdge::Bottom, rect(200, 150, 200, 100)),
            (SnapEdge::TopLeft, rect(100, 50, 200, 100)),
            (SnapEdge::TopRight, rect(300, 50, 200, 100)),
            (SnapEdge::BottomLeft, rect(100, 150, 200, 100)),
            (SnapEdge::BottomRight, rect(300, 150, 200, 100)),
        ];
        for (edge, expected) in expected_t0 {
            let preview = SnapPreview::start(edge, target, start, &rc);
            let (r, alpha, animating) = preview.frame_at(start, &rc);
            assert_eq!(r, expected, "{edge:?} at t=0");
            assert_eq!(alpha, 0.0, "{edge:?} alpha at t=0");
            assert!(animating, "{edge:?} animating at t=0");
        }

        // At t = 0.6125 on default (200ms) curve: p = 0.3875, scale = 0.69375 -> ~277.5x138.75.
        let preview = SnapPreview::start(SnapEdge::Maximize, target, start, &rc);
        let mid = start + Duration::from_secs_f64(0.2 * 0.6125);
        let (mid_rect, mid_alpha, mid_anim) = preview.frame_at(mid, &rc);
        assert_eq!(mid_rect.loc.y, target.loc.y);
        assert_eq!(mid_rect.loc.x, target.loc.x + (target.size.w - mid_rect.size.w) / 2);
        assert!((mid_rect.size.w - 278).abs() <= 1);
        assert_eq!(mid_rect.size.h, 139);
        assert!((mid_alpha - 0.3875).abs() < 1e-3);
        assert!(mid_anim);

        // At elapsed >= duration: full target, alpha 1.0, no longer animating.
        let (done_rect, done_alpha, done_anim) =
            preview.frame_at(start + Duration::from_millis(200), &rc);
        assert_eq!(done_rect, target);
        assert_eq!(done_alpha, 1.0);
        assert!(!done_anim);

        // Disabled animation or zero duration settles immediately.
        let mut disabled = RcXml::default();
        disabled.snap_overlay_animation_enabled = false;
        let p_dis = SnapPreview::start(SnapEdge::Left, target, start, &disabled);
        assert!(p_dis.animation_done);
        assert_eq!(p_dis.frame_at(start, &disabled), (target, 1.0, false));

        let mut zero_dur = RcXml::default();
        zero_dur.snap_overlay_animation_duration_ms = 0;
        let p_zero = SnapPreview::start(SnapEdge::Left, target, start, &zero_dur);
        assert!(p_zero.animation_done);
        assert_eq!(p_zero.frame_at(start, &zero_dur), (target, 1.0, false));

        assert!(!preview.animation_done);
        assert_eq!(preview.frame_at(start, &disabled), (target, 1.0, false));
        assert_eq!(preview.frame_at(start, &zero_dur), (target, 1.0, false));
        let settled = SnapPreview::settled(SnapEdge::Left, target);
        assert!(settled.animation_done);
        assert_eq!(settled.frame_at(start, &rc), (target, 1.0, false));
    }
}
