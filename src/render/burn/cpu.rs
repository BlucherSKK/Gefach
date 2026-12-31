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
//! CPU software mirrors of the burn-my-window GLSL ES 1.00 shaders.

use super::BurnMyWindowTheme;

#[inline]
fn fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash12(px: f32, py: f32) -> f32 {
    let mut p3x = fract(px * 0.1031);
    let mut p3y = fract(py * 0.1031);
    let mut p3z = fract(px * 0.1031);
    let d = p3x * (p3y + 33.33) + p3y * (p3z + 33.33) + p3z * (p3x + 33.33);
    p3x += d;
    p3y += d;
    p3z += d;
    fract((p3x + p3y) * p3z)
}

#[inline]
fn hash22(px: f32, py: f32) -> (f32, f32) {
    (hash12(px, py), hash12(px + 37.1, py + 17.3))
}

#[inline]
fn rot2(vx: f32, vy: f32, a: f32) -> (f32, f32) {
    let c = a.cos();
    let s = a.sin();
    (vx * c - vy * s, vx * s + vy * c)
}

fn vnoise(px: f32, py: f32) -> f32 {
    let ix = px.floor();
    let iy = py.floor();
    let fx = px - ix;
    let fy = py - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash12(ix, iy);
    let b = hash12(ix + 1.0, iy);
    let c = hash12(ix, iy + 1.0);
    let d = hash12(ix + 1.0, iy + 1.0);
    mix(mix(a, b, ux), mix(c, d, ux), uy)
}

fn fbm(mut px: f32, mut py: f32) -> f32 {
    let mut v = 0.0f32;
    let mut a = 0.5f32;
    for _ in 0..4 {
        v += a * vnoise(px, py);
        px = px * 2.02 + 37.2;
        py = py * 2.02 + 17.7;
        a *= 0.5;
    }
    v
}

