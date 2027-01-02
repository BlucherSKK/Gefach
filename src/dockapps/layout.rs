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
//! Dock placement (20 anchor positions), snap detection, and window resistance shifting.

use crate::dockapps::config::{DockAnchor, DockEdge, DockPosition};
use crate::types::{Logical, Point, Rectangle, Size};
use crate::view::snap::SnapEdge;

/// Compute the outer rectangle of a dock with `tile_count` square tiles on `base_area`.
pub fn dock_rect_for(
    base_area: Rectangle<i32, Logical>,
    pos: DockPosition,
    tile_count: usize,
    tile_size: i32,
    gap: i32,
) -> Rectangle<i32, Logical> {
    if tile_count == 0 {
        return Rectangle::new(base_area.loc, Size::new(0, 0));
    }
    let s = tile_size.max(1);
    let g = gap.max(0);
    let n = tile_count as i32;
    let span = n * s + (n - 1) * g;

    let (w, h) = if pos.edge.is_horizontal() {
        (span, s)
    } else {
        (s, span)
    };

    let bx = base_area.loc.x;
    let by = base_area.loc.y;
    let bw = base_area.size.w.max(1);
    let bh = base_area.size.h.max(1);

    let place_along = |origin: i32, total: i32, len: i32, anchor: DockAnchor| -> i32 {
        let max_off = (total - len).max(0);
        let raw = match anchor {
            DockAnchor::Start => 0,
            DockAnchor::Quarter => total / 4 - len / 2,
            DockAnchor::Center => (total - len) / 2,
            DockAnchor::ThreeQuarters => (total * 3) / 4 - len / 2,
            DockAnchor::End => total - len,
        };
        origin + raw.clamp(0, max_off)
    };

    let (x, y) = match pos.edge {
        DockEdge::Top => (place_along(bx, bw, w, pos.anchor), by),
        DockEdge::Bottom => (place_along(bx, bw, w, pos.anchor), by + (bh - h).max(0)),
        DockEdge::Left => (bx, place_along(by, bh, h, pos.anchor)),
        DockEdge::Right => (bx + (bw - w).max(0), place_along(by, bh, h, pos.anchor)),
    };

    Rectangle::new(Point::new(x, y), Size::new(w, h))
}

/// Compute the rectangle of tile `index` inside `dock_rect`.
pub fn tile_rect_at(
    dock_rect: Rectangle<i32, Logical>,
    edge: DockEdge,
    index: usize,
    tile_size: i32,
    gap: i32,
) -> Rectangle<i32, Logical> {
    let step = tile_size.max(1) + gap.max(0);
    let offset = (index as i32) * step;
    let loc = if edge.is_horizontal() {
        Point::new(dock_rect.loc.x + offset, dock_rect.loc.y)
    } else {
        Point::new(dock_rect.loc.x, dock_rect.loc.y + offset)
    };
    Rectangle::new(loc, Size::new(tile_size.max(1), tile_size.max(1)))
}

/// Per-edge dock reservation and drag resistance on a single output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputDockInsets {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
    pub resist_top: i32,
    pub resist_bottom: i32,
    pub resist_left: i32,
    pub resist_right: i32,
}

impl OutputDockInsets {
    pub fn active_edges(self) -> Vec<DockEdge> {
        let mut edges = Vec::with_capacity(4);
        if self.top > 0 {
            edges.push(DockEdge::Top);
        }
        if self.bottom > 0 {
            edges.push(DockEdge::Bottom);
        }
        if self.left > 0 {
            edges.push(DockEdge::Left);
        }
        if self.right > 0 {
            edges.push(DockEdge::Right);
        }
        edges
    }
}

/// Apply reserved dock insets from all four edges of `base_area`.
pub fn reserve_dock_insets(
    base_area: Rectangle<i32, Logical>,
    insets: OutputDockInsets,
) -> Rectangle<i32, Logical> {
    let mut r = base_area;
    if insets.top > 0 {
        r = reserve_dock_usable_area(r, DockEdge::Top, insets.top, 0);
    }
    if insets.bottom > 0 {
        r = reserve_dock_usable_area(r, DockEdge::Bottom, insets.bottom, 0);
    }
    if insets.left > 0 {
        r = reserve_dock_usable_area(r, DockEdge::Left, insets.left, 0);
    }
    if insets.right > 0 {
        r = reserve_dock_usable_area(r, DockEdge::Right, insets.right, 0);
    }
    r
}

/// Border anchor coordinate for a dock position on `base_area`.
pub fn dock_anchor_point(
    pos: DockPosition,
    base_area: Rectangle<i32, Logical>,
) -> Point<f64, Logical> {
    let left = base_area.loc.x as f64;
    let top = base_area.loc.y as f64;
    let w = base_area.size.w.max(1) as f64;
    let h = base_area.size.h.max(1) as f64;
    let u = match pos.anchor {
        DockAnchor::Start => 0.0,
        DockAnchor::Quarter => 0.25,
        DockAnchor::Center => 0.5,
        DockAnchor::ThreeQuarters => 0.75,
        DockAnchor::End => 1.0,
    };
    match pos.edge {
        DockEdge::Top => Point::new(left + w * u, top),
        DockEdge::Bottom => Point::new(left + w * u, top + h),
        DockEdge::Left => Point::new(left, top + h * u),
        DockEdge::Right => Point::new(left + w, top + h * u),
    }
}

/// Pick the nearest unoccupied dock position to `cursor` on `base_area`.
pub fn nearest_free_dock_position<F>(
    cursor: Point<f64, Logical>,
    base_area: Rectangle<i32, Logical>,
    mut is_occupied: F,
) -> Option<DockPosition>
where
    F: FnMut(DockPosition) -> bool,
{
    let preferred = nearest_dock_position(cursor, base_area);
    if !is_occupied(preferred) {
        return Some(preferred);
    }
    let mut best: Option<(f64, DockPosition)> = None;
    for pos in DockPosition::ALL {
        if is_occupied(pos) {
            continue;
        }
        let anchor = dock_anchor_point(pos, base_area);
        let dx = cursor.x - anchor.x;
        let dy = cursor.y - anchor.y;
        let dist2 = dx * dx + dy * dy;
        if best.is_none_or(|(best_d, _)| dist2 < best_d) {
            best = Some((dist2, pos));
        }
    }
    best.map(|(_, pos)| pos)
}

