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