fn fire_palette(h: f32) -> [f32; 3] {
    let c0 = [0.07f32, 0.01, 0.01];
    let c1 = [0.38f32, 0.03, 0.01];
    let c2 = [0.82f32, 0.14, 0.02];
    let c3 = [0.98f32, 0.45, 0.04];
    let c4 = [1.00f32, 0.82, 0.18];
    let c5 = [1.00f32, 0.98, 0.82];
    let mix3 = |a: [f32; 3], b: [f32; 3], t: f32| {
        let t = t.clamp(0.0, 1.0);
        [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
    };
    let mut col = mix3(c0, c1, h / 0.18);
    col = mix3(col, c2, (h - 0.18) / 0.20);
    col = mix3(col, c3, (h - 0.38) / 0.20);
    col = mix3(col, c4, (h - 0.58) / 0.22);
    col = mix3(col, c5, (h - 0.80) / 0.20);
    col
}

fn ember_palette(h: f32) -> [f32; 3] {
    let c0 = [0.68f32, 0.14, 0.02];
    let c1 = [1.00f32, 0.62, 0.16];
    let c2 = [1.00f32, 0.97, 0.85];
    let mix3 = |a: [f32; 3], b: [f32; 3], t: f32| {
        let t = t.clamp(0.0, 1.0);
        [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
    };
    let col = mix3(c0, c1, h / 0.52);
    mix3(col, c2, (h - 0.52) / 0.48)
}

/// Sample premultiplied BGRA window pixels at normalized `(u, v)`, returning premultiplied RGBA floats.
fn sample_win_bgra(win_bgra: &[u8], win_w: i32, win_h: i32, u: f32, v: f32) -> [f32; 4] {
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || win_w <= 0 || win_h <= 0 {
        return [0.0; 4];
    }
    let sx = ((u * win_w as f32).floor() as i32).clamp(0, win_w - 1) as usize;
    let sy = ((v * win_h as f32).floor() as i32).clamp(0, win_h - 1) as usize;
    let i = (sy * win_w as usize + sx) * 4;
    if i + 3 >= win_bgra.len() {
        return [0.0; 4];
    }
    let inv = 1.0 / 255.0;
    [
        win_bgra[i + 2] as f32 * inv,
        win_bgra[i + 1] as f32 * inv,
        win_bgra[i] as f32 * inv,
        win_bgra[i + 3] as f32 * inv,
    ]
}

/// Bilinear sample of premultiplied BGRA window pixels; out-of-bounds returns `[0.0; 4]`.
fn sample_win_bgra_linear(win_bgra: &[u8], win_w: i32, win_h: i32, u: f32, v: f32) -> [f32; 4] {
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || win_w <= 0 || win_h <= 0 {
        return [0.0; 4];
    }
    let fx = (u * win_w as f32 - 0.5).clamp(0.0, (win_w - 1) as f32);
    let fy = (v * win_h as f32 - 0.5).clamp(0.0, (win_h - 1) as f32);
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let x1 = (x0 + 1).min(win_w - 1);
    let y1 = (y0 + 1).min(win_h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let inv = 1.0 / 255.0;
    let fetch = |x: i32, y: i32| -> [f32; 4] {
        let i = (y as usize * win_w as usize + x as usize) * 4;
        if i + 3 >= win_bgra.len() {
            return [0.0; 4];
        }
        [
            win_bgra[i + 2] as f32 * inv,
            win_bgra[i + 1] as f32 * inv,
            win_bgra[i] as f32 * inv,
            win_bgra[i + 3] as f32 * inv,
        ]
    };
    let c00 = fetch(x0, y0);
    let c10 = fetch(x1, y0);
    let c01 = fetch(x0, y1);
    let c11 = fetch(x1, y1);
    let mut out = [0.0f32; 4];
    for k in 0..4 {
        let top = mix(c00[k], c10[k], tx);
        let bot = mix(c01[k], c11[k], tx);
        out[k] = mix(top, bot, ty);
    }
    out
}

#[inline]
fn rgba_to_bgra_u8(rgba: [f32; 4]) -> [u8; 4] {
    let a = rgba[3].clamp(0.0, 1.0);
    let r = rgba[0].clamp(0.0, a);
    let g = rgba[1].clamp(0.0, a);
    let b = rgba[2].clamp(0.0, a);
    [
        (b * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (r * 255.0).round() as u8,
        (a * 255.0).round() as u8,
    ]
}

#[inline]
fn endpoint_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    prog: f32,
    opening: bool,
) -> Option<[u8; 4]> {
    if prog <= 0.001 {
        return Some(if !opening {
            rgba_to_bgra_u8(sample_win_bgra(win_bgra, win_w, win_h, u, v))
        } else {
            [0; 4]
        });
    }
    if prog >= 0.999 {
        return Some(if !opening {
            [0; 4]
        } else {
            rgba_to_bgra_u8(sample_win_bgra(win_bgra, win_w, win_h, u, v))
        });
    }
    None
}

/// Unified CPU dispatcher matching the GLSL shader selected for `theme`.
/// Expects and returns premultiplied little-endian BGRA `[B, G, R, A]`.
#[allow(clippy::too_many_arguments)]
pub fn eval_burn_pixel(
    theme: BurnMyWindowTheme,
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    seed: f32,
    origin: (f32, f32),
) -> [u8; 4] {
    match theme {
        BurnMyWindowTheme::Fire => {
            eval_fire_pixel(win_bgra, win_w, win_h, u, v, progress, opening, false, seed)
        }
        BurnMyWindowTheme::DoomFire => {
            eval_fire_pixel(win_bgra, win_w, win_h, u, v, progress, opening, true, seed)
        }
        BurnMyWindowTheme::RgbWarp => {
            eval_rgbwarp_pixel(win_bgra, win_w, win_h, u, v, progress, opening)
        }
        BurnMyWindowTheme::Incinerate => {
            eval_incinerate_pixel(win_bgra, win_w, win_h, u, v, progress, opening, seed, origin)
        }
        BurnMyWindowTheme::Matrix => {
            eval_matrix_pixel(win_bgra, win_w, win_h, u, v, progress, opening, seed)
        }
        BurnMyWindowTheme::Glide => {
            eval_glide_pixel(win_bgra, win_w, win_h, u, v, progress, opening)
        }
        BurnMyWindowTheme::BrokenGlass => {
            eval_broken_glass_pixel(win_bgra, win_w, win_h, u, v, progress, opening, seed, origin)
        }
        BurnMyWindowTheme::Apparition => {
            eval_apparition_pixel(win_bgra, win_w, win_h, u, v, progress, opening, seed)
        }
        BurnMyWindowTheme::AperturePanels => {
            eval_aperture_panels_pixel(win_bgra, win_w, win_h, u, v, progress, opening, seed)
        }
    }
}

/// CPU mirror of `FIRE_FRAG_SRC` for `SoftwareRenderer` and unit tests.
/// Expects and returns premultiplied little-endian BGRA `[B, G, R, A]`.
#[allow(clippy::too_many_arguments)]
pub fn eval_fire_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    pixelated: bool,
    seed: f32,
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let ww = (win_w.max(1)) as f32;
    let wh = (win_h.max(1)) as f32;
    let cell = if pixelated {
        (ww.min(wh) / 28.0).floor().clamp(4.0, 12.0)
    } else {
        (ww.min(wh) / 28.0).clamp(2.0, 4.0)
    };
    let px = u * ww;
    let py = v * wh;
    let qx_i = (px / cell).floor();
    let qy_i = (py / cell).floor();
    let (qpx, qpy) = if pixelated {
        ((qx_i + 0.5) * cell, (qy_i + 0.5) * cell)
    } else {
        (qx_i * cell, qy_i * cell)
    };
    let qu = qpx / ww;
    let qv = qpy / wh;

    let x_coord = qpx / 36.0 + seed * 13.7;
    let col_shape = 0.55 * vnoise(x_coord * 0.85, seed * 3.1)
        + 0.30 * vnoise(x_coord * 2.1, seed * 7.3 + 5.0)
        + 0.15 * vnoise(x_coord * 5.2, prog * 4.5 + seed);
    let sweep = mix(1.22, -0.32, smoothstep(0.0, 0.92, prog));
    let front = sweep + (col_shape - 0.5) * 0.30;
    let turb = fbm(qpx / 28.0 + seed * 5.3, qpy / 28.0 + prog * 11.0);
    let burn_edge = front + (turb - 0.5) * 0.14;
    let d = qv - burn_edge;

    let (survive, scorch) = if pixelated {
        if !opening {
            let s = if d <= 0.0 {
                1.0
            } else {
                0.0
            };
            (
                s,
                if d >= -0.075 {
                    s
                } else {
                    0.0
                },
            )
        } else {
            let s = if d >= 0.0 {
                1.0
            } else {
                0.0
            };
            (
                s,
                if d <= 0.075 {
                    s
                } else {
                    0.0
                },
            )
        }
    } else if !opening {
        let s = 1.0 - smoothstep(-0.025, 0.015, d);
        (s, smoothstep(-0.09, -0.01, d) * s)
    } else {
        let s = smoothstep(-0.015, 0.025, d);
        (s, (1.0 - smoothstep(0.01, 0.09, d)) * s)
    };

    let win = sample_win_bgra(win_bgra, win_w, win_h, u, v);
    let src_a = sample_win_bgra(win_bgra, win_w, win_h, qu, qv)[3];
    let mut mask = src_a
        .max(sample_win_bgra(win_bgra, win_w, win_h, qu, qv + 0.06)[3])
        .max(sample_win_bgra(win_bgra, win_w, win_h, qu, qv + 0.14)[3])
        .max(sample_win_bgra(win_bgra, win_w, win_h, qu, qv + 0.22)[3]);
    let side_a = sample_win_bgra(win_bgra, win_w, win_h, qu - 0.03, qv + 0.04)[3]
        .max(sample_win_bgra(win_bgra, win_w, win_h, qu + 0.03, qv + 0.04)[3]);
    mask = mask.max(0.7 * side_a);

    let band = if d <= 0.0 {
        (1.0 + d / 0.24).clamp(0.0, 1.0)
    } else {
        (1.0 - d / 0.16).clamp(0.0, 1.0)
    };
    let flame_turb = fbm(qpx / 18.0 + seed * 9.1, qpy / 22.0 + prog * 18.0);
    let seam = (-d.abs() * 32.0).exp();
    let envelope = smoothstep(0.0, 0.07, prog) * (1.0 - smoothstep(0.80, 1.0, prog));

    let spark_cell = hash12(qx_i + (prog * 22.0).floor(), qy_i + seed * 19.0);
    let spark_band = if d <= 0.0 && d > -0.32 {
        (1.0 + d / 0.32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let spark = if spark_cell >= 0.965 {
        spark_band * 0.9
    } else {
        0.0
    };

    let heat = ((band * (0.45 + 0.85 * flame_turb) + seam * 0.72 + spark) * mask * envelope)
        .clamp(0.0, 1.0);
    let fire_alpha = if pixelated {
        if heat >= 0.16 {
            1.0
        } else {
            0.0
        }
    } else {
        smoothstep(0.06, 0.34, heat)
    };
    let qheat = if pixelated {
        (heat * 7.0 + 0.5).floor() / 7.0
    } else {
        (heat * 18.0 + 0.5).floor() / 18.0
    };
    let fire_rgb = fire_palette(qheat);

    let sc = scorch * 0.85;
    let win_r = mix(win[0], win[0] * 0.35 + 0.45 * win[3], sc) * survive;
    let win_g = mix(win[1], win[1] * 0.35 + 0.12 * win[3], sc) * survive;
    let win_b = mix(win[2], win[2] * 0.35 + 0.02 * win[3], sc) * survive;
    let win_a = win[3] * survive;
    let inv_fa = 1.0 - fire_alpha;

    rgba_to_bgra_u8([
        fire_rgb[0] * fire_alpha + win_r * inv_fa,
        fire_rgb[1] * fire_alpha + win_g * inv_fa,
        fire_rgb[2] * fire_alpha + win_b * inv_fa,
        fire_alpha + win_a * inv_fa,
    ])
}

/// CPU mirror of `RGBWARP_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_rgbwarp_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let channel = |p: f32| -> [f32; 4] {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || p >= 0.999 {
            return [0.0; 4];
        }
        let sweep = smoothstep(0.45, 1.0, p);
        let rem = 1.0 - sweep;
        if rem <= 0.001 || v > rem {
            return [0.0; 4];
        }
        let yn = (v / rem).clamp(0.0, 1.0);
        let stretch = 1.0 + 3.8 * smoothstep(0.0, 0.78, p);
        let sy = yn.max(0.0001).powf(1.0 / stretch);
        let drift = 0.22 * smoothstep(0.0, 0.85, p) * (1.0 - yn);
        let src_y = (sy + drift * (1.0 - sweep)).clamp(0.0, 1.0);
        let edge_fade = 1.0 - smoothstep((rem - 0.04).max(0.0), rem, v);
        let fade =
            (1.0 - smoothstep(0.80, 1.0, p)) * mix(1.0, edge_fade, smoothstep(0.0, 0.08, sweep));
        let s = sample_win_bgra_linear(win_bgra, win_w, win_h, u, src_y);
        [s[0] * fade, s[1] * fade, s[2] * fade, s[3] * fade]
    };

    let t = if opening {
        1.0 - prog
    } else {
        prog
    };
    let sr = channel((t * 1.28).clamp(0.0, 1.0));
    let sg = channel((t * 1.12).clamp(0.0, 1.0));
    let sb = channel(t.clamp(0.0, 1.0));
    let out_a = sr[3].max(sg[3]).max(sb[3]).clamp(0.0, 1.0);
    rgba_to_bgra_u8([sr[0].min(out_a), sg[1].min(out_a), sb[2].min(out_a), out_a])
}

/// CPU mirror of `INCINERATE_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_incinerate_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    seed: f32,
    origin: (f32, f32),
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let ww = (win_w.max(1)) as f32;
    let wh = (win_h.max(1)) as f32;
    let norm = ww.max(wh);
    let sx = ww / norm;
    let sy = wh / norm;
    let px = (u - origin.0) * sx;
    let py = (v - origin.1) * sy;
    let dist = (px * px + py * py).sqrt();

    let dx = origin.0.max(1.0 - origin.0) * sx;
    let dy = origin.1.max(1.0 - origin.1) * sy;
    let max_dist = (dx * dx + dy * dy).sqrt();

    let noise_px = u * sx * 9.0 + seed * 4.3;
    let noise_py = v * sy * 9.0 + seed * 7.1;
    let jagged = (fbm(noise_px, noise_py) - 0.5) * 0.16
        + (fbm(noise_px * 2.3 - prog * 1.5, noise_py * 2.3 - prog * 1.5) - 0.5) * 0.06;
    let front = mix(-0.14, max_dist + 0.22, smoothstep(0.0, 0.90, prog)) + jagged;
    let d = dist - front;

    let (survive, scorch, behind_dist) = if !opening {
        let s = smoothstep(-0.012, 0.018, d);
        (s, (1.0 - smoothstep(0.0, 0.075, d)) * s, -d)
    } else {
        let s = 1.0 - smoothstep(-0.018, 0.012, d);
        (s, (1.0 - smoothstep(0.0, 0.075, -d)) * s, d)
    };

    let win = sample_win_bgra(win_bgra, win_w, win_h, u, v);
    let win_mask = win[3]
        .max(sample_win_bgra(win_bgra, win_w, win_h, u + 0.025, v)[3])
        .max(sample_win_bgra(win_bgra, win_w, win_h, u - 0.025, v)[3])
        .max(sample_win_bgra(win_bgra, win_w, win_h, u, v + 0.025)[3])
        .max(sample_win_bgra(win_bgra, win_w, win_h, u, v - 0.025)[3]);

    let env = smoothstep(0.0, 0.06, prog) * (1.0 - smoothstep(0.84, 1.0, prog));

    let rim = (-d.abs() * 52.0).exp();
    let glow_noise = fbm(u * sx * 14.0 + seed * 2.7 + prog * 3.0, v * sy * 14.0 + prog * 4.5);
    let glow = (-d.abs() * 16.0).exp() * (0.55 + 0.65 * glow_noise);

    let ex = u * sx * 46.0 + seed * 5.9;
    let ey = v * sy * 46.0 + prog * 7.5;
    let ecx = ex.floor();
    let ecy = ey.floor();
    let efx = ex - ecx - 0.5;
    let efy = ey - ecy - 0.5;
    let e_rnd = hash12(ecx + (prog * 14.0).floor(), ecy + seed * 11.3);
    let e_dot = 1.0 - smoothstep(0.08, 0.28, (efx * efx + efy * efy).sqrt());
    let e_band = if behind_dist > 0.0 && behind_dist < 0.26 {
        1.0 - behind_dist / 0.26
    } else {
        0.0
    };
    let spark = if e_rnd >= 0.90 {
        e_dot * e_band * 1.15
    } else {
        0.0
    };

    let heat = ((rim * 1.25 + glow * 0.72 + spark) * win_mask * env).clamp(0.0, 1.0);
    let fire_alpha = (smoothstep(0.05, 0.38, heat) + rim * win_mask * env * 0.65).clamp(0.0, 1.0);
    let fire_rgb = ember_palette((heat * 0.9 + rim * 0.45).clamp(0.0, 1.0));

    let smoke_band = if behind_dist > 0.0 && behind_dist < 0.18 {
        1.0 - behind_dist / 0.18
    } else {
        0.0
    };
    let smoke_noise = fbm(u * sx * 10.0 + prog * 2.0, v * sy * 10.0 - prog * 3.2 + seed);
    let smoke_alpha =
        (smoke_band * smoke_noise * 0.45 * win_mask * env * (1.0 - survive)).clamp(0.0, 0.55);

    let sc = scorch * 0.85;
    let win_r = mix(win[0], win[0] * 0.25 + 0.32 * win[3], sc).min(win[3]) * survive;
    let win_g = mix(win[1], win[1] * 0.25 + 0.09 * win[3], sc).min(win[3]) * survive;
    let win_b = mix(win[2], win[2] * 0.25 + 0.02 * win[3], sc).min(win[3]) * survive;
    let win_a = win[3] * survive;

    let inv_wa = 1.0 - win_a;
    let base_r = win_r + 0.08 * smoke_alpha * inv_wa;
    let base_g = win_g + 0.06 * smoke_alpha * inv_wa;
    let base_b = win_b + 0.05 * smoke_alpha * inv_wa;
    let base_a = win_a + smoke_alpha * inv_wa;

    let inv_fa = 1.0 - fire_alpha;
    rgba_to_bgra_u8([
        fire_rgb[0] * fire_alpha + base_r * inv_fa,
        fire_rgb[1] * fire_alpha + base_g * inv_fa,
        fire_rgb[2] * fire_alpha + base_b * inv_fa,
        fire_alpha + base_a * inv_fa,
    ])
}

