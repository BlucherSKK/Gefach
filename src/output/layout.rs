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
//! Multi-output logical layout, bounding boxes, and smooth cross-monitor pointer clamping.

use crate::types::{Logical, Point, Rectangle, Size, Transform};

/// Compute the logical size of an output after applying transform (rotation/flip) and scale.
pub fn logical_output_size(
    mode_w: i32,
    mode_h: i32,
    transform: Transform,
    scale: f64,
) -> Size<i32, Logical> {
    let (tw, th) = match transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => {
            (mode_h, mode_w)
        }
        _ => (mode_w, mode_h),
    };
    let s = if scale > 0.1 {
        scale
    } else {
        1.0
    };
    Size::from((
        ((tw as f64) / s).round().max(1.0) as i32,
        ((th as f64) / s).round().max(1.0) as i32,
    ))
}

/// Compute the union bounding box of a list of enabled output logical rectangles.
pub fn layout_bounding_box(rects: &[Rectangle<i32, Logical>]) -> Rectangle<i32, Logical> {
    let Some(first) = rects.first() else {
        return Rectangle::new(Point::from((0, 0)), Size::from((1280, 720)));
    };
    let mut min_x = first.loc.x;
    let mut min_y = first.loc.y;
    let mut max_x = first.loc.x + first.size.w;
    let mut max_y = first.loc.y + first.size.h;
    for r in &rects[1..] {
        min_x = min_x.min(r.loc.x);
        min_y = min_y.min(r.loc.y);
        max_x = max_x.max(r.loc.x + r.size.w);
        max_y = max_y.max(r.loc.y + r.size.h);
    }
    Rectangle::new(
        Point::from((min_x, min_y)),
        Size::from(((max_x - min_x).max(1), (max_y - min_y).max(1))),
    )
}

/// Clamp a proposed pointer position to stay inside the union of all enabled outputs.
///
/// When crossing between outputs of different heights (e.g., from Primary 1280x720 at y=0..720
/// onto Left 720x480 at y=120..600), clamps smoothly to the closest point inside the nearest
/// output so the cursor never gets stuck in dead space or lost off-screen.
pub fn clamp_pointer_to_outputs(
    proposed: Point<f64, Logical>,
    rects: &[Rectangle<i32, Logical>],
) -> Point<f64, Logical> {
    if rects.is_empty() {
        return proposed;
    }

    // If inside any enabled output already, accept directly.
    for r in rects {
        let min_x = r.loc.x as f64;
        let min_y = r.loc.y as f64;
        let max_x = (r.loc.x + r.size.w - 1).max(r.loc.x) as f64;
        let max_y = (r.loc.y + r.size.h - 1).max(r.loc.y) as f64;
        if proposed.x >= min_x && proposed.x <= max_x && proposed.y >= min_y && proposed.y <= max_y
        {
            return proposed;
        }
    }

    // Otherwise clamp to the nearest point inside any enabled output rectangle.
    let mut best = proposed;
    let mut best_dist_sq = f64::MAX;
    for r in rects {
        let min_x = r.loc.x as f64;
        let min_y = r.loc.y as f64;
        let max_x = (r.loc.x + r.size.w - 1).max(r.loc.x) as f64;
        let max_y = (r.loc.y + r.size.h - 1).max(r.loc.y) as f64;
        let cx = proposed.x.clamp(min_x, max_x);
        let cy = proposed.y.clamp(min_y, max_y);
        let dx = proposed.x - cx;
        let dy = proposed.y - cy;
        let d2 = dx * dx + dy * dy;
        if d2 < best_dist_sq {
            best_dist_sq = d2;
            best = Point::from((cx, cy));
        }
    }
    best
}

/// Find the output rectangle index containing `pt`, falling back to the nearest output.
pub fn output_index_at(
    pt: Point<f64, Logical>,
    rects: &[Rectangle<i32, Logical>],
) -> Option<usize> {
    if rects.is_empty() {
        return None;
    }
    for (i, r) in rects.iter().enumerate() {
        if pt.x >= r.loc.x as f64
            && pt.y >= r.loc.y as f64
            && pt.x < (r.loc.x + r.size.w) as f64
            && pt.y < (r.loc.y + r.size.h) as f64
        {
            return Some(i);
        }
    }
    let mut best_idx = 0;
    let mut best_dist_sq = f64::MAX;
    for (i, r) in rects.iter().enumerate() {
        let min_x = r.loc.x as f64;
        let min_y = r.loc.y as f64;
        let max_x = (r.loc.x + r.size.w - 1).max(r.loc.x) as f64;
        let max_y = (r.loc.y + r.size.h - 1).max(r.loc.y) as f64;
        let cx = pt.x.clamp(min_x, max_x);
        let cy = pt.y.clamp(min_y, max_y);
        let dx = pt.x - cx;
        let dy = pt.y - cy;
        let d2 = dx * dx + dy * dy;
        if d2 < best_dist_sq {
            best_dist_sq = d2;
            best_idx = i;
        }
    }
    Some(best_idx)
}

