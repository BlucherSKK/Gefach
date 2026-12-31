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
//! Minimal premultiplied RGBA8 drawing canvas shared by Gefach dockapp modules.

use crate::DockappRgba;

pub struct Canvas<'a> {
    pub data: &'a mut [u8],
    pub width: u32,
    pub height: u32,
}

#[inline]
fn premul(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

impl<'a> Canvas<'a> {
    pub fn new(data: &'a mut [u8], width: u32, height: u32) -> Self {
        Self {
            data,
            width,
            height,
        }
    }

    pub fn clear(&mut self, color: DockappRgba) {
        let px =
            [premul(color.r, color.a), premul(color.g, color.a), premul(color.b, color.a), color.a];
        let count = (self.width as usize).saturating_mul(self.height as usize);
        let max_px = (self.data.len() / 4).min(count);
        for chunk in self.data[..max_px * 4].chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
    }

    #[inline]
    pub fn set_pixel(&mut self, x: i32, y: i32, color: DockappRgba) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let idx = (y as usize * self.width as usize + x as usize) * 4;
        if idx + 4 > self.data.len() {
            return;
        }
        self.data[idx] = premul(color.r, color.a);
        self.data[idx + 1] = premul(color.g, color.a);
        self.data[idx + 2] = premul(color.b, color.a);
        self.data[idx + 3] = color.a;
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: DockappRgba, cov: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let a = ((color.a as f32 / 255.0) * cov).clamp(0.0, 1.0);
        if a <= 0.002 {
            return;
        }
        let idx = (y as usize * self.width as usize + x as usize) * 4;
        if idx + 4 > self.data.len() {
            return;
        }
        let inv = 1.0 - a;
        self.data[idx] =
            (color.r as f32 * a + self.data[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        self.data[idx + 1] =
            (color.g as f32 * a + self.data[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        self.data[idx + 2] =
            (color.b as f32 * a + self.data[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        self.data[idx + 3] =
            (255.0 * a + self.data[idx + 3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: DockappRgba) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = x.saturating_add(w).min(self.width as i32);
        let y1 = y.saturating_add(h).min(self.height as i32);
        if color.a == 255 {
            for py in y0..y1 {
                for px in x0..x1 {
                    self.set_pixel(px, py, color);
                }
            }
        } else {
            for py in y0..y1 {
                for px in x0..x1 {
                    self.blend_pixel(px, py, color, 1.0);
                }
            }
        }
    }

    pub fn fill_vgradient(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        top: DockappRgba,
        bottom: DockappRgba,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = x.saturating_add(w).min(self.width as i32);
        let y1 = y.saturating_add(h).min(self.height as i32);
        let denom = (h - 1).max(1) as f32;
        for py in y0..y1 {
            let t = ((py - y) as f32 / denom).clamp(0.0, 1.0);
            let lerp = |a: u8, b: u8| -> u8 {
                (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
            };
            let c = DockappRgba::new(
                lerp(top.r, bottom.r),
                lerp(top.g, bottom.g),
                lerp(top.b, bottom.b),
                lerp(top.a, bottom.a),
            );
            for px in x0..x1 {
                self.set_pixel(px, py, c);
            }
        }
    }

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: DockappRgba) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    pub fn draw_bevel_inset(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        light: DockappRgba,
        dark: DockappRgba,
    ) {
        if w < 2 || h < 2 {
            return;
        }
        self.fill_rect(x, y, w, 1, dark);
        self.fill_rect(x, y, 1, h, dark);
        self.fill_rect(x, y + h - 1, w, 1, light);
        self.fill_rect(x + w - 1, y, 1, h, light);
    }

    pub fn draw_bevel_raised(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        light: DockappRgba,
        dark: DockappRgba,
    ) {
        self.draw_bevel_inset(x, y, w, h, dark, light);
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: DockappRgba) {
        let r = radius.max(0.0);
        let x0 = (cx - r - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - r - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + r + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + r + 1.0).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        color: DockappRgba,
    ) {
        let r = radius.max(0.0);
        let ht = (thickness * 0.5).max(0.5);
        let x0 = (cx - r - ht - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - r - ht - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + r + ht + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + r + ht + 1.0).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (ht + 0.5 - (dist - r).abs()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    pub fn fill_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, color: DockappRgba) {
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let x0 = (cx - rx - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - ry - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + rx + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + ry + 1.0).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            let ny = (py as f32 + 0.5 - cy) / ry;
            for px in x0..x1 {
                let nx = (px as f32 + 0.5 - cx) / rx;
                let d = (nx * nx + ny * ny).sqrt();
                let edge_px = (1.0 - d) * rx.min(ry);
                let cov = (edge_px + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: DockappRgba,
    ) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let ht = (thickness * 0.5).max(0.5);
        let pad = ht + 1.0;
        let bx0 = x0.min(x1).sub_pad(pad).max(0.0) as i32;
        let by0 = y0.min(y1).sub_pad(pad).max(0.0) as i32;
        let bx1 = (x0.max(x1) + pad).ceil().min(self.width as f32) as i32;
        let by1 = (y0.max(y1) + pad).ceil().min(self.height as f32) as i32;
        for py in by0..by1 {
            let pcy = py as f32 + 0.5;
            for px in bx0..bx1 {
                let pcx = px as f32 + 0.5;
                let t = if len_sq > 1e-6 {
                    (((pcx - x0) * dx + (pcy - y0) * dy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = x0 + dx * t;
                let cy = y0 + dy * t;
                let dist = ((pcx - cx).powi(2) + (pcy - cy).powi(2)).sqrt();
                let cov = (ht + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, cov);
                }
            }
        }
    }

    /// Blit a premultiplied RGBA8 image onto the canvas at `(dst_x, dst_y)`.
    pub fn blit_rgba(&mut self, src: &[u8], src_w: u32, src_h: u32, dst_x: i32, dst_y: i32) {
        let need = (src_w as usize).saturating_mul(src_h as usize).saturating_mul(4);
        if src.len() < need {
            return;
        }
        for sy in 0..src_h as i32 {
            let py = dst_y + sy;
            if py < 0 || py >= self.height as i32 {
                continue;
            }
            for sx in 0..src_w as i32 {
                let px = dst_x + sx;
                if px < 0 || px >= self.width as i32 {
                    continue;
                }
                let si = (sy as usize * src_w as usize + sx as usize) * 4;
                let di = (py as usize * self.width as usize + px as usize) * 4;
                let sa = src[si + 3];
                if sa == 0 {
                    continue;
                }
                if sa == 255 {
                    self.data[di..di + 4].copy_from_slice(&src[si..si + 4]);
                } else {
                    let inv = (255 - sa) as u32;
                    self.data[di] =
                        (src[si] as u32 + (self.data[di] as u32 * inv + 127) / 255).min(255) as u8;
                    self.data[di + 1] = (src[si + 1] as u32
                        + (self.data[di + 1] as u32 * inv + 127) / 255)
                        .min(255) as u8;
                    self.data[di + 2] = (src[si + 2] as u32
                        + (self.data[di + 2] as u32 * inv + 127) / 255)
                        .min(255) as u8;
                    self.data[di + 3] =
                        (sa as u32 + (self.data[di + 3] as u32 * inv + 127) / 255).min(255) as u8;
                }
            }
        }
    }

    /// Crisp 7-segment digit inside `(x, y, w, h)`. Bits: a=0,b=1,c=2,d=3,e=4,f=5,g=6.
    pub fn draw_7seg_digit(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        digit: u8,
        color: DockappRgba,
    ) {
        const MASKS: [u8; 10] = [
            0b011_1111, // 0
            0b000_0110, // 1
            0b101_1011, // 2
            0b100_1111, // 3
            0b110_0110, // 4
            0b110_1101, // 5
            0b111_1101, // 6
            0b000_0111, // 7
            0b111_1111, // 8
            0b110_1111, // 9
        ];
        if w < 3 || h < 5 || digit > 9 {
            return;
        }
        let mask = MASKS[digit as usize];
        let t = (w.min(h / 2) / 3).max(1).min(3);
        let mid_y = y + (h - t) / 2;
        if mask & 1 != 0 {
            self.fill_rect(x + 1, y, w - 2, t, color); // a (top)
        }
        if mask & 2 != 0 {
            self.fill_rect(x + w - t, y + 1, t, (h / 2) - 1, color); // b (top-right)
        }
        if mask & 4 != 0 {
            self.fill_rect(x + w - t, mid_y + t / 2, t, h - (mid_y - y) - t / 2 - 1, color); // c
        }
        if mask & 8 != 0 {
            self.fill_rect(x + 1, y + h - t, w - 2, t, color); // d (bottom)
        }
        if mask & 16 != 0 {
            self.fill_rect(x, mid_y + t / 2, t, h - (mid_y - y) - t / 2 - 1, color); // e (bottom-left)
        }
        if mask & 32 != 0 {
            self.fill_rect(x, y + 1, t, (h / 2) - 1, color); // f (top-left)
        }
        if mask & 64 != 0 {
            self.fill_rect(x + 1, mid_y, w - 2, t, color); // g (middle)
        }
    }
}

trait SubPad {
    fn sub_pad(self, pad: f32) -> f32;
}

impl SubPad for f32 {
    #[inline]
    fn sub_pad(self, pad: f32) -> f32 {
        (self - pad).floor()
    }
}