fn matrix_glyph(col: f32, row: f32, cell_u: f32, cell_v: f32, prog: f32) -> f32 {
    if !(0.14..=0.86).contains(&cell_u) || !(0.10..=0.90).contains(&cell_v) {
        return 0.0;
    }
    let ix = (cell_u - 0.14) / 0.72;
    let iy = (cell_v - 0.10) / 0.80;
    let gx = (ix * 4.0).floor();
    let gy = (iy * 6.0).floor();
    let fx = fract(ix * 4.0);
    let fy = fract(iy * 6.0);
    let stroke_gap = if (0.12..=0.88).contains(&fx) && (0.10..=0.90).contains(&fy) {
        1.0
    } else {
        0.0
    };
    let tick = (prog * 14.0 + hash12(col, row) * 7.0).floor();
    let bit = hash12(col * 3.17 + gx * 5.3 + gy * 11.9, row * 3.17 + tick * 1.73);
    let thresh = if gy < 1.0 || gx < 1.0 {
        0.32
    } else {
        0.52
    };
    if bit >= thresh {
        stroke_gap
    } else {
        0.0
    }
}

/// CPU mirror of `MATRIX_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_matrix_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    seed: f32,
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let ww = (win_w.max(1)) as f32;
    let wh = (win_h.max(1)) as f32;
    let cell_w = (ww / 46.0).floor().clamp(8.0, 16.0);
    let cell_h = cell_w * 1.35;
    let px = u * ww;
    let py = v * wh;
    let col = (px / cell_w).floor();
    let row = (py / cell_h).floor();
    let cell_u = fract(px / cell_w);
    let cell_v = fract(py / cell_h);

    let delay = hash12(col, seed * 3.7) * 0.35;
    let speed_r = hash12(col + 19.3, seed * 7.1);
    let span = (1.0 - delay) * mix(0.68, 1.0, speed_r);
    let col_p = ((prog - delay) / span.max(0.05)).clamp(0.0, 1.0);
    let head_y = mix(-0.08, 1.72, col_p);
    let trail_len = 0.45 + 0.25 * hash12(col + 7.1, seed * 11.3);

    let survive = if !opening {
        smoothstep(head_y - 0.015, head_y + 0.015, v)
    } else {
        1.0 - smoothstep(head_y - 0.015, head_y + 0.015, v)
    };

    let win = sample_win_bgra(win_bgra, win_w, win_h, u, v);
    let col_mask = if (0.0..=1.0).contains(&u) {
        sample_win_bgra(win_bgra, win_w, win_h, u, v.clamp(0.01, 0.99))[3]
    } else {
        0.0
    };
    let env = smoothstep(0.0, 0.05, prog) * (1.0 - smoothstep(0.88, 1.0, prog));

    let dist_behind = head_y - v;
    let trail = if dist_behind >= 0.0 && dist_behind <= trail_len {
        (1.0 - dist_behind / trail_len).max(0.0001).powf(1.35)
    } else {
        0.0
    };
    let head_glow = (-dist_behind.abs() * 34.0).exp();
    let glyph = matrix_glyph(col, row, cell_u, cell_v, prog);

    let rain_strength =
        ((trail * (0.28 + 0.95 * glyph) + head_glow * (0.55 + 0.65 * glyph)) * col_mask * env)
            .clamp(0.0, 1.0);
    let rain_alpha = if opening {
        rain_strength * mix(1.0, 0.65, survive)
    } else {
        rain_strength
    };
    let tc = (trail * 1.15).clamp(0.0, 1.0);
    let hc = (head_glow * 1.25).clamp(0.0, 1.0);
    let rain_r = mix(mix(0.02, 0.10, tc), 0.78, hc);
    let rain_g = mix(mix(0.30, 0.92, tc), 1.00, hc);
    let rain_b = mix(mix(0.08, 0.30, tc), 0.85, hc);

    let inv_ra = 1.0 - rain_alpha;
    rgba_to_bgra_u8([
        rain_r * rain_alpha + win[0] * survive * inv_ra,
        rain_g * rain_alpha + win[1] * survive * inv_ra,
        rain_b * rain_alpha + win[2] * survive * inv_ra,
        rain_alpha + win[3] * survive * inv_ra,
    ])
}