/// Pick the best mode index matching `(target_w, target_h, target_refresh_mhz)` from a list of modes.
pub fn select_best_mode_index(
    modes: &[(i32, i32, i32, bool)], // (width, height, refresh_mhz, preferred)
    target_w: i32,
    target_h: i32,
    target_refresh_mhz: Option<i32>,
) -> Option<usize> {
    if modes.is_empty() {
        return None;
    }
    let mut best_idx = None;
    let mut best_score = i64::MAX;
    for (idx, &(w, h, r, preferred)) in modes.iter().enumerate() {
        if w != target_w || h != target_h {
            continue;
        }
        let refresh_diff = match target_refresh_mhz {
            Some(tr) => (r - tr).abs() as i64,
            None => {
                if preferred {
                    0
                } else {
                    1000
                }
            }
        };
        if refresh_diff < best_score {
            best_score = refresh_diff;
            best_idx = Some(idx);
        }
    }
    best_idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new(Point::from((x, y)), Size::from((w, h)))
    }

    #[test]
    fn logical_output_size_all_transforms_scales_and_rounding() {
        let transforms = [
            (Transform::Normal, false),
            (Transform::_90, true),
            (Transform::_180, false),
            (Transform::_270, true),
            (Transform::Flipped, false),
            (Transform::Flipped90, true),
            (Transform::Flipped180, false),
            (Transform::Flipped270, true),
        ];
        for (tf, swap) in transforms {
            let expected = if swap {
                Size::from((720, 1280))
            } else {
                Size::from((1280, 720))
            };
            assert_eq!(logical_output_size(1280, 720, tf, 1.0), expected, "{tf:?}");
        }
        assert_eq!(
            logical_output_size(2560, 1440, Transform::Normal, 2.0),
            Size::from((1280, 720))
        );
        assert_eq!(
            logical_output_size(1921, 1081, Transform::Normal, 1.5),
            Size::from((1281, 721))
        );
        assert_eq!(
            logical_output_size(1920, 1080, Transform::Normal, 0.1),
            Size::from((1920, 1080))
        );
        assert_eq!(
            logical_output_size(1920, 1080, Transform::Normal, 0.0),
            Size::from((1920, 1080))
        );
        assert_eq!(
            logical_output_size(1920, 1080, Transform::Normal, -2.0),
            Size::from((1920, 1080))
        );
        assert_eq!(logical_output_size(1, 1, Transform::Normal, 100.0), Size::from((1, 1)));
    }

    #[test]
    fn clamp_pointer_to_outputs_empty_inside_edges_and_ties() {
        let proposed = Point::from((50.0, 60.0));
        assert_eq!(clamp_pointer_to_outputs(proposed, &[]), proposed);

        let rects = [rect(0, 0, 100, 100), rect(120, 0, 100, 100)];
        for p in [
            Point::from((0.0, 0.0)),
            Point::from((99.0, 99.0)),
            Point::from((50.0, 0.0)),
            Point::from((120.0, 0.0)),
            Point::from((219.0, 99.0)),
        ] {
            assert_eq!(clamp_pointer_to_outputs(p, &rects), p, "{p:?}");
        }
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((-10.0, 50.0)), &rects),
            Point::from((0.0, 50.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((250.0, 50.0)), &rects),
            Point::from((219.0, 50.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((50.0, -5.0)), &rects),
            Point::from((50.0, 0.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((50.0, 150.0)), &rects),
            Point::from((50.0, 99.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(
                Point::from((109.5, 50.0)),
                &[rect(0, 0, 100, 100), rect(120, 0, 100, 100)]
            ),
            Point::from((99.0, 50.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(
                Point::from((109.5, 50.0)),
                &[rect(120, 0, 100, 100), rect(0, 0, 100, 100)]
            ),
            Point::from((120.0, 50.0))
        );

        let one = [rect(10, 20, 1, 1)];
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((10.0, 20.0)), &one),
            Point::from((10.0, 20.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((11.5, 20.5)), &one),
            Point::from((10.0, 20.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((8.0, 18.0)), &one),
            Point::from((10.0, 20.0))
        );

        // Just past the right/bottom edge of an output is clamped to size - 1.
        let edge = [rect(0, 0, 100, 100)];
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((100.0, 0.0)), &edge),
            Point::from((99.0, 0.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((0.0, 100.0)), &edge),
            Point::from((0.0, 99.0))
        );
        // Far outside right/bottom with nonzero origin catches the max-bound
        // arithmetic inside the "already inside" loop.
        let horizontal_far = [rect(0, 0, 100, 100), rect(120, 0, 100, 100)];
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((220.0, 0.0)), &horizontal_far),
            Point::from((219.0, 0.0))
        );
        let vertical_far = [rect(0, 0, 100, 100), rect(0, 120, 100, 100)];
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((0.0, 220.0)), &vertical_far),
            Point::from((0.0, 219.0))
        );
        // Different vertical positions exercise dy and the d2 sum/product terms.
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((-20.0, 110.0)), &vertical_far),
            Point::from((0.0, 120.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((-20.0, -20.0)), &vertical_far),
            Point::from((0.0, 0.0))
        );

        // Equal-distance tie keeps the first output.
        let tie = [rect(0, 0, 10, 10), rect(20, 0, 10, 10)];
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((14.5, 5.0)), &tie),
            Point::from((9.0, 5.0))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((14.5, 5.0)), &[tie[1], tie[0]]),
            Point::from((20.0, 5.0))
        );
    }

    #[test]
    fn output_index_at_contains_half_open_bounds_and_falls_back_nearest() {
        let rects = [rect(0, 0, 100, 100), rect(100, 0, 100, 100), rect(0, 100, 100, 100)];
        assert_eq!(output_index_at(Point::from((0.0, 0.0)), &[]), None);
        assert_eq!(output_index_at(Point::from((0.0, 0.0)), &rects), Some(0));
        assert_eq!(output_index_at(Point::from((99.999, 99.999)), &rects), Some(0));
        assert_eq!(output_index_at(Point::from((100.0, 50.0)), &rects), Some(1));
        assert_eq!(output_index_at(Point::from((199.999, 99.999)), &rects), Some(1));
        assert_eq!(output_index_at(Point::from((50.0, 100.0)), &rects), Some(2));
        assert_eq!(output_index_at(Point::from((200.0, 50.0)), &rects), Some(1));
        assert_eq!(output_index_at(Point::from((50.0, 200.0)), &rects), Some(2));
        assert_eq!(output_index_at(Point::from((-10.0, -10.0)), &rects), Some(0));
        assert_eq!(output_index_at(Point::from((250.0, 50.0)), &[rect(0, 0, 100, 100)]), Some(0));

        let one = [rect(10, 20, 1, 1)];
        assert_eq!(output_index_at(Point::from((10.0, 20.0)), &one), Some(0));
        assert_eq!(output_index_at(Point::from((10.5, 20.5)), &one), Some(0));
        assert_eq!(output_index_at(Point::from((8.0, 18.0)), &one), Some(0));

        let tie = [rect(0, 0, 10, 10), rect(20, 0, 10, 10)];
        assert_eq!(output_index_at(Point::from((14.5, 5.0)), &tie), Some(0));
        assert_eq!(output_index_at(Point::from((14.5, 5.0)), &[tie[1], tie[0]]), Some(0));

        // Vertical gap/corner points catch the max_y arithmetic and dy/d2 terms.
        let vertical = [rect(0, 0, 100, 100), rect(0, 120, 100, 100)];
        assert_eq!(output_index_at(Point::from((-20.0, 110.0)), &vertical), Some(1));
        assert_eq!(output_index_at(Point::from((-20.0, 61.0)), &vertical), Some(0));
        assert_eq!(output_index_at(Point::from((-20.0, -20.0)), &vertical), Some(0));
        let horizontal = [rect(0, 0, 100, 100), rect(120, 0, 100, 100)];
        assert_eq!(output_index_at(Point::from((110.0, -20.0)), &horizontal), Some(1));
        assert_eq!(output_index_at(Point::from((61.0, -20.0)), &horizontal), Some(0));
        assert_eq!(output_index_at(Point::from((-20.0, -20.0)), &horizontal), Some(0));
    }

    #[test]
    fn select_best_mode_index_filters_dimensions_refresh_and_preference() {
        assert_eq!(select_best_mode_index(&[], 1920, 1080, Some(60_000)), None);
        let modes = [
            (1280, 1080, 60_000, true),
            (1920, 720, 60_000, true),
            (1920, 1080, 60_000, false),
            (1920, 1080, 120_000, true),
            (1920, 1080, 50_000, true),
        ];
        assert_eq!(select_best_mode_index(&modes, 1920, 1080, None), Some(3));
        assert_eq!(select_best_mode_index(&modes, 1920, 1080, Some(50_000)), Some(4));
        assert_eq!(select_best_mode_index(&modes, 1920, 1080, Some(55_000)), Some(2));
        assert_eq!(select_best_mode_index(&modes, 1920, 1080, Some(61_000)), Some(2));
        assert_eq!(select_best_mode_index(&modes, 1920, 1080, Some(200_000)), Some(3));
        assert_eq!(select_best_mode_index(&modes, 1920, 1080, Some(105_000)), Some(3));
        assert_eq!(select_best_mode_index(&modes, 1024, 768, Some(60_000)), None);
        assert_eq!(select_best_mode_index(&[(640, 480, 60_000, false)], 640, 480, None), Some(0));
        // Equal refresh distance keeps the first matching mode.
        let tied = [(1920, 1080, 60_000, false), (1920, 1080, 120_000, false)];
        assert_eq!(select_best_mode_index(&tied, 1920, 1080, Some(90_000)), Some(0));
    }
}
