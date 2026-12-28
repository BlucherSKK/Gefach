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
//! Spinning ASCII torus drawn until the first client buffer is on screen.
//!
//! The projection is Andy Sloane's donut: a unit torus, two rotation angles,
//! and a 12-step luminance ramp of ASCII characters.

use std::cell::RefCell;

use tiny_skia::Pixmap;

use crate::theme::color::Rgba;
use crate::theme::font::{FontRenderer, Justification};
use crate::types::{Fourcc, Logical, PixelBuffer, Point, Size, Transform};

thread_local! {
    static DONUT_PIX: RefCell<Option<Pixmap>> = const { RefCell::new(None) };
}

const COLS: usize = 80;
const ROWS: usize = 26;
const RAMP: &[u8] = b".,-~:;=!*#$@";

/// Character grid for one frame. `b' '` is empty; other bytes are the ramp.
pub(crate) fn donut_grid(angle_a: f32, angle_b: f32, cols: usize, rows: usize) -> Vec<u8> {
    let mut screen = vec![b' '; cols.saturating_mul(rows)];
    if cols < 4 || rows < 4 {
        return screen;
    }
    let mut depth = vec![0f32; cols * rows];
    let sin_a = angle_a.sin();
    let cos_a = angle_a.cos();
    let sin_b = angle_b.sin();
    let cos_b = angle_b.cos();
    let x0 = cols as f32 * 0.5;
    let y0 = rows as f32 * 0.5;
    let x_scale = cols as f32 * (30.0 / 80.0);
    let y_scale = rows as f32 * (15.0 / 22.0);
    let tau = std::f32::consts::TAU;

    let mut phi = 0.0f32;
    while phi < tau {
        let sin_phi = phi.sin();
        let cos_phi = phi.cos();
        let mut theta = 0.0f32;
        while theta < tau {
            let sin_theta = theta.sin();
            let cos_theta = theta.cos();
            let h = cos_phi + 2.0;
            let denom = sin_theta * h * sin_a + sin_phi * cos_a + 5.0;
            if denom.abs() > 1.0e-4 {
                let dist = 1.0 / denom;
                let t = sin_theta * h * cos_a - sin_phi * sin_a;
                let x = x0 + x_scale * dist * (cos_theta * h * cos_b - t * sin_b);
                let y = y0 + y_scale * dist * (cos_theta * h * sin_b + t * cos_b);
                let xi = x as i32;
                let yi = y as i32;
                if xi > 0 && yi > 0 && (xi as usize) < cols && (yi as usize) < rows {
                    let cell = (yi as usize) * cols + (xi as usize);
                    if dist > depth[cell] {
                        depth[cell] = dist;
                        let lum =
                            (8.0 * ((sin_phi * sin_a - sin_theta * cos_phi * cos_a) * cos_b
                                - sin_theta * cos_phi * sin_a
                                - sin_phi * cos_a
                                - cos_theta * cos_phi * sin_b)) as i32;
                        let idx = if lum > 0 {
                            lum.min(11) as usize
                        } else {
                            0
                        };
                        screen[cell] = RAMP[idx];
                    }
                }
            }
            theta += 0.02;
        }
        phi += 0.07;
    }
    screen
}

fn ramp_color(ch: u8) -> Rgba {
    let idx = RAMP.iter().position(|c| *c == ch).unwrap_or(0);
    let t = idx as f32 / 11.0;
    let t = t * t;
    Rgba::rgb((70.0 + 185.0 * t) as u8, (150.0 + 90.0 * t) as u8, (60.0 + 50.0 * t) as u8)
}

fn cell_metrics(font: &FontRenderer, out_w: i32, out_h: i32) -> Option<(f32, f32, f32)> {
    if out_w < 32 || out_h < 32 {
        return None;
    }
    let mut px = (out_h as f32 * 0.58 / ROWS as f32).clamp(8.0, 42.0);
    for _ in 0..8 {
        let cell_w = font.measure_text("@", px).max(px * 0.55).ceil().max(4.0);
        let cell_h = font.line_height(px).ceil().max(px);
        let grid_w = cell_w * COLS as f32;
        let grid_h = cell_h * ROWS as f32;
        if grid_w <= out_w as f32 * 0.94 && grid_h <= out_h as f32 * 0.90 {
            return Some((px, cell_w, cell_h));
        }
        px *= 0.82;
        if px < 6.0 {
            break;
        }
    }
    let px = 8.0f32;
    let cell_w = font.measure_text("@", px).max(5.0).ceil();
    let cell_h = font.line_height(px).ceil().max(8.0);
    Some((px, cell_w, cell_h))
}

/// Raster the current donut, centered on an output of `out_w` by `out_h`.
pub(crate) fn donut_frame(
    font: &FontRenderer,
    out_w: i32,
    out_h: i32,
    angle_a: f32,
    angle_b: f32,
) -> Option<(PixelBuffer, Point<i32, Logical>, Size<i32, Logical>)> {
    let (px, cell_w, cell_h) = cell_metrics(font, out_w, out_h)?;
    let grid = donut_grid(angle_a, angle_b, COLS, ROWS);
    let pix_w = (cell_w * COLS as f32).round().max(1.0) as u32;
    let pix_h = (cell_h * ROWS as f32).round().max(1.0) as u32;
    let size = Size::new(pix_w as i32, pix_h as i32);
    let pos = Point::new((out_w - size.w) / 2, (out_h - size.h) / 2);
    let buffer = DONUT_PIX.with(|slot| {
        let mut slot = slot.borrow_mut();
        let pixmap = match slot.as_mut() {
            Some(pixmap) if pixmap.width() == pix_w && pixmap.height() == pix_h => pixmap,
            _ => {
                *slot = Pixmap::new(pix_w, pix_h);
                slot.as_mut()?
            }
        };
        pixmap.data_mut().fill(0);
        for row in 0..ROWS {
            for col in 0..COLS {
                let ch = grid[row * COLS + col];
                if ch == b' ' {
                    continue;
                }
                let text = [ch];
                let text = std::str::from_utf8(&text).unwrap_or(".");
                font.draw_text(
                    pixmap,
                    text,
                    col as f32 * cell_w,
                    row as f32 * cell_h,
                    cell_w,
                    cell_h,
                    px,
                    ramp_color(ch),
                    Justification::Center,
                );
            }
        }
        Some(PixelBuffer::from_slice(
            pixmap.data(),
            Fourcc::ABGR8888,
            (pix_w as i32, pix_h as i32),
            1,
            Transform::Normal,
        ))
    })?;
    Some((buffer, pos, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn donut_grid_is_a_ring_and_spins() {
        let grid = donut_grid(0.0, 0.0, COLS, ROWS);
        let lit = grid.iter().filter(|c| **c != b' ').count();
        assert!(lit > 80, "torus should light a band of cells, lit={lit}");
        assert!(lit < COLS * ROWS / 2, "most of the grid stays empty, lit={lit}");
        let center = grid[(ROWS / 2) * COLS + COLS / 2];
        assert_eq!(center, b' ', "the middle of the torus is a hole");
        let spun = donut_grid(1.1, 0.6, COLS, ROWS);
        assert_ne!(grid, spun);
    }

    #[test]
    fn donut_frame_paints_glyphs() {
        let font = FontRenderer::without_system_font();
        let (buf, pos, size) = donut_frame(&font, 1280, 720, 0.4, 0.2).expect("pixmap");
        assert!(size.w > 0 && size.h > 0);
        assert!(pos.x >= 0 && pos.y >= 0);
        assert!(buf.bytes.lock().chunks(4).any(|px| px.iter().any(|b| *b != 0)));
    }
}