/// CPU mirror of `GLIDE_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_glide_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let t = if opening {
        1.0 - prog
    } else {
        prog
    };
    let e = t * t * (3.0 - 2.0 * t);

    let theta = 0.34 * e;
    let scale = mix(1.0, 0.88, e);
    let shift_y = 0.02 * e;
    let cam_z = 2.6;

    let px = u - 0.5;
    let py = v - 0.5;
    let denom = scale * (theta.cos() * cam_z + py * theta.sin());
    if denom <= 0.05 {
        return [0; 4];
    }
    let sy = (py - shift_y) * cam_z / denom;
    let z = -scale * sy * theta.sin();
    let sx = px * (cam_z + z) / (scale * cam_z);
    let src_u = sx + 0.5;
    let src_v = sy + 0.5;

    let px_u = 1.0 / (win_w.max(1)) as f32;
    let px_v = 1.0 / (win_h.max(1)) as f32;
    let edge = smoothstep(0.0, px_u, src_u)
        * (1.0 - smoothstep(1.0 - px_u, 1.0, src_u))
        * smoothstep(0.0, px_v, src_v)
        * (1.0 - smoothstep(1.0 - px_v, 1.0, src_v));
    let alpha = (1.0 - e) * edge;
    let w = sample_win_bgra_linear(win_bgra, win_w, win_h, src_u, src_v);
    rgba_to_bgra_u8([w[0] * alpha, w[1] * alpha, w[2] * alpha, w[3] * alpha])
}

