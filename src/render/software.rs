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
//! Pure-Rust CPU software compositor renderer (zero Pixman) for headless mode & tests.

use wayland_server::Resource;
use wayland_server::protocol::wl_shm::Format as ShmFormat;

use crate::render::RenderItem;
use crate::types::{Color32F, Fourcc, Logical, Point, Rectangle};
use crate::wayland::compositor::SurfaceData;
use crate::wayland::shm::{BufferData, with_shm_buffer_contents};

/// Renders `RenderItem` lists into a BGRX/ARGB8888 software framebuffer.
#[derive(Debug, Default)]
pub struct SoftwareRenderer {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>, // little-endian BGRA (B, G, R, A)
}

impl SoftwareRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn render_items(&mut self, width: i32, height: i32, clear: Color32F, items: &[RenderItem]) {
        let w = width.max(1);
        let h = height.max(1);
        let needed = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if self.width != w || self.height != h || self.pixels.len() != needed {
            if needed > self.pixels.len() {
                let extra = needed - self.pixels.len();
                if self.pixels.try_reserve_exact(extra).is_err() {
                    crate::pzdc_guard::request_pzdc_guard();
                    return;
                }
            }
            self.width = w;
            self.height = h;
            self.pixels.resize(needed, 0);
        }

        let cb = (clear.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        let cg = (clear.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let cr = (clear.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let ca = (clear.a.clamp(0.0, 1.0) * 255.0).round() as u8;
        for px in self.pixels.chunks_exact_mut(4) {
            px[0] = cb;
            px[1] = cg;
            px[2] = cr;
            px[3] = ca;
        }

        for item in items {
            match item {
                RenderItem::Solid {
                    rect,
                    color,
                } => {
                    self.blend_solid(rect.loc.x, rect.loc.y, rect.size.w, rect.size.h, *color);
                }
                RenderItem::Pixel {
                    buffer,
                    pos,
                    ..
                } => {
                    let swizzle_rb = matches!(buffer.format, Fourcc::ABGR8888 | Fourcc::XBGR8888);
                    let force_opaque = matches!(buffer.format, Fourcc::XRGB8888 | Fourcc::XBGR8888);
                    let pixels = buffer.bytes.lock();
                    self.blit_bgra(
                        &pixels,
                        buffer.width,
                        buffer.height,
                        buffer.width * 4,
                        pos.x,
                        pos.y,
                        swizzle_rb,
                        force_opaque,
                        1.0,
                        None,
                    );
                }
                RenderItem::Surface {
                    surface,
                    pos,
                    size,
                    clip,
                } => {
                    let Some(sd) = SurfaceData::of(surface) else {
                        continue;
                    };
                    let (maybe_buf, alpha) = {
                        let st = sd.inner.lock().unwrap();
                        (st.buffer.clone(), st.alpha)
                    };
                    let Some(buf) = maybe_buf else {
                        continue;
                    };
                    match buf.data::<BufferData>() {
                        Some(BufferData::Shm(_)) => {
                            let _ = with_shm_buffer_contents(&buf, |bytes, spec| {
                                let swizzle_rb = matches!(
                                    spec.format,
                                    ShmFormat::Abgr8888 | ShmFormat::Xbgr8888
                                );
                                let opaque = matches!(
                                    spec.format,
                                    ShmFormat::Xrgb8888 | ShmFormat::Xbgr8888
                                );
                                self.blit_bgra(
                                    bytes,
                                    spec.width,
                                    spec.height,
                                    spec.stride,
                                    pos.x,
                                    pos.y,
                                    swizzle_rb,
                                    opaque,
                                    alpha,
                                    *clip,
                                );
                            });
                        }
                        Some(BufferData::SinglePixel {
                            r,
                            g,
                            b,
                            a,
                        }) => {
                            let target = Rectangle::new(Point::new(pos.x, pos.y), *size);
                            let Some(draw) = clip.map_or(Some(target), |c| target.intersection(c))
                            else {
                                continue;
                            };
                            let inv = 1.0 / (u32::MAX as f32);
                            let af = *a as f32 * inv * alpha.clamp(0.0, 1.0);
                            self.blend_solid(
                                draw.loc.x,
                                draw.loc.y,
                                draw.size.w,
                                draw.size.h,
                                Color32F::new(
                                    *r as f32 * inv * af,
                                    *g as f32 * inv * af,
                                    *b as f32 * inv * af,
                                    af,
                                ),
                            );
                        }
                        _ => {}
                    }
                }
                RenderItem::BurnWindow {
                    theme,
                    direction,
                    progress,
                    seed,
                    origin,
                    window_rect,
                    effect_rect,
                    live_items,
                    snapshot,
                    ..
                } => {
                    let mut scratch = SoftwareRenderer::new();
                    let clear_zero = Color32F::new(0.0, 0.0, 0.0, 0.0);
                    let win_w = window_rect.size.w.max(1);
                    let win_h = window_rect.size.h.max(1);
                    if let Some(snap) = snapshot {
                        scratch.render_items(win_w, win_h, clear_zero, &[]);
                        if let Some((ref buf, pos, _)) = snap.ssd_titlebar {
                            let swizzle_rb =
                                matches!(buf.format, Fourcc::ABGR8888 | Fourcc::XBGR8888);
                            let force_opaque =
                                matches!(buf.format, Fourcc::XRGB8888 | Fourcc::XBGR8888);
                            let pixels = buf.bytes.lock();
                            scratch.blit_bgra(
                                &pixels,
                                buf.width,
                                buf.height,
                                buf.width * 4,
                                pos.x,
                                pos.y,
                                swizzle_rb,
                                force_opaque,
                                1.0,
                                None,
                            );
                        }
                        for (buf, pos, _) in &snap.ssd_border_pixels {
                            let swizzle_rb =
                                matches!(buf.format, Fourcc::ABGR8888 | Fourcc::XBGR8888);
                            let force_opaque =
                                matches!(buf.format, Fourcc::XRGB8888 | Fourcc::XBGR8888);
                            let pixels = buf.bytes.lock();
                            scratch.blit_bgra(
                                &pixels,
                                buf.width,
                                buf.height,
                                buf.width * 4,
                                pos.x,
                                pos.y,
                                swizzle_rb,
                                force_opaque,
                                1.0,
                                None,
                            );
                        }
                        for &(rect, color) in &snap.ssd_borders {
                            scratch.blend_solid(
                                rect.loc.x,
                                rect.loc.y,
                                rect.size.w,
                                rect.size.h,
                                color,
                            );
                        }
                        for part in &snap.surfaces {
                            if let Some(color) = part.single_pixel {
                                let target = Rectangle::new(part.pos, part.size);
                                let Some(draw) =
                                    part.clip.map_or(Some(target), |c| target.intersection(c))
                                else {
                                    continue;
                                };
                                scratch.blend_solid(
                                    draw.loc.x,
                                    draw.loc.y,
                                    draw.size.w,
                                    draw.size.h,
                                    color,
                                );
                            } else if let Some(ref buf) = part.shm_fallback {
                                let swizzle_rb =
                                    matches!(buf.format, Fourcc::ABGR8888 | Fourcc::XBGR8888);
                                let force_opaque =
                                    matches!(buf.format, Fourcc::XRGB8888 | Fourcc::XBGR8888);
                                let pixels = buf.bytes.lock();
                                scratch.blit_bgra(
                                    &pixels,
                                    buf.width,
                                    buf.height,
                                    buf.width * 4,
                                    part.pos.x,
                                    part.pos.y,
                                    swizzle_rb,
                                    force_opaque,
                                    part.alpha,
                                    part.clip,
                                );
                            }
                        }
                    } else {
                        scratch.render_items(win_w, win_h, clear_zero, live_items);
                    }

                    let opening = matches!(direction, crate::render::burn::BurnDirection::Open);
                    let x0 = effect_rect.loc.x.max(0);
                    let y0 = effect_rect.loc.y.max(0);
                    let x1 = (effect_rect.loc.x + effect_rect.size.w).min(self.width);
                    let y1 = (effect_rect.loc.y + effect_rect.size.h).min(self.height);
                    let dst_stride = self.width as usize * 4;
                    let ww = scratch.width as f32;
                    let wh = scratch.height as f32;
                    for py in y0..y1 {
                        let v = ((py - window_rect.loc.y) as f32 + 0.5) / wh;
                        let d_row = py as usize * dst_stride;
                        for px in x0..x1 {
                            let u = ((px - window_rect.loc.x) as f32 + 0.5) / ww;
                            let out = crate::render::burn::eval_burn_pixel(
                                *theme,
                                &scratch.pixels,
                                scratch.width,
                                scratch.height,
                                u,
                                v,
                                *progress,
                                opening,
                                *seed,
                                *origin,
                            );
                            let sa = out[3] as u32;
                            if sa == 0 {
                                continue;
                            }
                            let di = d_row + px as usize * 4;
                            if sa == 255 {
                                self.pixels[di] = out[0];
                                self.pixels[di + 1] = out[1];
                                self.pixels[di + 2] = out[2];
                                self.pixels[di + 3] = 255;
                            } else {
                                let inv_a = 255 - sa;
                                self.pixels[di] =
                                    (out[0] as u32 + (self.pixels[di] as u32 * inv_a) / 255)
                                        .min(255) as u8;
                                self.pixels[di + 1] =
                                    (out[1] as u32 + (self.pixels[di + 1] as u32 * inv_a) / 255)
                                        .min(255) as u8;
                                self.pixels[di + 2] =
                                    (out[2] as u32 + (self.pixels[di + 2] as u32 * inv_a) / 255)
                                        .min(255) as u8;
                                self.pixels[di + 3] =
                                    (sa + (self.pixels[di + 3] as u32 * inv_a) / 255).min(255)
                                        as u8;
                            }
                        }
                    }
                }
            }
        }
    }

    fn blend_solid(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color32F) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let sr = (color.r.clamp(0.0, 1.0) * 255.0).round() as u32;
        let sg = (color.g.clamp(0.0, 1.0) * 255.0).round() as u32;
        let sb = (color.b.clamp(0.0, 1.0) * 255.0).round() as u32;
        let sa = (color.a.clamp(0.0, 1.0) * 255.0).round() as u32;
        let inv_a = 255 - sa;
        let stride = self.width as usize * 4;
        for py in y0..y1 {
            let row = py as usize * stride;
            for px in x0..x1 {
                let i = row + px as usize * 4;
                if sa == 255 {
                    self.pixels[i] = sb as u8;
                    self.pixels[i + 1] = sg as u8;
                    self.pixels[i + 2] = sr as u8;
                    self.pixels[i + 3] = 255;
                } else {
                    self.pixels[i] = (sb + (self.pixels[i] as u32 * inv_a) / 255).min(255) as u8;
                    self.pixels[i + 1] =
                        (sg + (self.pixels[i + 1] as u32 * inv_a) / 255).min(255) as u8;
                    self.pixels[i + 2] =
                        (sr + (self.pixels[i + 2] as u32 * inv_a) / 255).min(255) as u8;
                    self.pixels[i + 3] =
                        (sa + (self.pixels[i + 3] as u32 * inv_a) / 255).min(255) as u8;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn blit_bgra(
        &mut self,
        src: &[u8],
        sw: i32,
        sh: i32,
        src_stride: i32,
        dx: i32,
        dy: i32,
        swizzle_rb: bool,
        force_opaque: bool,
        alpha: f32,
        clip: Option<Rectangle<i32, Logical>>,
    ) {
        let mut x0 = dx.max(0);
        let mut y0 = dy.max(0);
        let mut x1 = (dx + sw).min(self.width);
        let mut y1 = (dy + sh).min(self.height);
        if let Some(c) = clip {
            x0 = x0.max(c.loc.x);
            y0 = y0.max(c.loc.y);
            x1 = x1.min(c.loc.x.saturating_add(c.size.w));
            y1 = y1.min(c.loc.y.saturating_add(c.size.h));
        }
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let mul = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        if mul == 0 {
            return;
        }
        let dst_stride = self.width as usize * 4;
        for py in y0..y1 {
            let sy = (py - dy) as usize;
            let s_row = sy * src_stride as usize;
            let d_row = py as usize * dst_stride;
            for px in x0..x1 {
                let sx = (px - dx) as usize;
                let si = s_row + sx * 4;
                if si + 3 >= src.len() {
                    continue;
                }
                let di = d_row + px as usize * 4;
                let (c_b, c_g, c_r) = if swizzle_rb {
                    (src[si + 2], src[si + 1], src[si])
                } else {
                    (src[si], src[si + 1], src[si + 2])
                };
                let sb = c_b as u32 * mul / 255;
                let sg = c_g as u32 * mul / 255;
                let sr = c_r as u32 * mul / 255;
                let sa = if force_opaque {
                    mul
                } else {
                    src[si + 3] as u32 * mul / 255
                };
                if sa == 255 {
                    self.pixels[di] = sb as u8;
                    self.pixels[di + 1] = sg as u8;
                    self.pixels[di + 2] = sr as u8;
                    self.pixels[di + 3] = 255;
                } else if sa > 0 {
                    let inv_a = 255 - sa;
                    self.pixels[di] = (sb + (self.pixels[di] as u32 * inv_a) / 255).min(255) as u8;
                    self.pixels[di + 1] =
                        (sg + (self.pixels[di + 1] as u32 * inv_a) / 255).min(255) as u8;
                    self.pixels[di + 2] =
                        (sr + (self.pixels[di + 2] as u32 * inv_a) / 255).min(255) as u8;
                    self.pixels[di + 3] =
                        (sa + (self.pixels[di + 3] as u32 * inv_a) / 255).min(255) as u8;
                }
            }
        }
    }
}
