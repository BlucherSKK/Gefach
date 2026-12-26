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

use smithay::utils::{Logical, Point, Rectangle, Size, Transform};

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

/// Choose the primary output index from a slice of `(width, height)` resolutions.
///
/// If `explicit_primary` points to a valid index, it always wins.
/// Otherwise the output with the largest pixel area (`width * height`) is selected.
/// When multiple outputs tie for the largest area, one is chosen deterministically
/// from `random_seed` (`tied[random_seed % tied.len()]`).
pub fn choose_primary_output_index(
    resolutions: &[(i32, i32)],
    explicit_primary: Option<usize>,
    random_seed: u64,
) -> Option<usize> {
    if resolutions.is_empty() {
        return None;
    }
    if let Some(idx) = explicit_primary
        && idx < resolutions.len()
    {
        return Some(idx);
    }

    let max_area =
        resolutions.iter().map(|&(w, h)| (w.max(0) as i64) * (h.max(0) as i64)).max().unwrap_or(0);
    let tied: Vec<usize> = resolutions
        .iter()
        .enumerate()
        .filter_map(|(i, &(w, h))| {
            let area = (w.max(0) as i64) * (h.max(0) as i64);
            (area == max_area).then_some(i)
        })
        .collect();
    if tied.is_empty() {
        return Some(0);
    }
    Some(tied[(random_seed as usize) % tied.len()])
}