#[inline]
fn shard_rest_center(cx: f32, cy: f32, grid_scale: f32, seed: f32) -> (f32, f32) {
    let (jx, jy) = hash22(cx + seed * 1.3, cy + seed * 2.7);
    ((cx + 0.16 + 0.68 * jx) / grid_scale, (cy + 0.16 + 0.68 * jy) / grid_scale)
}

/// CPU mirror of `BROKEN_GLASS_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_broken_glass_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    seed: f32,
    origin: (f32, f32),
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let t = if opening {
        1.0 - prog
    } else {
        prog
    };
    let ww = (win_w.max(1)) as f32;
    let wh = (win_h.max(1)) as f32;
    let min_dim = ww.min(wh);
    let ax = ww / min_dim;
    let ay = wh / min_dim;
    let px = u * ax;
    let py = v * ay;
    let ox = origin.0 * ax;
    let oy = origin.1 * ay;
    let diag = (ax * ax + ay * ay).sqrt().max(0.001);
    let grid_scale = 8.5;
    let crack_t = smoothstep(0.0, 0.14, t);

    let avg_burst = 0.36;
    let avg_grav = 1.15;
    let avg_st = ((t - 0.09) / 0.91).clamp(0.0, 1.0);
    let avg_move = smoothstep(0.06, 1.0, avg_st);

    let pnx = px;
    let pny = py - 0.5 * avg_grav * avg_move * avg_move;
    let dvx = pnx - ox;
    let dvy = pny - oy;
    let dlen = (dvx * dvx + dvy * dvy).sqrt();
    let ratio = (dlen - avg_burst * avg_move).max(0.0) / dlen.max(0.0001);
    let est_x = ox + dvx * ratio;
    let est_y = oy + dvy * ratio;
    let base_cx = (est_x * grid_scale).floor();
    let base_cy = (est_y * grid_scale).floor();

    let mut best_col = [0.0f32; 4];
    let mut best_z = -1.0f32;
    let r_max = 1.02 / grid_scale;
    let r_max2 = r_max * r_max;

    for dy in -2..=2 {
        for dx in -2..=2 {
            let cand_x = base_cx + dx as f32;
            let cand_y = base_cy + dy as f32;
            let (rcx, rcy) = shard_rest_center(cand_x, cand_y, grid_scale, seed);
            if rcx < -0.05 || rcx > ax + 0.05 || rcy < -0.05 || rcy > ay + 0.05 {
                continue;
            }
            let rnd0 = hash12(cand_x + 1.7, cand_y + seed * 3.1);
            let rnd1 = hash12(cand_x + 5.3, cand_y + seed * 1.9);
            let rnd2 = hash12(cand_x + 13.7, cand_y + seed * 4.3);
            let rnd3 = hash12(cand_x + 23.1, cand_y + seed * 6.7);
            let z_order = hash12(cand_x + 9.1, cand_y + seed);

            let dist_o = ((rcx - ox) * (rcx - ox) + (rcy - oy) * (rcy - oy)).sqrt();
            let delay = (dist_o / diag * 0.18 + rnd0 * 0.04).clamp(0.0, 0.22);
            let st = ((t - delay) / (1.0 - delay).max(0.05)).clamp(0.0, 1.0);
            let move_t = smoothstep(0.06, 1.0, st);

            let burst = avg_burst + (rnd1 - 0.5) * 0.22;
            let grav = avg_grav + (rnd2 - 0.5) * 0.30;
            let ang_vel = (rnd3 - 0.5) * 8.0;

            let (dir_x, dir_y) = if dist_o > 0.0001 {
                ((rcx - ox) / dist_o, (rcy - oy) / dist_o)
            } else {
                (0.0, -1.0)
            };
            let cur_x = rcx + dir_x * (burst * move_t);
            let cur_y = rcy + dir_y * (burst * move_t) + 0.5 * grav * move_t * move_t;

            let angle = ang_vel * move_t;
            let s_scale = (1.0 - 0.50 * smoothstep(0.55, 1.0, st)).max(0.05);
            let (rx, ry) = rot2(px - cur_x, py - cur_y, -angle);
            let lx = rx / s_scale;
            let ly = ry / s_scale;
            if lx * lx + ly * ly > r_max2 {
                continue;
            }
            let rest_x = rcx + lx;
            let rest_y = rcy + ly;
            let d1 = (rest_x - rcx) * (rest_x - rcx) + (rest_y - rcy) * (rest_y - rcy);
            let mut d2 = 1e9f32;
            let mut inside = true;
            'nbr: for ny in -1..=1 {
                for nx in -1..=1 {
                    if nx == 0 && ny == 0 {
                        continue;
                    }
                    let (ncx, ncy) =
                        shard_rest_center(cand_x + nx as f32, cand_y + ny as f32, grid_scale, seed);
                    let nd = (rest_x - ncx) * (rest_x - ncx) + (rest_y - ncy) * (rest_y - ncy);
                    if nd < d1 {
                        inside = false;
                        break 'nbr;
                    }
                    if nd < d2 {
                        d2 = nd;
                    }
                }
            }
            if !inside {
                continue;
            }
            let w = sample_win_bgra_linear(win_bgra, win_w, win_h, rest_x / ax, rest_y / ay);
            if w[3] <= 0.001 || z_order < best_z {
                continue;
            }

            let edge_d = (d2.sqrt() - d1.sqrt()).max(0.0);
            let crack_line = (1.0 - smoothstep(0.001, 0.009, edge_d)) * crack_t;
            let bevel = (1.0 - smoothstep(0.004, 0.022, edge_d)) * crack_t;
            let glint = (angle * 2.0 + rnd3 * 6.283_185_5).sin().abs() * 0.28 * move_t;
            let fade = 1.0 - smoothstep(0.70, 1.0, st);

            let mut r = mix(w[0], 0.04 * w[3], crack_line * 0.55);
            let mut g = mix(w[1], 0.04 * w[3], crack_line * 0.55);
            let mut b = mix(w[2], 0.04 * w[3], crack_line * 0.55);
            r = mix(r, 0.95 * w[3], bevel * 0.65) + 0.85 * glint * w[3];
            g = mix(g, 0.98 * w[3], bevel * 0.65) + 0.93 * glint * w[3];
            b = mix(b, 1.00 * w[3], bevel * 0.65) + 1.00 * glint * w[3];
            best_col = [
                r.clamp(0.0, w[3]) * fade,
                g.clamp(0.0, w[3]) * fade,
                b.clamp(0.0, w[3]) * fade,
                w[3] * fade,
            ];
            best_z = z_order;
        }
    }

    rgba_to_bgra_u8(best_col)
}

