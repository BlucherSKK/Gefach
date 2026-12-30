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
//! Burn-my-window animation types, `fire` / pixelated `doom-fire` GLES2 shader, and CPU fallback.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use wayland_server::backend::ObjectId;

use crate::types::{Color32F, Logical, PixelBuffer, Point, Rectangle, Size};
use crate::view::StackingLayer;

pub const DEFAULT_BURN_DURATION_MS: u64 = 600;
pub const MAX_BURN_DURATION_MS: u64 = 10_000;

static NEXT_BURN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BurnMyWindowTheme {
    #[default]
    Fire,
    DoomFire,
}

impl BurnMyWindowTheme {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fire" => Some(Self::Fire),
            "doom-fire" | "doom_fire" | "doomfire" => Some(Self::DoomFire),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fire => "fire",
            Self::DoomFire => "doom-fire",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BurnDirection {
    Open,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurnPadding {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl BurnPadding {
    pub fn for_window(theme: BurnMyWindowTheme, size: Size<i32, Logical>) -> Self {
        match theme {
            BurnMyWindowTheme::Fire | BurnMyWindowTheme::DoomFire => {
                let top = (size.h / 5).clamp(24, 80);
                let side = (size.w / 24).clamp(8, 24);
                Self {
                    left: side,
                    top,
                    right: side,
                    bottom: 8,
                }
            }
        }
    }

    pub fn expand(self, rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        Rectangle::new(
            Point::new(rect.loc.x - self.left, rect.loc.y - self.top),
            Size::new(
                rect.size.w.saturating_add(self.left).saturating_add(self.right).max(1),
                rect.size.h.saturating_add(self.top).saturating_add(self.bottom).max(1),
            ),
        )
    }
}

#[derive(Debug, Clone)]
pub struct BurnSurfacePart {
    pub surface_id: ObjectId,
    pub commit_serial: u64,
    pub pos: Point<i32, Logical>,
    pub size: Size<i32, Logical>,
    pub uv: [(f32, f32); 4],
    pub alpha: f32,
    pub clip: Option<Rectangle<i32, Logical>>,
    pub single_pixel: Option<Color32F>,
    pub shm_fallback: Option<PixelBuffer>,
}

#[derive(Debug, Clone)]
pub struct BurnWindowSnapshot {
    pub outer_rect: Rectangle<i32, Logical>,
    pub workspace: usize,
    pub omnipresent: bool,
    pub stacking: StackingLayer,
    pub ssd_titlebar: Option<(PixelBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub ssd_borders: Vec<(Rectangle<i32, Logical>, Color32F)>,
    pub surfaces: Vec<BurnSurfacePart>,
}

#[derive(Debug, Clone)]
pub enum BurnSource {
    LiveView(u64),
    ClosedSnapshot(Arc<BurnWindowSnapshot>),
}

#[derive(Debug, Clone)]
pub struct BurnAnimation {
    pub id: u64,
    pub theme: BurnMyWindowTheme,
    pub direction: BurnDirection,
    pub started_at: Instant,
    pub duration_ms: u64,
    pub seed: f32,
    pub source: BurnSource,
    pub rect: Rectangle<i32, Logical>,
    pub workspace: usize,
    pub omnipresent: bool,
    pub stacking: StackingLayer,
    live: Arc<()>,
}

impl BurnAnimation {
    pub fn open(
        view_id: u64,
        theme: BurnMyWindowTheme,
        duration_ms: u64,
        rect: Rectangle<i32, Logical>,
        workspace: usize,
        omnipresent: bool,
        stacking: StackingLayer,
        now: Instant,
    ) -> Self {
        let id = NEXT_BURN_ID.fetch_add(1, Ordering::Relaxed);
        let seed = ((id % 997) as f32) * 0.73 + 1.17;
        Self {
            id,
            theme,
            direction: BurnDirection::Open,
            started_at: now,
            duration_ms,
            seed,
            source: BurnSource::LiveView(view_id),
            rect,
            workspace,
            omnipresent,
            stacking,
            live: Arc::new(()),
        }
    }

    pub fn close(
        theme: BurnMyWindowTheme,
        duration_ms: u64,
        snapshot: BurnWindowSnapshot,
        now: Instant,
    ) -> Self {
        let id = NEXT_BURN_ID.fetch_add(1, Ordering::Relaxed);
        let seed = ((id % 997) as f32) * 0.73 + 1.17;
        let rect = snapshot.outer_rect;
        let workspace = snapshot.workspace;
        let omnipresent = snapshot.omnipresent;
        let stacking = snapshot.stacking;
        Self {
            id,
            theme,
            direction: BurnDirection::Close,
            started_at: now,
            duration_ms,
            seed,
            source: BurnSource::ClosedSnapshot(Arc::new(snapshot)),
            rect,
            workspace,
            omnipresent,
            stacking,
            live: Arc::new(()),
        }
    }

    pub fn owner_token(&self) -> Weak<()> {
        Arc::downgrade(&self.live)
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        if self.duration_ms == 0 {
            return 1.0;
        }
        let elapsed = now.saturating_duration_since(self.started_at);
        let dur = Duration::from_millis(self.duration_ms);
        (elapsed.as_secs_f32() / dur.as_secs_f32()).clamp(0.0, 1.0)
    }

    pub fn is_finished(&self, now: Instant) -> bool {
        self.duration_ms == 0
            || now.saturating_duration_since(self.started_at)
                >= Duration::from_millis(self.duration_ms)
    }

    pub fn padded_rect(&self) -> Rectangle<i32, Logical> {
        BurnPadding::for_window(self.theme, self.rect.size).expand(self.rect)
    }

    pub fn is_visible_on_workspace(&self, ws: usize) -> bool {
        self.omnipresent || self.workspace == ws
    }
}

/// GLSL ES 1.00 fragment shader for the smooth `fire` (`u_pixelated = 0.0`) and
/// pixelated `doom-fire` (`u_pixelated = 1.0`) open/close effects.
/// Inputs and outputs use premultiplied RGBA matching `glBlendFunc(ONE, ONE_MINUS_SRC_ALPHA)`.
pub const FIRE_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform float u_pixelated;
uniform vec2 u_win_size;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

float vnoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    float a = hash12(i);
    float b = hash12(i + vec2(1.0, 0.0));
    float c = hash12(i + vec2(0.0, 1.0));
    float d = hash12(i + vec2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float fbm(vec2 p) {
    float v = 0.0;
    float a = 0.5;
    vec2 shift = vec2(37.2, 17.7);
    for (int i = 0; i < 4; i++) {
        v += a * vnoise(p);
        p = p * 2.02 + shift;
        a *= 0.5;
    }
    return v;
}

vec3 fire_palette(float h) {
    vec3 c0 = vec3(0.07, 0.01, 0.01);
    vec3 c1 = vec3(0.38, 0.03, 0.01);
    vec3 c2 = vec3(0.82, 0.14, 0.02);
    vec3 c3 = vec3(0.98, 0.45, 0.04);
    vec3 c4 = vec3(1.00, 0.82, 0.18);
    vec3 c5 = vec3(1.00, 0.98, 0.82);
    vec3 col = mix(c0, c1, clamp(h / 0.18, 0.0, 1.0));
    col = mix(col, c2, clamp((h - 0.18) / 0.20, 0.0, 1.0));
    col = mix(col, c3, clamp((h - 0.38) / 0.20, 0.0, 1.0));
    col = mix(col, c4, clamp((h - 0.58) / 0.22, 0.0, 1.0));
    col = mix(col, c5, clamp((h - 0.80) / 0.20, 0.0, 1.0));
    return col;
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        if (u_opening < 0.5) {
            gl_FragColor = sample_win(v_uv);
        } else {
            gl_FragColor = vec4(0.0);
        }
        return;
    }
    if (prog >= 0.999) {
        if (u_opening < 0.5) {
            gl_FragColor = vec4(0.0);
        } else {
            gl_FragColor = sample_win(v_uv);
        }
        return;
    }

    vec2 wsize = max(u_win_size, vec2(1.0));
    bool pixelated = u_pixelated > 0.5;
    float cell = pixelated
        ? clamp(floor(min(wsize.x, wsize.y) / 28.0), 4.0, 12.0)
        : clamp(min(wsize.x, wsize.y) / 28.0, 2.0, 4.0);
    vec2 px = v_uv * wsize;
    vec2 qcell = floor(px / cell);
    vec2 qpx = pixelated ? (qcell + 0.5) * cell : qcell * cell;
    vec2 quv = qpx / wsize;

    float x_coord = qpx.x / 36.0 + u_seed * 13.7;
    float col_shape = 0.55 * vnoise(vec2(x_coord * 0.85, u_seed * 3.1))
        + 0.30 * vnoise(vec2(x_coord * 2.1, u_seed * 7.3 + 5.0))
        + 0.15 * vnoise(vec2(x_coord * 5.2, prog * 4.5 + u_seed));
    float sweep = mix(1.22, -0.32, smoothstep(0.0, 0.92, prog));
    float front = sweep + (col_shape - 0.5) * 0.30;
    float turb = fbm(vec2(qpx.x / 28.0 + u_seed * 5.3, qpx.y / 28.0 + prog * 11.0));
    float burn_edge = front + (turb - 0.5) * 0.14;
    float d = quv.y - burn_edge;

    float survive;
    float scorch;
    if (pixelated) {
        if (u_opening < 0.5) {
            survive = step(d, 0.0);
            scorch = step(-0.075, d) * survive;
        } else {
            survive = step(0.0, d);
            scorch = step(d, 0.075) * survive;
        }
    } else if (u_opening < 0.5) {
        survive = 1.0 - smoothstep(-0.025, 0.015, d);
        scorch = smoothstep(-0.09, -0.01, d) * survive;
    } else {
        survive = smoothstep(-0.015, 0.025, d);
        scorch = (1.0 - smoothstep(0.01, 0.09, d)) * survive;
    }

    vec4 win = sample_win(v_uv);
    float src_a = sample_win(quv).a;
    float mask = max(
        src_a,
        max(
            sample_win(quv + vec2(0.0, 0.06)).a,
            max(
                sample_win(quv + vec2(0.0, 0.14)).a,
                sample_win(quv + vec2(0.0, 0.22)).a
            )
        )
    );
    mask = max(
        mask,
        0.7 * max(
            sample_win(quv + vec2(-0.03, 0.04)).a,
            sample_win(quv + vec2(0.03, 0.04)).a
        )
    );

    float band = (d <= 0.0) ? clamp(1.0 + d / 0.24, 0.0, 1.0) : clamp(1.0 - d / 0.16, 0.0, 1.0);
    float flame_turb = fbm(vec2(
        qpx.x / 18.0 + u_seed * 9.1,
        qpx.y / 22.0 + prog * 18.0
    ));
    float seam = exp(-abs(d) * 32.0);
    float envelope = smoothstep(0.0, 0.07, prog) * (1.0 - smoothstep(0.80, 1.0, prog));

    float spark_cell = hash12(qcell + vec2(floor(prog * 22.0), u_seed * 19.0));
    float spark_band = (d <= 0.0 && d > -0.32) ? clamp(1.0 + d / 0.32, 0.0, 1.0) : 0.0;
    float spark = step(0.965, spark_cell) * spark_band * 0.9;

    float heat = clamp((band * (0.45 + 0.85 * flame_turb) + seam * 0.72 + spark) * mask * envelope, 0.0, 1.0);
    float fire_alpha = pixelated ? step(0.16, heat) : smoothstep(0.06, 0.34, heat);
    float qheat = pixelated ? floor(heat * 7.0 + 0.5) / 7.0 : floor(heat * 18.0 + 0.5) / 18.0;
    vec3 fire_rgb = fire_palette(qheat);

    vec3 win_rgb = mix(win.rgb, win.rgb * 0.35 + vec3(0.45, 0.12, 0.02) * win.a, scorch * 0.85);
    vec4 win_out = vec4(win_rgb, win.a) * survive;
    vec4 fire_out = vec4(fire_rgb * fire_alpha, fire_alpha);
    gl_FragColor = clamp(fire_out + win_out * (1.0 - fire_alpha), 0.0, 1.0);
}
"#;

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

#[inline]
fn rgba_to_bgra_u8(rgba: [f32; 4]) -> [u8; 4] {
    [
        (rgba[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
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
    if prog <= 0.001 {
        return if !opening {
            rgba_to_bgra_u8(sample_win_bgra(win_bgra, win_w, win_h, u, v))
        } else {
            [0; 4]
        };
    }
    if prog >= 0.999 {
        return if !opening {
            [0; 4]
        } else {
            rgba_to_bgra_u8(sample_win_bgra(win_bgra, win_w, win_h, u, v))
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_parse_and_padding() {
        assert_eq!(BurnMyWindowTheme::default(), BurnMyWindowTheme::Fire);
        assert_eq!(BurnMyWindowTheme::parse("fire"), Some(BurnMyWindowTheme::Fire));
        assert_eq!(BurnMyWindowTheme::parse(" FIRE "), Some(BurnMyWindowTheme::Fire));
        assert_eq!(BurnMyWindowTheme::parse("doom-fire"), Some(BurnMyWindowTheme::DoomFire));
        assert_eq!(BurnMyWindowTheme::parse("  DOOM_FIRE "), Some(BurnMyWindowTheme::DoomFire));
        assert_eq!(BurnMyWindowTheme::parse("doomfire"), Some(BurnMyWindowTheme::DoomFire));
        assert_eq!(BurnMyWindowTheme::parse("burn"), None);
        assert_eq!(BurnMyWindowTheme::parse(""), None);
        assert_eq!(BurnMyWindowTheme::Fire.as_str(), "fire");
        assert_eq!(BurnMyWindowTheme::DoomFire.as_str(), "doom-fire");

        for theme in [BurnMyWindowTheme::Fire, BurnMyWindowTheme::DoomFire] {
            let pad = BurnPadding::for_window(theme, Size::new(240, 200));
            assert_eq!(pad.left, 10);
            assert_eq!(pad.right, 10);
            assert_eq!(pad.top, 40);
            assert_eq!(pad.bottom, 8);
            let expanded = pad.expand(Rectangle::new(Point::new(100, 100), Size::new(240, 200)));
            assert_eq!(expanded, Rectangle::new(Point::new(90, 60), Size::new(260, 248)));

            let tiny = BurnPadding::for_window(theme, Size::new(20, 20));
            assert_eq!((tiny.left, tiny.top, tiny.right, tiny.bottom), (8, 24, 8, 8));
        }
    }

    #[test]
    fn animation_timing_and_clamping() {
        let start = Instant::now();
        let rect = Rectangle::new(Point::new(10, 20), Size::new(200, 100));
        let anim = BurnAnimation::open(
            7,
            BurnMyWindowTheme::Fire,
            500,
            rect,
            0,
            false,
            StackingLayer::Normal,
            start,
        );
        assert_eq!(anim.progress_at(start), 0.0);
        assert!(!anim.is_finished(start));
        assert!((anim.progress_at(start + Duration::from_millis(250)) - 0.5).abs() < 1e-3);
        assert_eq!(anim.progress_at(start + Duration::from_millis(900)), 1.0);
        assert!(anim.is_finished(start + Duration::from_millis(500)));

        let zero = BurnAnimation::open(
            8,
            BurnMyWindowTheme::DoomFire,
            0,
            rect,
            0,
            false,
            StackingLayer::Normal,
            start,
        );
        assert_eq!(zero.progress_at(start), 1.0);
        assert!(zero.is_finished(start));
    }

    #[test]
    fn fire_cpu_eval_endpoints_and_flames_above_top() {
        let w = 64i32;
        let h = 64i32;
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for _ in 0..w {
                if y < h / 2 {
                    bgra.extend_from_slice(&[255, 0, 0, 255]); // blue top
                } else {
                    bgra.extend_from_slice(&[0, 255, 0, 255]); // green bottom
                }
            }
        }
        let seed = 3.14;

        for pixelated in [false, true] {
            // Endpoints: close
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 0.0, false, pixelated, seed),
                [255, 0, 0, 255]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.8, 0.0, false, pixelated, seed),
                [0, 255, 0, 255]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 1.0, false, pixelated, seed),
                [0, 0, 0, 0]
            );

            // Endpoints: open
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 0.0, true, pixelated, seed),
                [0, 0, 0, 0]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 1.0, true, pixelated, seed),
                [255, 0, 0, 255]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.8, 1.0, true, pixelated, seed),
                [0, 255, 0, 255]
            );

            // Mid-progress close: top survives blue, bottom is gone, middle has fire (r > b).
            let top = eval_fire_pixel(&bgra, w, h, 0.5, 0.05, 0.5, false, pixelated, seed);
            assert!(
                top[0] > 200 && top[3] == 255,
                "close top stays blue (pixelated={pixelated}), got {top:?}"
            );
            let bottom = eval_fire_pixel(&bgra, w, h, 0.5, 0.95, 0.5, false, pixelated, seed);
            assert_eq!(
                bottom[3], 0,
                "close bottom is burned away (pixelated={pixelated}), got {bottom:?}"
            );

            let mut saw_fire = false;
            for yi in 0..h {
                let v = (yi as f32 + 0.5) / h as f32;
                let px = eval_fire_pixel(&bgra, w, h, 0.5, v, 0.5, false, pixelated, seed);
                if px[3] > 128 && px[2] > px[0].saturating_add(40) {
                    saw_fire = true;
                    break;
                }
            }
            assert!(saw_fire, "mid-progress close should draw fire pixels (pixelated={pixelated})");

            // Mid-progress open: bottom revealed green, top still transparent.
            let open_top = eval_fire_pixel(&bgra, w, h, 0.5, 0.05, 0.5, true, pixelated, seed);
            assert_eq!(
                open_top[3], 0,
                "open top not revealed yet (pixelated={pixelated}), got {open_top:?}"
            );
            let open_bottom = eval_fire_pixel(&bgra, w, h, 0.5, 0.95, 0.5, true, pixelated, seed);
            assert!(
                open_bottom[1] > 200 && open_bottom[3] == 255,
                "open bottom revealed green (pixelated={pixelated}), got {open_bottom:?}"
            );

            // Near the end of close (burn front at top edge), flames lick above v < 0.0.
            let mut saw_flame_above = false;
            for yi in -16..0 {
                let v = (yi as f32 + 0.5) / h as f32;
                for xi in 0..w {
                    let u = (xi as f32 + 0.5) / w as f32;
                    let px = eval_fire_pixel(&bgra, w, h, u, v, 0.78, false, pixelated, seed);
                    if px[3] > 20 && px[2] > px[0] {
                        saw_flame_above = true;
                        break;
                    }
                }
                if saw_flame_above {
                    break;
                }
            }
            assert!(
                saw_flame_above,
                "flames should lick above the top edge (v < 0.0, pixelated={pixelated})"
            );
        }

        // Pixelated doom-fire keeps each 4x4 cell uniform in the fire band.
        let mut checked_uniform_cell = false;
        for by in 0..(h / 4) {
            for bx in 0..(w / 4) {
                let u0 = (bx * 4) as f32 + 0.5;
                let v0 = (by * 4) as f32 + 0.5;
                let base = eval_fire_pixel(
                    &bgra,
                    w,
                    h,
                    u0 / w as f32,
                    v0 / h as f32,
                    0.5,
                    false,
                    true,
                    seed,
                );
                if base[3] == 255 && base[2] > base[0].saturating_add(40) {
                    checked_uniform_cell = true;
                    for dy in 0..4 {
                        for dx in 0..4 {
                            let u = ((bx * 4 + dx) as f32 + 0.5) / w as f32;
                            let v = ((by * 4 + dy) as f32 + 0.5) / h as f32;
                            let px = eval_fire_pixel(&bgra, w, h, u, v, 0.5, false, true, seed);
                            assert_eq!(
                                px, base,
                                "doom-fire 4x4 cell ({bx}, {by}) should be uniform at ({dx}, {dy})"
                            );
                        }
                    }
                }
            }
        }
        assert!(checked_uniform_cell, "expected at least one 4x4 fire cell in doom-fire");

        // Above the top edge (v < 0.0), doom-fire has binary alpha (0 or 255) while fire has soft alpha.
        let mut saw_soft_alpha = false;
        for yi in -16..0 {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in 0..w {
                let u = (xi as f32 + 0.5) / w as f32;
                let smooth_px = eval_fire_pixel(&bgra, w, h, u, v, 0.78, false, false, seed);
                if smooth_px[3] > 0 && smooth_px[3] < 255 {
                    saw_soft_alpha = true;
                }
                let doom_px = eval_fire_pixel(&bgra, w, h, u, v, 0.78, false, true, seed);
                assert!(
                    doom_px[3] == 0 || doom_px[3] == 255,
                    "doom-fire alpha above window must be binary, got {doom_px:?}"
                );
            }
        }
        assert!(saw_soft_alpha, "smooth fire should emit semi-transparent alpha above the window");
    }
}