/// Pick the nearest of the 20 dock positions to `cursor` on `base_area`.
pub fn nearest_dock_position(
    cursor: Point<f64, Logical>,
    base_area: Rectangle<i32, Logical>,
) -> DockPosition {
    let left = base_area.loc.x as f64;
    let top = base_area.loc.y as f64;
    let w = base_area.size.w.max(1) as f64;
    let h = base_area.size.h.max(1) as f64;
    let right = left + w;
    let bottom = top + h;

    let d_top = (cursor.y - top).abs();
    let d_bottom = (bottom - cursor.y).abs();
    let d_left = (cursor.x - left).abs();
    let d_right = (right - cursor.x).abs();

    let mut edge = DockEdge::Right;
    let mut best = d_right;
    if d_left < best {
        best = d_left;
        edge = DockEdge::Left;
    }
    if d_top < best {
        best = d_top;
        edge = DockEdge::Top;
    }
    if d_bottom < best {
        edge = DockEdge::Bottom;
    }

    let u = if edge.is_horizontal() {
        ((cursor.x - left) / w).clamp(0.0, 1.0)
    } else {
        ((cursor.y - top) / h).clamp(0.0, 1.0)
    };
    let anchor = if u < 0.125 {
        DockAnchor::Start
    } else if u < 0.375 {
        DockAnchor::Quarter
    } else if u < 0.625 {
        DockAnchor::Center
    } else if u < 0.875 {
        DockAnchor::ThreeQuarters
    } else {
        DockAnchor::End
    };

    DockPosition {
        edge,
        anchor,
    }
}

/// Map a dock anchor position to a `SnapEdge` so it reuses `SnapPreview`'s animation.
pub fn dock_snap_edge(pos: DockPosition) -> SnapEdge {
    match (pos.edge, pos.anchor) {
        (DockEdge::Top, DockAnchor::Start) => SnapEdge::TopLeft,
        (DockEdge::Top, DockAnchor::End) => SnapEdge::TopRight,
        (DockEdge::Top, _) => SnapEdge::Top,
        (DockEdge::Bottom, DockAnchor::Start) => SnapEdge::BottomLeft,
        (DockEdge::Bottom, DockAnchor::End) => SnapEdge::BottomRight,
        (DockEdge::Bottom, _) => SnapEdge::Bottom,
        (DockEdge::Left, DockAnchor::Start) => SnapEdge::TopLeft,
        (DockEdge::Left, DockAnchor::End) => SnapEdge::BottomLeft,
        (DockEdge::Left, _) => SnapEdge::Left,
        (DockEdge::Right, DockAnchor::Start) => SnapEdge::TopRight,
        (DockEdge::Right, DockAnchor::End) => SnapEdge::BottomRight,
        (DockEdge::Right, _) => SnapEdge::Right,
    }
}

/// Shrink `base_area` along the dock's edge by `tile_size + resistance`.
pub fn reserve_dock_usable_area(
    base_area: Rectangle<i32, Logical>,
    edge: DockEdge,
    tile_size: i32,
    resistance: i32,
) -> Rectangle<i32, Logical> {
    let inset = tile_size.max(0).saturating_add(resistance.max(0));
    if inset == 0 {
        return base_area;
    }
    let mut r = base_area;
    match edge {
        DockEdge::Top => {
            let max_in = (r.size.h - 1).max(0);
            let d = inset.min(max_in);
            r.loc.y += d;
            r.size.h = (r.size.h - d).max(1);
        }
        DockEdge::Bottom => {
            r.size.h = (r.size.h - inset).max(1);
        }
        DockEdge::Left => {
            let max_in = (r.size.w - 1).max(0);
            let d = inset.min(max_in);
            r.loc.x += d;
            r.size.w = (r.size.w - d).max(1);
        }
        DockEdge::Right => {
            r.size.w = (r.size.w - inset).max(1);
        }
    }
    r
}

/// Shift a floating window outer rectangle inward when it intrudes into the dock's reserved edge.
/// Returns `Some(new_outer_loc)` when adjusted, or `None` if already clear.
pub fn shift_rect_into_usable(
    outer: Rectangle<i32, Logical>,
    new_usable: Rectangle<i32, Logical>,
    edge: DockEdge,
) -> Option<Point<i32, Logical>> {
    let mut x = outer.loc.x;
    let mut y = outer.loc.y;
    let u_left = new_usable.loc.x;
    let u_top = new_usable.loc.y;
    let u_right = u_left + new_usable.size.w;
    let u_bottom = u_top + new_usable.size.h;

    match edge {
        DockEdge::Left => {
            if x < u_left {
                x = u_left;
            }
        }
        DockEdge::Right => {
            let right = x + outer.size.w;
            if right > u_right {
                x = (u_right - outer.size.w).max(u_left);
            }
        }
        DockEdge::Top => {
            if y < u_top {
                y = u_top;
            }
        }
        DockEdge::Bottom => {
            let bottom = y + outer.size.h;
            if bottom > u_bottom {
                y = (u_bottom - outer.size.h).max(u_top);
            }
        }
    }

    if x != outer.loc.x || y != outer.loc.y {
        Some(Point::new(x, y))
    } else {
        None
    }
}

/// Move or resize `outer` when the dock's reserved edge changes.
///
/// A window resting on a usable edge follows that edge, so leaving a side gives
/// the old inset back and arriving on a side takes `tile_size + resistance`.
/// A window that filled the old usable on an axis is fitted to the new usable.
/// `dock_edge` then pushes anything still overlapping the new reserved strip.
pub fn relocate_outer_for_usable_change(
    outer: Rectangle<i32, Logical>,
    old_usable: Rectangle<i32, Logical>,
    new_usable: Rectangle<i32, Logical>,
    dock_edge: Option<DockEdge>,
) -> Option<Rectangle<i32, Logical>> {
    match dock_edge {
        Some(edge) => {
            relocate_outer_for_usable_change_edges(outer, old_usable, new_usable, &[edge])
        }
        None => relocate_outer_for_usable_change_edges(outer, old_usable, new_usable, &[]),
    }
}