/// CPU mirror of `APPARITION_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_apparition_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    seed: f32,
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let t = if opening {
        1.0 - prog
    } else {
        prog
    };
    let e = t * t;
    let ww = (win_w.max(1)) as f32;
    let wh = (win_h.max(1)) as f32;
    let min_dim = ww.min(wh);
    let ax = ww / min_dim;
    let ay = wh / min_dim;
    let rel_x = (u - 0.5) * ax;
    let rel_y = (v - 0.5) * ay;
    let r = (rel_x * rel_x + rel_y * rel_y).sqrt();

    let suck_scale = 1.0 + 4.8 * e * (1.0 + 0.8 * t);
    let pinch = 1.0 + 0.85 * t * (-r * 2.2).exp();
    let r_src = r * suck_scale * pinch;

    let twirl_dir = if fract(seed * 1.73) < 0.5 {
        1.0
    } else {
        -1.0
    };
    let twirl_angle = twirl_dir * (2.6 * e + 3.2 * t * (-r * 1.9).exp());
    let (tx, ty) = if r > 0.0001 {
        let (rx, ry) = rot2(rel_x, rel_y, twirl_angle);
        (rx * (r_src / r), ry * (r_src / r))
    } else {
        (0.0, 0.0)
    };

    let wave_amp = 0.075 * (t * std::f32::consts::PI).sin() * (0.4 + 0.6 * t);
    let wx = (v * 10.0 + t * 9.0 + seed * 3.1).sin()
        + 0.5 * (fbm(u * 4.5 + t * 3.0, v * 4.5 + seed) - 0.5);
    let wy = (u * 10.0 - t * 8.0 + seed * 5.7).cos()
        + 0.5 * (fbm(u * 4.5 + seed, v * 4.5 - t * 3.0) - 0.5);

    let src_u = 0.5 + tx / ax + wx * wave_amp;
    let src_v = 0.5 + ty / ay + wy * wave_amp;

    let px_u = 1.0 / ww;
    let px_v = 1.0 / wh;
    let edge = smoothstep(0.0, px_u, src_u)
        * (1.0 - smoothstep(1.0 - px_u, 1.0, src_u))
        * smoothstep(0.0, px_v, src_v)
        * (1.0 - smoothstep(1.0 - px_v, 1.0, src_v));

    let wisp = fbm(src_u * 6.0 + seed * 2.3, src_v * 6.0 + t * 4.0);
    let alpha = (1.0 - smoothstep(0.15, 0.98, t + (wisp - 0.5) * 0.22 * t))
        * (1.0 - smoothstep(0.88, 1.0, t))
        * edge;

    let w = sample_win_bgra_linear(win_bgra, win_w, win_h, src_u, src_v);
    rgba_to_bgra_u8([w[0] * alpha, w[1] * alpha, w[2] * alpha, w[3] * alpha])
}

