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
//! Window placement policies (`cascade`, `automatic`, `center`, `cursor`).

use crate::types::{Logical, Point, Rectangle, Size};

use crate::config::rcxml::{PlacementPolicy, RcXml};
use crate::view::ssd::SsdMetrics;

/// Compute initial client-content top-left position for a newly mapped window.
pub fn place_window(
    policy: PlacementPolicy,
    client_size: Size<i32, Logical>,
    metrics: SsdMetrics,
    usable_area: Rectangle<i32, Logical>,
    cursor: Point<f64, Logical>,
    existing_outer_rects: &[Rectangle<i32, Logical>],
    cascade_index: usize,
    rc: &RcXml,
) -> Point<i32, Logical> {
    let outer_w = client_size.w.saturating_add(metrics.border_width.saturating_mul(2));
    let outer_h = client_size
        .h
        .saturating_add(metrics.border_width.saturating_mul(2))
        .saturating_add(metrics.titlebar_height);

    let clamp_to_usable = |ox: i32, oy: i32| -> Point<i32, Logical> {
        let min_x = usable_area.loc.x;
        let min_y = usable_area.loc.y;
        // A window wider than the usable area used to make `max < min`, and
        // `i32::clamp` panics on that.
        let max_x =
            usable_area.loc.x.saturating_add(usable_area.size.w).saturating_sub(outer_w).max(min_x);
        let max_y =
            usable_area.loc.y.saturating_add(usable_area.size.h).saturating_sub(outer_h).max(min_y);
        let final_ox = ox.clamp(min_x, max_x);
        let final_oy = oy.clamp(min_y, max_y);
        Point::from((
            final_ox + metrics.border_width,
            final_oy + metrics.border_width + metrics.titlebar_height,
        ))
    };

    match policy {
        PlacementPolicy::Center => {
            let ox =
                usable_area.loc.x.saturating_add(usable_area.size.w.saturating_sub(outer_w) / 2);
            let oy =
                usable_area.loc.y.saturating_add(usable_area.size.h.saturating_sub(outer_h) / 2);
            clamp_to_usable(ox, oy)
        }
        PlacementPolicy::Cursor => {
            let ox = cursor.x.round() as i32 - outer_w / 2;
            let oy = cursor.y.round() as i32 - outer_h / 2;
            clamp_to_usable(ox, oy)
        }
        PlacementPolicy::Cascade => {
            let step_x = rc.cascade_offset_x.max(12);
            let step_y = rc.cascade_offset_y.max(12);
            let max_steps_x =
                (usable_area.size.w.saturating_sub(outer_w).max(0) / step_x).max(1) as usize;
            let max_steps_y =
                (usable_area.size.h.saturating_sub(outer_h).max(0) / step_y).max(1) as usize;
            let steps = max_steps_x.min(max_steps_y).max(1);
            let idx = cascade_index % steps;
            let ox = usable_area
                .loc
                .x
                .saturating_add(rc.gap)
                .saturating_add((idx as i32).saturating_add(1).saturating_mul(step_x));
            let oy = usable_area
                .loc
                .y
                .saturating_add(rc.gap)
                .saturating_add((idx as i32).saturating_add(1).saturating_mul(step_y));
            clamp_to_usable(ox, oy)
        }
        PlacementPolicy::Automatic => {
            // Grid search for position minimizing overlap area with existing windows.
            let step = 32;
            let min_x = usable_area.loc.x.saturating_add(rc.gap);
            let min_y = usable_area.loc.y.saturating_add(rc.gap);
            let max_x = usable_area
                .loc
                .x
                .saturating_add(usable_area.size.w)
                .saturating_sub(outer_w)
                .saturating_sub(rc.gap)
                .max(min_x);
            let max_y = usable_area
                .loc
                .y
                .saturating_add(usable_area.size.h)
                .saturating_sub(outer_h)
                .saturating_sub(rc.gap)
                .max(min_y);

            let mut best = (min_x, min_y);
            let mut best_overlap = i64::MAX;

            let mut y = min_y;
            while y <= max_y {
                let mut x = min_x;
                while x <= max_x {
                    let candidate =
                        Rectangle::new(Point::from((x, y)), Size::from((outer_w, outer_h)));
                    let mut overlap: i64 = 0;
                    for r in existing_outer_rects {
                        if let Some(inter) = candidate.intersection(*r) {
                            overlap += inter.size.w as i64 * inter.size.h as i64;
                        }
                    }
                    if overlap < best_overlap {
                        best_overlap = overlap;
                        best = (x, y);
                        if overlap == 0 {
                            return clamp_to_usable(best.0, best.1);
                        }
                    }
                    let next = x.saturating_add(step);
                    if next == x {
                        break;
                    }
                    x = next;
                }
                let next = y.saturating_add(step);
                if next == y {
                    break;
                }
                y = next;
            }
            clamp_to_usable(best.0, best.1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new(Point::from((x, y)), Size::from((w, h)))
    }

    fn metrics(bw: i32, th: i32) -> SsdMetrics {
        SsdMetrics {
            border_width: bw,
            titlebar_height: th,
            hit_margin: 0,
            corner_range: 0,
        }
    }

    fn rc_gap(gap: i32) -> RcXml {
        RcXml {
            gap,
            ..RcXml::default()
        }
    }

    #[test]
    fn center_policy_centers_clamps_and_keeps_border_title_offsets() {
        let usable = rect(100, 50, 1000, 600);
        let client = Size::from((400, 300));
        assert_eq!(
            place_window(
                PlacementPolicy::Center,
                client,
                metrics(5, 20),
                usable,
                Point::from((0.0, 0.0)),
                &[],
                0,
                &RcXml::default(),
            ),
            Point::from((400, 210))
        );
        // Odd subtraction and odd window width exercise `/ 2` in both axes.
        assert_eq!(
            place_window(
                PlacementPolicy::Center,
                Size::from((401, 301)),
                metrics(5, 20),
                rect(101, 51, 1001, 601),
                Point::from((0.0, 0.0)),
                &[],
                0,
                &RcXml::default(),
            ),
            Point::from((101 + (1001 - 411) / 2 + 5, 51 + (601 - 331) / 2 + 5 + 20))
        );
        // Window larger than usable clamps at its origin.
        assert_eq!(
            place_window(
                PlacementPolicy::Center,
                Size::from((200, 100)),
                metrics(5, 20),
                rect(100, 50, 100, 100),
                Point::from((0.0, 0.0)),
                &[],
                0,
                &RcXml::default(),
            ),
            Point::from((105, 75))
        );
    }

    #[test]
    fn cursor_policy_rounds_cursor_clamps_and_offsets() {
        let usable = rect(100, 50, 1000, 600);
        let rc = RcXml::default();
        assert_eq!(
            place_window(
                PlacementPolicy::Cursor,
                Size::from((401, 300)),
                metrics(5, 20),
                usable,
                Point::from((500.4, 350.6)),
                &[],
                0,
                &rc,
            ),
            Point::from((300, 211))
        );
        assert_eq!(
            place_window(
                PlacementPolicy::Cursor,
                Size::from((400, 300)),
                metrics(5, 20),
                usable,
                Point::from((105.0, 55.0)),
                &[],
                0,
                &rc,
            ),
            Point::from((105, 75))
        );
        assert_eq!(
            place_window(
                PlacementPolicy::Cursor,
                Size::from((400, 300)),
                metrics(5, 20),
                usable,
                Point::from((1200.0, 900.0)),
                &[],
                0,
                &rc,
            ),
            Point::from((690 + 5, 320 + 5 + 20))
        );
    }

    #[test]
    fn cascade_policy_steps_wraps_with_minimum_offsets_and_gap() {
        let usable = rect(100, 50, 1000, 600);
        let rc = RcXml::default();
        let args = || (PlacementPolicy::Cascade, Size::from((400, 300)), metrics(5, 20));
        assert_eq!(
            place_window(
                args().0,
                args().1,
                args().2,
                usable,
                Point::from((0.0, 0.0)),
                &[],
                0,
                &rc
            ),
            Point::from((145, 105))
        );
        assert_eq!(
            place_window(
                args().0,
                args().1,
                args().2,
                usable,
                Point::from((0.0, 0.0)),
                &[],
                10,
                &rc
            ),
            Point::from((185, 135))
        );
        assert_eq!(
            place_window(
                args().0,
                args().1,
                args().2,
                usable,
                Point::from((0.0, 0.0)),
                &[],
                8,
                &rc
            ),
            Point::from((465, 345))
        );

        let mut custom = RcXml::default();
        custom.gap = 7;
        custom.cascade_offset_x = 5;
        custom.cascade_offset_y = 10;
        assert_eq!(
            place_window(
                PlacementPolicy::Cascade,
                Size::from((150, 50)),
                metrics(5, 10),
                rect(0, 0, 200, 100),
                Point::from((0.0, 0.0)),
                &[],
                3,
                &custom,
            ),
            Point::from((36, 45))
        );
        assert_eq!(
            place_window(
                PlacementPolicy::Cascade,
                Size::from((100, 100)),
                metrics(5, 10),
                rect(0, 0, 50, 50),
                Point::from((0.0, 0.0)),
                &[],
                7,
                &rc,
            ),
            Point::from((5, 15))
        );
    }

    #[test]
    fn automatic_policy_finds_first_zero_overlap_and_sums_overlaps() {
        let rc = RcXml::default();
        let usable = rect(0, 0, 300, 200);
        let client = Size::from((64, 32));
        let m = metrics(0, 0);
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                client,
                m,
                usable,
                Point::from((0.0, 0.0)),
                &[],
                0,
                &rc
            ),
            Point::from((0, 0))
        );
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                client,
                m,
                usable,
                Point::from((0.0, 0.0)),
                &[rect(0, 0, 64, 32)],
                0,
                &rc,
            ),
            Point::from((64, 0))
        );
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                client,
                m,
                usable,
                Point::from((0.0, 0.0)),
                &[rect(0, 0, 300, 32)],
                0,
                &rc,
            ),
            Point::from((0, 32))
        );
        // Two overlapping existing windows: sum (not difference/product) determines best y.
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                Size::from((64, 32)),
                m,
                rect(0, 0, 64, 64),
                Point::from((0.0, 0.0)),
                &[rect(0, 0, 64, 40), rect(0, 0, 64, 16)],
                0,
                &rc,
            ),
            Point::from((0, 32))
        );
        // Grid boundaries include max_x and max_y.
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                Size::from((64, 32)),
                m,
                rect(0, 0, 96, 32),
                Point::from((0.0, 0.0)),
                &[rect(0, 0, 32, 32)],
                0,
                &rc,
            ),
            Point::from((32, 0))
        );
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                Size::from((64, 32)),
                m,
                rect(0, 0, 64, 96),
                Point::from((0.0, 0.0)),
                &[rect(0, 0, 64, 64)],
                0,
                &rc,
            ),
            Point::from((0, 64))
        );
        // Gap shifts min and max grid bounds.
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                Size::from((32, 32)),
                m,
                rect(0, 0, 120, 120),
                Point::from((0.0, 0.0)),
                &[rect(10, 10, 32, 32)],
                0,
                &rc_gap(10),
            ),
            Point::from((42, 10))
        );
        // Window larger than usable area stays at the gap origin.
        assert_eq!(
            place_window(
                PlacementPolicy::Automatic,
                Size::from((32, 32)),
                m,
                rect(0, 0, 20, 20),
                Point::from((0.0, 0.0)),
                &[],
                0,
                &rc_gap(10),
            ),
            Point::from((0, 0))
        );
    }
}