/// Like [`relocate_outer_for_usable_change`], pushing clear of every active dock edge.
pub fn relocate_outer_for_usable_change_edges(
    outer: Rectangle<i32, Logical>,
    old_usable: Rectangle<i32, Logical>,
    new_usable: Rectangle<i32, Logical>,
    dock_edges: &[DockEdge],
) -> Option<Rectangle<i32, Logical>> {
    const SLACK: i32 = 1;
    if old_usable == new_usable && dock_edges.is_empty() {
        return None;
    }
    let mut next = outer;
    let old_left = old_usable.loc.x;
    let old_top = old_usable.loc.y;
    let old_right = old_left.saturating_add(old_usable.size.w);
    let old_bottom = old_top.saturating_add(old_usable.size.h);
    let new_left = new_usable.loc.x;
    let new_top = new_usable.loc.y;
    let new_right = new_left.saturating_add(new_usable.size.w);
    let new_bottom = new_top.saturating_add(new_usable.size.h);

    let touch_left = (next.loc.x - old_left).abs() <= SLACK;
    let touch_right = (next.loc.x.saturating_add(next.size.w) - old_right).abs() <= SLACK;
    let touch_top = (next.loc.y - old_top).abs() <= SLACK;
    let touch_bottom = (next.loc.y.saturating_add(next.size.h) - old_bottom).abs() <= SLACK;

    if touch_left && touch_right {
        next.loc.x = new_left;
        next.size.w = new_usable.size.w.max(1);
    } else if touch_left {
        next.loc.x += new_left - old_left;
    } else if touch_right {
        next.loc.x += new_right - old_right;
    }

    if touch_top && touch_bottom {
        next.loc.y = new_top;
        next.size.h = new_usable.size.h.max(1);
    } else if touch_top {
        next.loc.y += new_top - old_top;
    } else if touch_bottom {
        next.loc.y += new_bottom - old_bottom;
    }

    for &edge in dock_edges {
        if let Some(loc) = shift_rect_into_usable(next, new_usable, edge) {
            next.loc = loc;
        }
    }

    if next.loc != outer.loc || next.size != outer.size {
        Some(next)
    } else {
        None
    }
}

/// How far a stacked window may sit inside a moved window and still count as
/// attached to that edge. Kate's server frame and Firefox's client frame differ
/// by more than a pixel when the two windows cover each other.
const STACK_EDGE_SLACK: i32 = 48;

fn overlap_area(a: Rectangle<i32, Logical>, b: Rectangle<i32, Logical>) -> i64 {
    let Some(hit) = a.intersection(b) else {
        return 0;
    };
    (hit.size.w as i64).saturating_mul(hit.size.h as i64)
}