/// CPU mirror of `APERTURE_PANELS_FRAG_SRC`.
#[allow(clippy::too_many_arguments)]
pub fn eval_aperture_panels_pixel(
    win_bgra: &[u8],
    win_w: i32,
    win_h: i32,
    u: f32,
    v: f32,
    progress: f32,
    opening: bool,
    seed: f32,
) -> [u8; 4] {
    let prog = progress.clamp(0.0, 1.0);
    if let Some(ep) = endpoint_pixel(win_bgra, win_w, win_h, u, v, prog, opening) {
        return ep;
    }

    let t = if opening {
        1.0 - prog
    } else {
        prog
    };
    let ww = (win_w.max(1)) as f32;
    let wh = (win_h.max(1)) as f32;
    let cols = (ww / 52.0 + 0.5).floor().clamp(6.0, 16.0);
    let rows = (wh / 140.0 + 0.5).floor().clamp(3.0, 6.0);

    if !(0.0..1.0).contains(&u) {
        return [0; 4];
    }

    let cx = (u * cols).floor();
    let col_u = (cx + 0.5) / cols;
    let edge_delay = (1.0 - (col_u - 0.5).abs() * 2.0) * 0.42;
    let col_jitter = hash12(cx, seed * 5.3) * 0.06;
    let col_delay = (edge_delay + col_jitter) * 0.85;
    let col_t = ((t - col_delay) / (1.0 - col_delay).max(0.15)).clamp(0.0, 1.0);

    let alt = if cx.rem_euclid(2.0) < 0.5 {
        1.0
    } else {
        -1.0
    };
    let flip = if hash12(cx + 3.1, seed) < 0.25 {
        -1.0
    } else {
        1.0
    };
    let piston_mag = 0.06 + 0.10 * hash12(cx + 11.7, seed * 2.9);
    let col_dy = alt * flip * piston_mag * smoothstep(0.0, 0.72, col_t);

    let vy = v - col_dy;
    if !(0.0..1.0).contains(&vy) {
        return [0; 4];
    }

    let cy = (vy * rows).floor();
    let tile_delay =
        (edge_delay + col_jitter + hash12(cx * 3.1 + cy, seed * 9.7) * 0.05).clamp(0.0, 0.56);
    let pt = ((t - tile_delay) / 0.42).clamp(0.0, 1.0);
    if pt >= 0.995 {
        return [0; 4];
    }

    let scale_x = (pt * std::f32::consts::FRAC_PI_2).cos() * (1.0 - 0.12 * pt);
    let scale_y = 1.0 - 0.18 * pt * pt;
    if scale_x <= 0.02 {
        return [0; 4];
    }

    let lx = (u * cols - cx) - 0.5;
    let ly = (vy * rows - cy) - 0.5;
    let tx = lx / scale_x;
    let ty = ly / scale_y;

    let gap = 0.035 * smoothstep(0.0, 0.22, pt);
    if tx.abs() > 0.5 - gap || ty.abs() > 0.5 - gap {
        return [0; 4];
    }

    let src_u = (cx + tx + 0.5) / cols;
    let src_v = (cy + ty + 0.5) / rows;
    let win = sample_win_bgra(win_bgra, win_w, win_h, src_u, src_v);
    let shade = mix(1.0, 0.36, pt * pt);
    let bevel_on = smoothstep(0.01, 0.12, pt);
    let inner_w = 0.5 - gap;
    let light_e = if tx < -inner_w + 0.08 || ty < -inner_w + 0.08 {
        0.16
    } else {
        0.0
    };
    let dark_e = if tx > inner_w - 0.08 || ty > inner_w - 0.08 {
        -0.14
    } else {
        0.0
    };
    let bevel = (light_e + dark_e) * bevel_on;
    let fade = 1.0 - smoothstep(0.86, 1.0, pt);

    rgba_to_bgra_u8([
        (win[0] * shade + bevel * win[3]).clamp(0.0, win[3]) * fade,
        (win[1] * shade + bevel * win[3]).clamp(0.0, win[3]) * fade,
        (win[2] * shade + bevel * win[3]).clamp(0.0, win[3]) * fade,
        win[3] * fade,
    ])
}