/// A window whose center lies on `donor_old` follows that window's dock shift.
///
/// Edges within [`STACK_EDGE_SLACK`] keep their inset, so a window covering the
/// same area resizes with it. A window strictly inside follows the donor's
/// top-left, which keeps a stack together when the reserved edge moves.
pub fn follow_stacked_outer(
    outer: Rectangle<i32, Logical>,
    donor_old: Rectangle<i32, Logical>,
    donor_new: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    if overlap_area(outer, donor_old) == 0 {
        return None;
    }
    let center = Point::new(
        outer.loc.x.saturating_add(outer.size.w / 2),
        outer.loc.y.saturating_add(outer.size.h / 2),
    );
    if !donor_old.contains(center) {
        return None;
    }
    let old_right = donor_old.loc.x.saturating_add(donor_old.size.w);
    let old_bottom = donor_old.loc.y.saturating_add(donor_old.size.h);
    let new_right = donor_new.loc.x.saturating_add(donor_new.size.w);
    let new_bottom = donor_new.loc.y.saturating_add(donor_new.size.h);
    let dx = donor_new.loc.x.saturating_sub(donor_old.loc.x);
    let dy = donor_new.loc.y.saturating_sub(donor_old.loc.y);
    let dr = new_right.saturating_sub(old_right);
    let db = new_bottom.saturating_sub(old_bottom);

    let attach_left = (outer.loc.x - donor_old.loc.x).abs() <= STACK_EDGE_SLACK;
    let attach_right =
        (outer.loc.x.saturating_add(outer.size.w) - old_right).abs() <= STACK_EDGE_SLACK;
    let attach_top = (outer.loc.y - donor_old.loc.y).abs() <= STACK_EDGE_SLACK;
    let attach_bottom =
        (outer.loc.y.saturating_add(outer.size.h) - old_bottom).abs() <= STACK_EDGE_SLACK;

    let mut next = outer;
    if attach_left && attach_right {
        let inset_l = outer.loc.x.saturating_sub(donor_old.loc.x);
        let inset_r = old_right.saturating_sub(outer.loc.x.saturating_add(outer.size.w));
        next.loc.x = donor_new.loc.x.saturating_add(inset_l);
        next.size.w = donor_new.size.w.saturating_sub(inset_l).saturating_sub(inset_r).max(1);
    } else if attach_left {
        next.loc.x = next.loc.x.saturating_add(dx);
    } else if attach_right {
        next.loc.x = next.loc.x.saturating_add(dr);
    } else {
        next.loc.x = next.loc.x.saturating_add(dx);
    }

    if attach_top && attach_bottom {
        let inset_t = outer.loc.y.saturating_sub(donor_old.loc.y);
        let inset_b = old_bottom.saturating_sub(outer.loc.y.saturating_add(outer.size.h));
        next.loc.y = donor_new.loc.y.saturating_add(inset_t);
        next.size.h = donor_new.size.h.saturating_sub(inset_t).saturating_sub(inset_b).max(1);
    } else if attach_top {
        next.loc.y = next.loc.y.saturating_add(dy);
    } else if attach_bottom {
        next.loc.y = next.loc.y.saturating_add(db);
    } else {
        next.loc.y = next.loc.y.saturating_add(dy);
    }

    if next.loc != outer.loc || next.size != outer.size {
        Some(next)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new(Point::new(x, y), Size::new(w, h))
    }

    #[test]
    fn all_20_positions_layout_inside_base_area_and_round_trip() {
        let base = rect(100, 50, 1000, 600);
        let mut seen = std::collections::HashSet::new();
        for pos in DockPosition::ALL {
            let dr = dock_rect_for(base, pos, 3, 64, 0);
            assert!(dr.loc.x >= base.loc.x);
            assert!(dr.loc.y >= base.loc.y);
            assert!(dr.loc.x + dr.size.w <= base.loc.x + base.size.w);
            assert!(dr.loc.y + dr.size.h <= base.loc.y + base.size.h);
            assert!(seen.insert((dr.loc.x, dr.loc.y, dr.size.w, dr.size.h)), "duplicate {pos:?}");

            // Round-trip via canonical string name
            assert_eq!(DockPosition::parse(pos.as_str()), Some(pos));
            // Round-trip via nearest_dock_position at the edge anchor coordinate
            let u = match pos.anchor {
                DockAnchor::Start => 0.02,
                DockAnchor::Quarter => 0.25,
                DockAnchor::Center => 0.50,
                DockAnchor::ThreeQuarters => 0.75,
                DockAnchor::End => 0.98,
            };
            let pt = match pos.edge {
                DockEdge::Top => {
                    Point::new(base.loc.x as f64 + base.size.w as f64 * u, base.loc.y as f64 + 4.0)
                }
                DockEdge::Bottom => Point::new(
                    base.loc.x as f64 + base.size.w as f64 * u,
                    (base.loc.y + base.size.h) as f64 - 4.0,
                ),
                DockEdge::Left => {
                    Point::new(base.loc.x as f64 + 4.0, base.loc.y as f64 + base.size.h as f64 * u)
                }
                DockEdge::Right => Point::new(
                    (base.loc.x + base.size.w) as f64 - 4.0,
                    base.loc.y as f64 + base.size.h as f64 * u,
                ),
            };
            assert_eq!(nearest_dock_position(pt, base), pos, "nearest for {pos:?}");
        }
        assert_eq!(seen.len(), 20);
    }

    #[test]
    fn dock_reserve_and_shift_respect_size_plus_resistance() {
        let base = rect(0, 0, 1000, 600);
        let right_u = reserve_dock_usable_area(base, DockEdge::Right, 64, 16);
        assert_eq!(right_u, rect(0, 0, 920, 600));
        assert_eq!(
            shift_rect_into_usable(rect(700, 100, 300, 200), right_u, DockEdge::Right),
            Some(Point::new(620, 100))
        );
        assert_eq!(
            shift_rect_into_usable(rect(100, 100, 300, 200), right_u, DockEdge::Right),
            None
        );

        let left_u = reserve_dock_usable_area(base, DockEdge::Left, 64, 16);
        assert_eq!(left_u, rect(80, 0, 920, 600));
        assert_eq!(
            shift_rect_into_usable(rect(10, 100, 300, 200), left_u, DockEdge::Left),
            Some(Point::new(80, 100))
        );

        let top_u = reserve_dock_usable_area(base, DockEdge::Top, 64, 10);
        assert_eq!(top_u, rect(0, 74, 1000, 526));
        assert_eq!(
            shift_rect_into_usable(rect(100, 20, 200, 200), top_u, DockEdge::Top),
            Some(Point::new(100, 74))
        );

        let bot_u = reserve_dock_usable_area(base, DockEdge::Bottom, 64, 10);
        assert_eq!(bot_u, rect(0, 0, 1000, 526));
        assert_eq!(
            shift_rect_into_usable(rect(100, 400, 200, 200), bot_u, DockEdge::Bottom),
            Some(Point::new(100, 326))
        );
    }

    #[test]
    fn moving_the_dock_to_another_edge_follows_and_clears_resistance() {
        let base = rect(0, 0, 1280, 720);
        let old_u = reserve_dock_usable_area(base, DockEdge::Right, 64, 16);
        let new_u = reserve_dock_usable_area(base, DockEdge::Left, 64, 16);
        assert_eq!(old_u, rect(0, 0, 1200, 720));
        assert_eq!(new_u, rect(80, 0, 1200, 720));

        let flush_right = relocate_outer_for_usable_change(
            rect(900, 100, 300, 200),
            old_u,
            new_u,
            Some(DockEdge::Left),
        )
        .expect("window on the old right inset moves");
        assert_eq!(flush_right.loc, Point::new(980, 100));
        assert_eq!(flush_right.loc.x + flush_right.size.w, 1280);

        let flush_left = relocate_outer_for_usable_change(
            rect(0, 40, 200, 100),
            old_u,
            new_u,
            Some(DockEdge::Left),
        )
        .expect("window on the screen edge clears the new dock");
        assert_eq!(flush_left.loc.x, 80);

        let overlap = relocate_outer_for_usable_change(
            rect(20, 200, 100, 100),
            old_u,
            new_u,
            Some(DockEdge::Left),
        )
        .expect("overlap with the new strip is pushed");
        assert_eq!(overlap.loc.x, 80);

        assert!(
            relocate_outer_for_usable_change(
                rect(400, 200, 100, 100),
                old_u,
                new_u,
                Some(DockEdge::Left)
            )
            .is_none()
        );

        let filled = relocate_outer_for_usable_change(old_u, old_u, new_u, Some(DockEdge::Left))
            .expect("work-area-sized window tracks the new usable rect");
        assert_eq!(filled, new_u);

        let top_u = reserve_dock_usable_area(base, DockEdge::Top, 64, 16);
        let from_left = relocate_outer_for_usable_change(
            rect(80, 0, 200, 100),
            new_u,
            top_u,
            Some(DockEdge::Top),
        )
        .expect("left inset is released and the top inset is taken");
        assert_eq!(from_left.loc, Point::new(0, 80));
    }

    #[test]
    fn stacked_window_follows_the_window_that_cleared_the_dock() {
        let donor_old = rect(0, 0, 1200, 720);
        let donor_new = rect(80, 0, 1200, 720);
        let firefox = follow_stacked_outer(rect(4, 28, 1190, 680), donor_old, donor_new)
            .expect("firefox covering kate follows the reserved edge");
        assert_eq!(firefox.loc.x, 84);
        assert_eq!(firefox.size.w, 1190);

        let inner = follow_stacked_outer(rect(200, 150, 300, 200), donor_old, donor_new)
            .expect("a window centered on the moved window keeps the stack");
        assert_eq!(inner, rect(280, 150, 300, 200));

        let shrunk = rect(0, 0, 1100, 720);
        let right = follow_stacked_outer(rect(900, 40, 300, 200), donor_old, shrunk)
            .expect("a window on the donor's right edge follows that edge");
        assert_eq!(right.loc.x + right.size.w, 1100);

        assert!(follow_stacked_outer(rect(1400, 40, 100, 100), donor_old, donor_new).is_none());
    }

    #[test]
    fn dock_behavior_parse_matches_the_five_modes() {
        use crate::dockapps::DockBehavior;
        assert_eq!(DockBehavior::parse("reserve"), Some(DockBehavior::Reserve));
        assert_eq!(DockBehavior::parse("default"), Some(DockBehavior::Reserve));
        assert!(DockBehavior::Reserve.reserves());
        assert!(DockBehavior::Reserve.draws_above());
        assert!(DockBehavior::Reserve.draws_above_with_fullscreen(true, true));

        assert_eq!(
            DockBehavior::parse("reserve-below-fullscreen"),
            Some(DockBehavior::ReserveBelowFullscreen)
        );
        assert_eq!(
            DockBehavior::parse("below_fullscreen"),
            Some(DockBehavior::ReserveBelowFullscreen)
        );
        assert!(DockBehavior::ReserveBelowFullscreen.reserves());
        assert!(DockBehavior::ReserveBelowFullscreen.draws_above_with_fullscreen(false, false));
        assert!(!DockBehavior::ReserveBelowFullscreen.draws_above_with_fullscreen(true, false));
        assert!(!DockBehavior::ReserveBelowFullscreen.draws_above_with_fullscreen(true, true));

        assert_eq!(
            DockBehavior::parse("reserve-below-focused-fullscreen"),
            Some(DockBehavior::ReserveBelowFocusedFullscreen)
        );
        assert_eq!(
            DockBehavior::parse("below-active-fullscreen"),
            Some(DockBehavior::ReserveBelowFocusedFullscreen)
        );
        assert!(DockBehavior::ReserveBelowFocusedFullscreen.reserves());
        assert!(
            DockBehavior::ReserveBelowFocusedFullscreen.draws_above_with_fullscreen(false, false)
        );
        assert!(
            DockBehavior::ReserveBelowFocusedFullscreen.draws_above_with_fullscreen(true, false)
        );
        assert!(
            !DockBehavior::ReserveBelowFocusedFullscreen.draws_above_with_fullscreen(true, true)
        );

        assert_eq!(DockBehavior::parse("below"), Some(DockBehavior::Below));
        assert_eq!(DockBehavior::parse("under"), Some(DockBehavior::Below));
        assert!(!DockBehavior::Below.reserves());
        assert!(!DockBehavior::Below.draws_above());
        assert!(!DockBehavior::Below.draws_above_with_fullscreen(false, false));

        assert_eq!(DockBehavior::parse("above"), Some(DockBehavior::Above));
        assert_eq!(DockBehavior::parse("ABOVE"), Some(DockBehavior::Above));
        assert!(!DockBehavior::Above.reserves());
        assert!(DockBehavior::Above.draws_above());
        assert!(DockBehavior::Above.draws_above_with_fullscreen(true, true));

        assert_eq!(DockBehavior::parse("1"), None);
        assert_eq!(DockBehavior::parse("2"), None);
        assert_eq!(DockBehavior::parse("3"), None);
        assert_eq!(DockBehavior::parse("sideways"), None);
    }

    #[test]
    fn multi_edge_insets_and_edge_relocation() {
        let base = rect(0, 0, 1280, 720);
        let insets = OutputDockInsets {
            top: 40,
            bottom: 0,
            left: 80,
            right: 72,
            resist_top: 8,
            resist_bottom: 0,
            resist_left: 16,
            resist_right: 8,
        };
        let usable = reserve_dock_insets(base, insets);
        assert_eq!(usable, rect(80, 40, 1128, 680));
        assert_eq!(insets.active_edges(), vec![DockEdge::Top, DockEdge::Left, DockEdge::Right]);

        let moved = relocate_outer_for_usable_change_edges(
            rect(10, 10, 200, 100),
            base,
            usable,
            &insets.active_edges(),
        )
        .expect("window overlapping top+left should be pushed clear");
        assert_eq!(moved.loc, Point::new(80, 40));
    }

    #[test]
    fn nearest_free_dock_position_skips_occupied_slots() {
        let base = rect(0, 0, 1200, 800);
        let left_center = DockPosition {
            edge: DockEdge::Left,
            anchor: DockAnchor::Center,
        };
        let cursor_near_left_center = Point::new(5.0, 410.0);
        assert_eq!(
            nearest_free_dock_position(cursor_near_left_center, base, |_| false),
            Some(left_center)
        );
        // Occupy left-center; cursor slightly below midpoint should pick left-three-quarters.
        let picked =
            nearest_free_dock_position(cursor_near_left_center, base, |p| p == left_center)
                .expect("should pick nearest free position");
        assert_ne!(picked, left_center);
        assert_eq!(picked.edge, DockEdge::Left);
        assert_eq!(picked.anchor, DockAnchor::ThreeQuarters);

        // All 20 positions occupied returns None.
        assert_eq!(nearest_free_dock_position(cursor_near_left_center, base, |_| true), None);
    }

    fn pos(edge: DockEdge, anchor: DockAnchor) -> DockPosition {
        DockPosition {
            edge,
            anchor,
        }
    }

    #[test]
    fn dock_rect_for_all_twenty_positions_and_clamps() {
        let base = rect(100, 50, 1000, 600);
        let cases = [
            (DockEdge::Top, DockAnchor::Start, rect(100, 50, 196, 64)),
            (DockEdge::Top, DockAnchor::Quarter, rect(252, 50, 196, 64)),
            (DockEdge::Top, DockAnchor::Center, rect(502, 50, 196, 64)),
            (DockEdge::Top, DockAnchor::ThreeQuarters, rect(752, 50, 196, 64)),
            (DockEdge::Top, DockAnchor::End, rect(904, 50, 196, 64)),
            (DockEdge::Bottom, DockAnchor::Start, rect(100, 586, 196, 64)),
            (DockEdge::Bottom, DockAnchor::Quarter, rect(252, 586, 196, 64)),
            (DockEdge::Bottom, DockAnchor::Center, rect(502, 586, 196, 64)),
            (DockEdge::Bottom, DockAnchor::ThreeQuarters, rect(752, 586, 196, 64)),
            (DockEdge::Bottom, DockAnchor::End, rect(904, 586, 196, 64)),
            (DockEdge::Left, DockAnchor::Start, rect(100, 50, 64, 196)),
            (DockEdge::Left, DockAnchor::Quarter, rect(100, 102, 64, 196)),
            (DockEdge::Left, DockAnchor::Center, rect(100, 252, 64, 196)),
            (DockEdge::Left, DockAnchor::ThreeQuarters, rect(100, 402, 64, 196)),
            (DockEdge::Left, DockAnchor::End, rect(100, 454, 64, 196)),
            (DockEdge::Right, DockAnchor::Start, rect(1036, 50, 64, 196)),
            (DockEdge::Right, DockAnchor::Quarter, rect(1036, 102, 64, 196)),
            (DockEdge::Right, DockAnchor::Center, rect(1036, 252, 64, 196)),
            (DockEdge::Right, DockAnchor::ThreeQuarters, rect(1036, 402, 64, 196)),
            (DockEdge::Right, DockAnchor::End, rect(1036, 454, 64, 196)),
        ];
        for (edge, anchor, expected) in cases {
            assert_eq!(
                dock_rect_for(base, pos(edge, anchor), 3, 64, 2),
                expected,
                "{edge:?} {anchor:?}"
            );
        }
        assert_eq!(
            dock_rect_for(base, pos(DockEdge::Top, DockAnchor::Center), 0, 64, 2),
            rect(100, 50, 0, 0)
        );
        // Clamps tile size/gap and tests upper clamp for ThreeQuarters.
        assert_eq!(
            dock_rect_for(
                rect(0, 0, 1000, 600),
                pos(DockEdge::Top, DockAnchor::ThreeQuarters),
                100,
                7,
                -5
            ),
            rect(300, 0, 700, 7)
        );
        assert_eq!(
            dock_rect_for(
                rect(0, 0, 50, 50),
                pos(DockEdge::Left, DockAnchor::ThreeQuarters),
                4,
                0,
                0
            ),
            rect(0, 35, 1, 4)
        );
        assert_eq!(
            dock_rect_for(rect(0, 0, 50, 50), pos(DockEdge::Bottom, DockAnchor::Center), 4, 64, 0),
            rect(0, 0, 256, 64)
        );
    }

    #[test]
    fn tile_rect_at_horizontal_vertical_and_clamps() {
        let horizontal = rect(100, 50, 196, 64);
        assert_eq!(tile_rect_at(horizontal, DockEdge::Top, 0, 64, 2), rect(100, 50, 64, 64));
        assert_eq!(tile_rect_at(horizontal, DockEdge::Bottom, 1, 64, 2), rect(166, 50, 64, 64));
        assert_eq!(tile_rect_at(horizontal, DockEdge::Top, 2, 64, 2), rect(232, 50, 64, 64));
        let vertical = rect(100, 50, 64, 196);
        assert_eq!(tile_rect_at(vertical, DockEdge::Left, 0, 64, 2), rect(100, 50, 64, 64));
        assert_eq!(tile_rect_at(vertical, DockEdge::Right, 1, 64, 2), rect(100, 116, 64, 64));
        assert_eq!(tile_rect_at(vertical, DockEdge::Left, 2, 64, 2), rect(100, 182, 64, 64));
        assert_eq!(tile_rect_at(rect(0, 0, 10, 10), DockEdge::Top, 2, 0, -3), rect(2, 0, 1, 1));
    }

    #[test]
    fn dock_insets_active_edges_and_reserve_all_combinations() {
        for top in [0, 5] {
            for bottom in [0, 5] {
                for left in [0, 5] {
                    for right in [0, 5] {
                        let insets = OutputDockInsets {
                            top,
                            bottom,
                            left,
                            right,
                            ..Default::default()
                        };
                        let mut expected = Vec::new();
                        if top > 0 {
                            expected.push(DockEdge::Top);
                        }
                        if bottom > 0 {
                            expected.push(DockEdge::Bottom);
                        }
                        if left > 0 {
                            expected.push(DockEdge::Left);
                        }
                        if right > 0 {
                            expected.push(DockEdge::Right);
                        }
                        assert_eq!(insets.active_edges(), expected);
                        let base = rect(100, 50, 800, 600);
                        let usable = reserve_dock_insets(base, insets);
                        let want =
                            rect(100 + left, 50 + top, 800 - left - right, 600 - top - bottom);
                        assert_eq!(usable, want, "{insets:?}");
                    }
                }
            }
        }
        let negative = OutputDockInsets {
            top: -1,
            bottom: -2,
            left: -3,
            right: -4,
            ..Default::default()
        };
        assert_eq!(negative.active_edges(), Vec::<DockEdge>::new());
        assert_eq!(reserve_dock_insets(rect(0, 0, 100, 100), negative), rect(0, 0, 100, 100));
    }

    #[test]
    fn dock_anchor_point_all_positions_and_edges() {
        let base = rect(100, 50, 1000, 600);
        for (anchor, u) in [
            (DockAnchor::Start, 0.0),
            (DockAnchor::Quarter, 0.25),
            (DockAnchor::Center, 0.5),
            (DockAnchor::ThreeQuarters, 0.75),
            (DockAnchor::End, 1.0),
        ] {
            assert_eq!(
                dock_anchor_point(pos(DockEdge::Top, anchor), base),
                Point::new(100.0 + 1000.0 * u, 50.0)
            );
            assert_eq!(
                dock_anchor_point(pos(DockEdge::Bottom, anchor), base),
                Point::new(100.0 + 1000.0 * u, 650.0)
            );
            assert_eq!(
                dock_anchor_point(pos(DockEdge::Left, anchor), base),
                Point::new(100.0, 50.0 + 600.0 * u)
            );
            assert_eq!(
                dock_anchor_point(pos(DockEdge::Right, anchor), base),
                Point::new(1100.0, 50.0 + 600.0 * u)
            );
        }
    }

    #[test]
    fn nearest_dock_position_edges_ties_and_anchor_thresholds() {
        let base = rect(0, 0, 300, 1000);
        assert_eq!(
            nearest_dock_position(Point::new(150.0, 500.0), base),
            pos(DockEdge::Right, DockAnchor::Center)
        );
        assert_eq!(
            nearest_dock_position(Point::new(500.0, 500.0), rect(0, 0, 1000, 1000)),
            pos(DockEdge::Right, DockAnchor::Center)
        );
        // Anchor thresholds: below/equal/above 0.125, 0.375, 0.625, 0.875.
        let base = rect(0, 0, 1000, 600);
        for (x, anchor) in [
            (50.0, DockAnchor::Start),
            (124.9, DockAnchor::Start),
            (125.0, DockAnchor::Quarter),
            (374.9, DockAnchor::Quarter),
            (375.0, DockAnchor::Center),
            (624.9, DockAnchor::Center),
            (625.0, DockAnchor::ThreeQuarters),
            (874.9, DockAnchor::ThreeQuarters),
            (875.0, DockAnchor::End),
            (950.0, DockAnchor::End),
        ] {
            let picked = nearest_dock_position(Point::new(x, 0.0), base);
            assert_eq!(picked.edge, DockEdge::Top, "x={x}");
            assert_eq!(picked.anchor, anchor, "x={x}");
        }
        for (y, anchor) in [
            (0.0, DockAnchor::Start),
            (74.9, DockAnchor::Start),
            (75.0, DockAnchor::Quarter),
            (224.9, DockAnchor::Quarter),
            (225.0, DockAnchor::Center),
            (374.9, DockAnchor::Center),
            (375.0, DockAnchor::ThreeQuarters),
            (524.9, DockAnchor::ThreeQuarters),
            (525.0, DockAnchor::End),
            (600.0, DockAnchor::End),
        ] {
            let picked = nearest_dock_position(Point::new(0.0, y), base);
            assert_eq!(picked.edge, DockEdge::Left, "y={y}");
            assert_eq!(picked.anchor, anchor, "y={y}");
        }
        assert_eq!(
            nearest_dock_position(Point::new(1200.0, 700.0), base),
            pos(DockEdge::Bottom, DockAnchor::End)
        );
    }

    #[test]
    fn nearest_free_dock_position_prefers_free_then_nearest_and_handles_ties() {
        let base = rect(0, 0, 1000, 600);
        let cursor = Point::new(10.0, 300.0);
        let preferred = nearest_dock_position(cursor, base);
        assert_eq!(nearest_free_dock_position(cursor, base, |_| false), Some(preferred));
        let free = DockPosition {
            edge: DockEdge::Left,
            anchor: DockAnchor::ThreeQuarters,
        };
        let picked = nearest_free_dock_position(cursor, base, |p| p != free).expect("free slot");
        assert_eq!(picked, free);
        assert_eq!(nearest_free_dock_position(cursor, base, |_| true), None);

        // Preferred occupied, two equidistant free candidates: first in ALL wins.
        let chosen = nearest_free_dock_position(Point::new(500.0, 5.0), base, |p| {
            p != pos(DockEdge::Top, DockAnchor::Quarter)
                && p != pos(DockEdge::Top, DockAnchor::ThreeQuarters)
        })
        .expect("tie winner");
        assert_eq!(chosen, pos(DockEdge::Top, DockAnchor::Quarter));
    }

    #[test]
    fn dock_layout_boundary_origins_and_follow_division_cases() {
        let base = rect(0, 0, 1000, 600);
        // Free only Top-Center and Left-Center: the negative cursor distinguishes
        // `cursor - anchor` from `cursor + anchor` in the distance calculation.
        let free_top_left = |p: DockPosition| {
            p != pos(DockEdge::Top, DockAnchor::Center)
                && p != pos(DockEdge::Left, DockAnchor::Center)
        };
        assert_eq!(
            nearest_free_dock_position(Point::new(-200.0, -200.0), base, free_top_left),
            Some(pos(DockEdge::Left, DockAnchor::Center))
        );
        // Vertical midpoint tie distinguishes sum of squares from product of squares.
        let free_top_bottom = |p: DockPosition| {
            p != pos(DockEdge::Top, DockAnchor::Center)
                && p != pos(DockEdge::Bottom, DockAnchor::Center)
        };
        assert_eq!(
            nearest_free_dock_position(Point::new(500.0, 305.0), base, free_top_bottom),
            Some(pos(DockEdge::Bottom, DockAnchor::Center))
        );

        // Right/bottom boundary with an oversized window: equality must not shift
        // a window that already ends exactly at the usable edge.
        let usable = rect(100, 50, 800, 600);
        assert_eq!(shift_rect_into_usable(rect(0, 70, 900, 100), usable, DockEdge::Right), None);
        assert_eq!(shift_rect_into_usable(rect(100, 0, 100, 650), usable, DockEdge::Bottom), None);
        // Nonzero y origin distinguishes y + h from y * h.
        assert_eq!(
            shift_rect_into_usable(rect(100, 500, 100, 100), usable, DockEdge::Bottom),
            None
        );

        // Nonzero old usable origin exercises top/vertical relocation arithmetic.
        let old = rect(0, 50, 1000, 600);
        let new = rect(50, 70, 900, 500);
        let top_moved =
            relocate_outer_for_usable_change_edges(rect(200, 49, 100, 100), old, new, &[]).unwrap();
        assert_eq!(top_moved, rect(200, 69, 100, 100));

        // Center calculation with / 2 vs % 2 and nonzero origins.
        let donor_old = rect(0, 0, 1000, 700);
        let donor_new = rect(10, 20, 900, 600);
        assert_eq!(
            follow_stacked_outer(rect(-20, 300, 100, 100), donor_old, donor_new),
            Some(rect(-10, 320, 100, 100))
        );
        assert_eq!(
            follow_stacked_outer(rect(300, -20, 100, 100), donor_old, donor_new),
            Some(rect(310, 0, 100, 100))
        );
    }

    #[test]
    fn reserve_dock_usable_area_all_edges_small_sizes_and_clamps() {
        let base = rect(100, 50, 1000, 600);
        assert_eq!(
            reserve_dock_usable_area(base, DockEdge::Top, 64, 16),
            rect(100, 130, 1000, 520)
        );
        assert_eq!(
            reserve_dock_usable_area(base, DockEdge::Bottom, 64, 16),
            rect(100, 50, 1000, 520)
        );
        assert_eq!(reserve_dock_usable_area(base, DockEdge::Left, 64, 16), rect(180, 50, 920, 600));
        assert_eq!(
            reserve_dock_usable_area(base, DockEdge::Right, 64, 16),
            rect(100, 50, 920, 600)
        );
        assert_eq!(reserve_dock_usable_area(base, DockEdge::Top, -5, -5), base);
        assert_eq!(reserve_dock_usable_area(base, DockEdge::Top, 2000, 0), rect(100, 649, 1000, 1));
        assert_eq!(reserve_dock_usable_area(base, DockEdge::Left, 2000, 0), rect(1099, 50, 1, 600));
        assert_eq!(
            reserve_dock_usable_area(rect(0, 0, 1000, 1), DockEdge::Top, 5, 0),
            rect(0, 0, 1000, 1)
        );
        assert_eq!(
            reserve_dock_usable_area(rect(0, 0, 1, 600), DockEdge::Left, 5, 0),
            rect(0, 0, 1, 600)
        );
        assert_eq!(
            reserve_dock_usable_area(base, DockEdge::Bottom, 2000, 0),
            rect(100, 50, 1000, 1)
        );
        assert_eq!(reserve_dock_usable_area(base, DockEdge::Right, 2000, 0), rect(100, 50, 1, 600));
    }

    #[test]
    fn shift_rect_into_usable_edges_boundaries_and_oversize() {
        let usable = rect(100, 50, 800, 600);
        assert_eq!(shift_rect_into_usable(rect(100, 70, 100, 100), usable, DockEdge::Left), None);
        assert_eq!(
            shift_rect_into_usable(rect(99, 70, 100, 100), usable, DockEdge::Left),
            Some(Point::new(100, 70))
        );
        assert_eq!(shift_rect_into_usable(rect(700, 70, 200, 100), usable, DockEdge::Right), None);
        assert_eq!(
            shift_rect_into_usable(rect(701, 70, 200, 100), usable, DockEdge::Right),
            Some(Point::new(700, 70))
        );
        assert_eq!(
            shift_rect_into_usable(rect(10, 10, 2000, 100), usable, DockEdge::Right),
            Some(Point::new(100, 10))
        );
        assert_eq!(shift_rect_into_usable(rect(100, 50, 100, 100), usable, DockEdge::Top), None);
        assert_eq!(
            shift_rect_into_usable(rect(100, 49, 100, 100), usable, DockEdge::Top),
            Some(Point::new(100, 50))
        );
        assert_eq!(
            shift_rect_into_usable(rect(100, 550, 100, 100), usable, DockEdge::Bottom),
            None
        );
        assert_eq!(
            shift_rect_into_usable(rect(100, 551, 100, 100), usable, DockEdge::Bottom),
            Some(Point::new(100, 550))
        );
        assert_eq!(
            shift_rect_into_usable(rect(100, 10, 100, 2000), usable, DockEdge::Bottom),
            Some(Point::new(100, 50))
        );
    }

    #[test]
    fn relocate_outer_for_usable_change_handles_slack_edges_and_size() {
        let old = rect(0, 0, 1000, 600);
        let new = rect(50, 40, 900, 500);
        assert_eq!(
            relocate_outer_for_usable_change_edges(rect(100, 100, 200, 200), old, old, &[]),
            None
        );
        assert!(
            relocate_outer_for_usable_change_edges(
                rect(-1, 0, 200, 200),
                old,
                old,
                &[DockEdge::Left]
            )
            .is_some()
        );

        // Touch each old edge within SLACK = 1.
        let left =
            relocate_outer_for_usable_change_edges(rect(1, 200, 100, 100), old, new, &[]).unwrap();
        assert_eq!(left, rect(51, 200, 100, 100));
        let left_miss =
            relocate_outer_for_usable_change_edges(rect(2, 200, 100, 100), old, new, &[]);
        assert!(left_miss.is_none());
        let right = relocate_outer_for_usable_change_edges(rect(899, 200, 101, 100), old, new, &[])
            .unwrap();
        assert_eq!(right, rect(849, 200, 101, 100));
        let right_miss =
            relocate_outer_for_usable_change_edges(rect(898, 200, 100, 100), old, new, &[]);
        assert!(right_miss.is_none());
        let top =
            relocate_outer_for_usable_change_edges(rect(200, 1, 100, 100), old, new, &[]).unwrap();
        assert_eq!(top, rect(200, 41, 100, 100));
        let top_miss =
            relocate_outer_for_usable_change_edges(rect(200, 2, 100, 100), old, new, &[]);
        assert!(top_miss.is_none());
        let bottom =
            relocate_outer_for_usable_change_edges(rect(200, 499, 100, 101), old, new, &[])
                .unwrap();
        assert_eq!(bottom, rect(200, 439, 100, 101));
        let bottom_miss =
            relocate_outer_for_usable_change_edges(rect(200, 498, 100, 100), old, new, &[]);
        assert!(bottom_miss.is_none());

        let both_x =
            relocate_outer_for_usable_change_edges(rect(1, 200, 998, 100), old, new, &[]).unwrap();
        assert_eq!(both_x, rect(50, 200, 900, 100));
        let both_y =
            relocate_outer_for_usable_change_edges(rect(200, 1, 100, 598), old, new, &[]).unwrap();
        assert_eq!(both_y, rect(200, 40, 100, 500));

        // A dock edge pushes a window even when its old usable edge had no slack.
        let pushed = relocate_outer_for_usable_change_edges(
            rect(20, 200, 100, 100),
            old,
            new,
            &[DockEdge::Left],
        )
        .unwrap();
        assert_eq!(pushed, rect(50, 200, 100, 100));
        let docked =
            relocate_outer_for_usable_change_edges(rect(100, 100, 200, 200), old, new, &[]);
        assert!(docked.is_none());
    }

    #[test]
    fn overlap_area_and_follow_stacked_outer_all_branches() {
        assert_eq!(overlap_area(rect(0, 0, 10, 10), rect(10, 0, 10, 10)), 0);
        assert_eq!(overlap_area(rect(0, 0, 10, 10), rect(-5, -5, 10, 10)), 25);
        assert_eq!(overlap_area(rect(0, 0, 10, 10), rect(2, 3, 10, 10)), 8 * 7);
        assert_eq!(overlap_area(rect(0, 0, 10, 10), rect(0, 0, 10, 10)), 100);

        assert!(
            follow_stacked_outer(
                rect(2000, 2000, 10, 10),
                rect(0, 0, 100, 100),
                rect(0, 0, 100, 100)
            )
            .is_none()
        );
        assert!(
            follow_stacked_outer(rect(95, 95, 20, 20), rect(0, 0, 100, 100), rect(0, 0, 100, 100))
                .is_none()
        );

        let donor_old = rect(100, 100, 1000, 700);
        let donor_new = rect(150, 120, 900, 650);
        let moved = follow_stacked_outer(rect(400, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(moved, rect(450, 320, 100, 100));

        let left = follow_stacked_outer(rect(120, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(left, rect(170, 320, 100, 100));
        let right = follow_stacked_outer(rect(980, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(right, rect(930, 320, 100, 100));
        let top = follow_stacked_outer(rect(400, 120, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(top, rect(450, 140, 100, 100));
        let bottom = follow_stacked_outer(rect(400, 680, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(bottom, rect(450, 650, 100, 100));

        let both_x = follow_stacked_outer(rect(148, 300, 904, 100), donor_old, donor_new).unwrap();
        assert_eq!(both_x, rect(198, 320, 804, 100));
        let both_y = follow_stacked_outer(rect(400, 148, 100, 604), donor_old, donor_new).unwrap();
        assert_eq!(both_y, rect(450, 168, 100, 554));
        // Slack boundary: one pixel beyond 48 no longer attaches to that edge.
        let edge48 = follow_stacked_outer(rect(148, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(edge48.loc.x, 198);
        let edge49 = follow_stacked_outer(rect(149, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(edge49.loc.x, 199);
        let right48 = follow_stacked_outer(rect(952, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(right48.loc.x, 902);
        let right49 = follow_stacked_outer(rect(951, 300, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(right49.loc.x, 1001);
        let top48 = follow_stacked_outer(rect(400, 148, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(top48.loc.y, 168);
        let top49 = follow_stacked_outer(rect(400, 149, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(top49.loc.y, 169);
        let bottom48 =
            follow_stacked_outer(rect(400, 652, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(bottom48.loc.y, 622);
        let bottom49 =
            follow_stacked_outer(rect(400, 651, 100, 100), donor_old, donor_new).unwrap();
        assert_eq!(bottom49.loc.y, 671);

        assert_eq!(follow_stacked_outer(rect(400, 300, 100, 100), donor_old, donor_old), None);
    }
}
