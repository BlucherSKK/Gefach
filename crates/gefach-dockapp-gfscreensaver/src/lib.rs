// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfscreensaver` (`gfsreensaver`) — live runtime-rendered mini screensaver dockapp.
//!
//! Styles:
//! - `gears`: 3 interlocking extruded gears, tilted and lit in 3D
//! - `donut`: live 3D spinning ASCII torus
//! - `snow`: parallax falling snow with gentle drift accumulation

use gefach_dockapp_abi::pzdc::PzdcState;
use std::ffi::c_void;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::i18n;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_BUTTON_RIGHT, DOCKAPP_POINTER_CLICK, DockappDescriptor,
    DockappParam, DockappPointerEvent, DockappRgba, DockappStyle, GEFACH_DOCKAPP_ABI_VERSION,
    HostApi, find_param,
};

const MOD_NAME: &[u8] = b"gfscreensaver";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};
const TASK_RENDER_FRAME: u64 = 1;
const RAMP: &[u8] = b".,-~:;=!*#$@";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaverStyle {
    Gears,
    Donut,
    Snow,
}

impl SaverStyle {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "donut" | "ascii-donut" | "ascii_donut" | "torus" | "бублик" => Self::Donut,
            "snow" | "falling-snow" | "falling_snow" | "снег" => Self::Snow,
            _ => Self::Gears,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Gears => Self::Donut,
            Self::Donut => Self::Snow,
            Self::Snow => Self::Gears,
        }
    }
}

#[derive(Clone, Copy)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

impl Vec3 {
    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    fn normalized(self) -> Self {
        let len = self.dot(self).sqrt();
        if len < 1e-6 {
            Self {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            }
        } else {
            Self {
                x: self.x / len,
                y: self.y / len,
                z: self.z / len,
            }
        }
    }
}

struct GearTri {
    p: [Vec3; 3],
    n: Vec3,
    color: [u8; 3],
}

fn rot_x(v: Vec3, s: f32, c: f32) -> Vec3 {
    Vec3 {
        x: v.x,
        y: v.y * c - v.z * s,
        z: v.y * s + v.z * c,
    }
}

fn rot_y(v: Vec3, s: f32, c: f32) -> Vec3 {
    Vec3 {
        x: v.x * c + v.z * s,
        y: v.y,
        z: -v.x * s + v.z * c,
    }
}

fn rot_z(v: Vec3, s: f32, c: f32) -> Vec3 {
    Vec3 {
        x: v.x * c - v.y * s,
        y: v.x * s + v.y * c,
        z: v.z,
    }
}

/// Spin around Z, move to `center`, then tilt like glxgears (`rotx` then `roty`).
fn place(
    v: Vec3,
    spin_s: f32,
    spin_c: f32,
    center: Vec3,
    view_x: (f32, f32),
    view_y: (f32, f32),
) -> Vec3 {
    let spun = rot_z(v, spin_s, spin_c);
    let moved = Vec3 {
        x: spun.x + center.x,
        y: spun.y + center.y,
        z: spun.z + center.z,
    };
    rot_x(rot_y(moved, view_y.0, view_y.1), view_x.0, view_x.1)
}

fn place_dir(v: Vec3, spin_s: f32, spin_c: f32, view_x: (f32, f32), view_y: (f32, f32)) -> Vec3 {
    rot_x(rot_y(rot_z(v, spin_s, spin_c), view_y.0, view_y.1), view_x.0, view_x.1).normalized()
}

fn push_quad(tris: &mut Vec<GearTri>, a: Vec3, b: Vec3, c: Vec3, d: Vec3, n: Vec3, color: [u8; 3]) {
    tris.push(GearTri {
        p: [a, b, c],
        n,
        color,
    });
    tris.push(GearTri {
        p: [a, c, d],
        n,
        color,
    });
}

/// Extruded spur gear. `outer` is the pitch radius; teeth extend by `depth`.
fn push_gear(
    tris: &mut Vec<GearTri>,
    center: Vec3,
    spin: f32,
    inner: f32,
    outer: f32,
    width: f32,
    teeth: u32,
    depth: f32,
    color: [u8; 3],
    view_x: (f32, f32),
    view_y: (f32, f32),
) {
    let teeth = teeth.max(4);
    let (spin_s, spin_c) = spin.sin_cos();
    let steps = teeth * 4;
    let tau = std::f32::consts::TAU;
    let da = tau / steps as f32;
    let half = width * 0.5;
    let root = outer - depth * 0.5;
    let tip = outer + depth * 0.5;
    let mut front = Vec::with_capacity(steps as usize);
    let mut back = Vec::with_capacity(steps as usize);
    let mut hole_f = Vec::with_capacity(steps as usize);
    let mut hole_b = Vec::with_capacity(steps as usize);
    for i in 0..steps {
        let ang = i as f32 * da;
        let (s, c) = ang.sin_cos();
        let radius = if i % 4 == 1 || i % 4 == 2 {
            tip
        } else {
            root
        };
        let front_p = place(
            Vec3 {
                x: c * radius,
                y: s * radius,
                z: half,
            },
            spin_s,
            spin_c,
            center,
            view_x,
            view_y,
        );
        let back_p = place(
            Vec3 {
                x: c * radius,
                y: s * radius,
                z: -half,
            },
            spin_s,
            spin_c,
            center,
            view_x,
            view_y,
        );
        let hole_front = place(
            Vec3 {
                x: c * inner,
                y: s * inner,
                z: half,
            },
            spin_s,
            spin_c,
            center,
            view_x,
            view_y,
        );
        let hole_back = place(
            Vec3 {
                x: c * inner,
                y: s * inner,
                z: -half,
            },
            spin_s,
            spin_c,
            center,
            view_x,
            view_y,
        );
        front.push(front_p);
        back.push(back_p);
        hole_f.push(hole_front);
        hole_b.push(hole_back);
    }
    for i in 0..steps as usize {
        let j = (i + 1) % steps as usize;
        let mid = (i as f32 + 0.5) * da;
        let (ms, mc) = mid.sin_cos();
        let face = 0.55;
        let n_front = place_dir(
            Vec3 {
                x: mc * face,
                y: ms * face,
                z: 1.0,
            },
            spin_s,
            spin_c,
            view_x,
            view_y,
        );
        let n_back = place_dir(
            Vec3 {
                x: mc * face,
                y: ms * face,
                z: -1.0,
            },
            spin_s,
            spin_c,
            view_x,
            view_y,
        );
        push_quad(tris, hole_f[i], front[i], front[j], hole_f[j], n_front, color);
        push_quad(tris, hole_b[i], hole_b[j], back[j], back[i], n_back, color);
        let ang_i = i as f32 * da;
        let ang_j = j as f32 * da;
        let rad_i = if i % 4 == 1 || i % 4 == 2 {
            tip
        } else {
            root
        };
        let rad_j = if j % 4 == 1 || j % 4 == 2 {
            tip
        } else {
            root
        };
        let (s0, c0) = ang_i.sin_cos();
        let (s1, c1) = ang_j.sin_cos();
        let tx = c1 * rad_j - c0 * rad_i;
        let ty = s1 * rad_j - s0 * rad_i;
        let mx = (c0 * rad_i + c1 * rad_j) * 0.5;
        let my = (s0 * rad_i + s1 * rad_j) * 0.5;
        let sign = if (-ty) * mx + tx * my >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let n_out = place_dir(
            Vec3 {
                x: -ty * sign,
                y: tx * sign,
                z: 0.0,
            },
            spin_s,
            spin_c,
            view_x,
            view_y,
        );
        let n_in = place_dir(
            Vec3 {
                x: -mc,
                y: -ms,
                z: 0.0,
            },
            spin_s,
            spin_c,
            view_x,
            view_y,
        );
        push_quad(tris, front[i], back[i], back[j], front[j], n_out, color);
        push_quad(tris, hole_f[i], hole_f[j], hole_b[j], hole_b[i], n_in, color);
    }
}

fn shade_gear(normal: Vec3, color: [u8; 3]) -> [u8; 3] {
    let key = Vec3 {
        x: -0.32,
        y: 0.74,
        z: -0.59,
    }
    .normalized();
    let fill = Vec3 {
        x: 0.62,
        y: -0.18,
        z: -0.76,
    }
    .normalized();
    let mut nd = normal.dot(key);
    if nd < 0.0 {
        nd = 0.0;
    }
    let nf = normal.dot(fill).max(0.0);
    let spec = nd.powf(28.0);
    let light = 0.16 + 0.82 * nd + 0.20 * nf;
    let chan = |c: u8| (c as f32 * light + 255.0 * spec * 0.42).round().clamp(0.0, 255.0) as u8;
    [chan(color[0]), chan(color[1]), chan(color[2])]
}

fn edge(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

fn draw_gear_tri(
    tri: &GearTri,
    shaded: [u8; 3],
    zbuf: &mut [f32],
    pix: &mut [u8],
    w: u32,
    h: u32,
    focal: f32,
    z_push: f32,
) {
    let project = |p: Vec3| -> (f32, f32, f32) {
        let depth = (p.z + z_push).max(0.35);
        let sx = w as f32 * 0.5 + p.x * focal / depth;
        let sy = h as f32 * 0.5 - p.y * focal / depth;
        (sx, sy, depth)
    };
    let (ax, ay, az) = project(tri.p[0]);
    let (mut bx, mut by, mut bz) = project(tri.p[1]);
    let (mut cx, mut cy, mut cz) = project(tri.p[2]);
    let mut area = edge(ax, ay, bx, by, cx, cy);
    if area < 0.0 {
        std::mem::swap(&mut bx, &mut cx);
        std::mem::swap(&mut by, &mut cy);
        std::mem::swap(&mut bz, &mut cz);
        area = -area;
    }
    if area < 0.15 {
        return;
    }
    let inv = 1.0 / area;
    let min_x = ax.min(bx).min(cx).floor().max(0.0) as i32;
    let max_x = ax.max(bx).max(cx).ceil().min(w as f32 - 1.0) as i32;
    let min_y = ay.min(by).min(cy).floor().max(0.0) as i32;
    let max_y = ay.max(by).max(cy).ceil().min(h as f32 - 1.0) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }
    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let w0 = edge(bx, by, cx, cy, px, py);
            let w1 = edge(cx, cy, ax, ay, px, py);
            let w2 = edge(ax, ay, bx, by, px, py);
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let depth = (az * w0 + bz * w1 + cz * w2) * inv;
            let idx = y as usize * w as usize + x as usize;
            if depth >= zbuf[idx] {
                continue;
            }
            zbuf[idx] = depth;
            let di = idx * 4;
            pix[di] = shaded[0];
            pix[di + 1] = shaded[1];
            pix[di + 2] = shaded[2];
            pix[di + 3] = 255;
        }
    }
}

fn render_gears(w: u32, h: u32, t: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    if w == 0 || h == 0 {
        return buf;
    }
    let bg = [0x11u8, 0x15, 0x1c, 255];
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    let mut zbuf = vec![f32::MAX; (w as usize) * (h as usize)];
    let spin = t * 1.15;
    let (vx_s, vx_c) = 22.0_f32.to_radians().sin_cos();
    let (vy_s, vy_c) = 32.0_f32.to_radians().sin_cos();
    let view_x = (vx_s, vx_c);
    let view_y = (vy_s, vy_c);
    let mut tris = Vec::with_capacity(3 * 12 * 4 * 8);
    // Pitch radii 1.15 / 0.77 / 0.77 and tooth counts 12 / 8 / 8 keep the mesh.
    push_gear(
        &mut tris,
        Vec3 {
            x: -1.08,
            y: -0.36,
            z: 0.0,
        },
        spin,
        0.38,
        1.15,
        0.46,
        12,
        0.24,
        [0xc4, 0x3c, 0x3c],
        view_x,
        view_y,
    );
    push_gear(
        &mut tris,
        Vec3 {
            x: 0.84,
            y: -0.36,
            z: 0.0,
        },
        -spin * (12.0 / 8.0) + 2.160,
        0.26,
        0.77,
        0.46,
        8,
        0.18,
        [0x3e, 0xa5, 0x6b],
        view_x,
        view_y,
    );
    push_gear(
        &mut tris,
        Vec3 {
            x: -1.08,
            y: 1.56,
            z: 0.08,
        },
        -spin * (12.0 / 8.0) + 6.087,
        0.24,
        0.77,
        0.28,
        8,
        0.18,
        [0x4c, 0x78, 0xd4],
        view_x,
        view_y,
    );
    let focal = w.min(h) as f32 * 1.22;
    let z_push = 5.15;
    for tri in &tris {
        let shaded = shade_gear(tri.n, tri.color);
        draw_gear_tri(&tri, shaded, &mut zbuf, &mut buf, w, h, focal, z_push);
    }
    buf
}

fn render_donut_glyph(c: &mut Canvas<'_>, x: i32, y: i32, lum_idx: usize, color: DockappRgba) {
    // Crisp 3x4 pixel glyphs representing luminance density of `.,-~:;=!*#$@`.
    const PATTERNS: [u16; 12] = [
        0b000_000_000_010, // .
        0b000_000_010_010, // ,
        0b000_111_000_000, // -
        0b000_101_010_000, // ~
        0b010_000_010_000, // :
        0b010_000_010_100, // ;
        0b000_111_000_111, // =
        0b010_010_000_010, // !
        0b101_010_101_000, // *
        0b101_111_101_111, // #
        0b111_110_011_111, // $
        0b111_101_111_111, // @
    ];
    let pat = PATTERNS[lum_idx.min(11)];
    for row in 0..4 {
        for col in 0..3 {
            let bit = (3 - row) * 3 + (2 - col);
            if (pat >> bit) & 1 != 0 {
                c.set_pixel(x + col, y + row, color);
            }
        }
    }
}

fn render_donut(w: u32, h: u32, t: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    let bg = DockappRgba::rgb(0x0b, 0x0f, 0x14);
    let mut c = Canvas::new(&mut buf, w, h);
    c.clear(bg);

    let cols = (w / 3).clamp(8, 32) as usize;
    let rows = (h / 4).clamp(6, 24) as usize;
    let mut zbuf = vec![0f32; cols * rows];
    let mut lbuf = vec![255u8; cols * rows];

    let angle_a = t * 1.4;
    let angle_b = t * 0.7;
    let (sa, ca) = angle_a.sin_cos();
    let (sb, cb) = angle_b.sin_cos();
    let tau = std::f32::consts::TAU;
    let mut phi = 0.0f32;
    while phi < tau {
        let (sp, cp) = phi.sin_cos();
        let mut theta = 0.0f32;
        while theta < tau {
            let (st, ct) = theta.sin_cos();
            let h_val = cp + 2.0;
            let denom = st * h_val * sa + sp * ca + 5.0;
            if denom.abs() > 1e-4 {
                let inv_z = 1.0 / denom;
                let tmp = st * h_val * ca - sp * sa;
                let x = (cols as f32 * 0.5)
                    + (cols as f32 * 0.42) * inv_z * (ct * h_val * cb - tmp * sb);
                let y = (rows as f32 * 0.5)
                    + (rows as f32 * 0.58) * inv_z * (ct * h_val * sb + tmp * cb);
                let xi = x as i32;
                let yi = y as i32;
                if xi >= 0 && yi >= 0 && (xi as usize) < cols && (yi as usize) < rows {
                    let idx = (yi as usize) * cols + (xi as usize);
                    if inv_z > zbuf[idx] {
                        zbuf[idx] = inv_z;
                        let lum = (8.0
                            * ((sp * sa - st * cp * ca) * cb
                                - st * cp * sa
                                - sp * ca
                                - ct * cp * sb)) as i32;
                        lbuf[idx] = lum.clamp(0, (RAMP.len() - 1) as i32) as u8;
                    }
                }
            }
            theta += 0.14;
        }
        phi += 0.18;
    }

    let ox = ((w as i32) - (cols as i32) * 3) / 2;
    let oy = ((h as i32) - (rows as i32) * 4) / 2;
    for ry in 0..rows {
        for rx in 0..cols {
            let lv = lbuf[ry * cols + rx];
            if lv == 255 {
                continue;
            }
            let frac = (lv as f32 / 11.0).powi(2);
            let col = DockappRgba::rgb(
                (70.0 + 185.0 * frac) as u8,
                (160.0 + 95.0 * frac) as u8,
                (90.0 + 105.0 * frac) as u8,
            );
            render_donut_glyph(&mut c, ox + rx as i32 * 3, oy + ry as i32 * 4, lv as usize, col);
        }
    }
    buf
}

fn render_snow(w: u32, h: u32, t: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut c = Canvas::new(&mut buf, w, h);
    c.fill_vgradient(
        0,
        0,
        w as i32,
        h as i32,
        DockappRgba::rgb(0x0b, 0x13, 0x24),
        DockappRgba::rgb(0x1f, 0x2f, 0x46),
    );
    let wf = w as f32;
    let hf = h as f32;
    // Gentle rolling snowdrift at the bottom
    for x in 0..w as i32 {
        let wave = ((x as f32 * 0.13).sin() * 1.8 + 4.5).round() as i32;
        c.fill_rect(x, h as i32 - wave, 1, wave, DockappRgba::rgb(0xd8, 0xe4, 0xf2));
    }
    for i in 0..32u32 {
        let seed = i.wrapping_mul(0x9e37_79b9);
        let speed = 10.0 + ((seed & 0xff) as f32 / 255.0) * 18.0;
        let base_x = (((seed >> 8) & 0xff) as f32 / 255.0) * wf;
        let sway = ((t * 1.5 + i as f32 * 0.7).sin()) * (2.0 + (i % 3) as f32);
        let y_off = ((seed >> 16) & 0xff) as f32;
        let px = ((base_x + sway).rem_euclid(wf)) as i32;
        let py = ((y_off + t * speed).rem_euclid(hf)) as i32;
        let size = if i % 5 == 0 {
            2
        } else {
            1
        };
        let alpha = if size == 2 {
            255
        } else {
            190
        };
        c.fill_rect(px, py, size, size, DockappRgba::new(0xf2, 0xf7, 0xff, alpha));
    }
    buf
}

fn render_saver(style: SaverStyle, w: u32, h: u32, t: f32) -> Vec<u8> {
    match style {
        SaverStyle::Gears => render_gears(w, h, t),
        SaverStyle::Donut => render_donut(w, h, t),
        SaverStyle::Snow => render_snow(w, h, t),
    }
}

struct GfScreensaver {
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    lang: &'static str,
    saver: SaverStyle,
    paused: bool,
    time_sec: f32,
    frame_w: u32,
    frame_h: u32,
    frame: Vec<u8>,
    in_flight: bool,
}

impl GfScreensaver {
    fn submit_frame(&mut self) {
        if self.in_flight {
            return;
        }
        let w = self.style.tile_size.saturating_sub(6).clamp(16, 256);
        let h = w;
        let saver = self.saver;
        let t = self.time_sec;
        self.in_flight = true;
        let ok = self.host.submit_boxed_task::<(), _>(TASK_RENDER_FRAME, move |emit| {
            let pixels = render_saver(saver, w, h, t);
            let mut msg = Vec::with_capacity(8 + pixels.len());
            msg.extend_from_slice(&w.to_le_bytes());
            msg.extend_from_slice(&h.to_le_bytes());
            msg.extend_from_slice(&pixels);
            emit(&msg);
        });
        if !ok {
            self.in_flight = false;
        }
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let _lang = i18n::phrases(self.lang).id;
        let bg = self.style.bg_color;
        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));
        if self.frame_w > 0 && self.frame_h > 0 && !self.frame.is_empty() {
            let ix = (wi - self.frame_w as i32) / 2;
            let iy = (hi - self.frame_h as i32) / 2;
            c.blit_rgba(&self.frame, self.frame_w, self.frame_h, ix, iy);
        }
    }
}

extern "C" fn create(
    host: HostApi,
    style: DockappStyle,
    params_ptr: *const DockappParam,
    params_len: usize,
) -> *mut c_void {
    let params = if params_ptr.is_null() || params_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(params_ptr, params_len) }
    };
    let saver = unsafe { find_param(params, "style").or_else(|| find_param(params, "mode")) }
        .map(SaverStyle::parse)
        .unwrap_or(SaverStyle::Gears);
    let init_w = style.tile_size.saturating_sub(6).clamp(16, 256);
    let init_frame = render_saver(saver, init_w, init_w, 0.0);
    let mut inst = Box::new(GfScreensaver {
        pzdc: PzdcState::new(),
        host,
        style,
        lang: unsafe { i18n::lang_from_params(params) },
        saver,
        paused: false,
        time_sec: 0.0,
        frame_w: init_w,
        frame_h: init_w,
        frame: init_frame,
        in_flight: false,
    });
    inst.submit_frame();
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfScreensaver));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            let inst = &mut *(instance as *mut GfScreensaver);
            inst.style = style;
            inst.submit_frame();
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfScreensaver) };
    if inst.paused {
        return false;
    }
    inst.time_sec += 0.045;
    inst.submit_frame();
    false
}

extern "C" fn on_task_result(
    instance: *mut c_void,
    task_id: u64,
    data_ptr: *const u8,
    data_len: usize,
) -> bool {
    if instance.is_null() || task_id != TASK_RENDER_FRAME {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfScreensaver) };
    inst.in_flight = false;
    if data_ptr.is_null() || data_len < 8 {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data_ptr, data_len) };
    let w = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let h = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let expect = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if bytes.len() - 8 != expect {
        return false;
    }
    inst.frame_w = w;
    inst.frame_h = h;
    inst.frame.clear();
    inst.frame.extend_from_slice(&bytes[8..]);
    true
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() || event.kind != DOCKAPP_POINTER_CLICK {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfScreensaver) };
    if event.button == DOCKAPP_BUTTON_LEFT {
        inst.saver = inst.saver.next();
        inst.submit_frame();
        return true;
    }
    if event.button == DOCKAPP_BUTTON_RIGHT {
        inst.paused = !inst.paused;
        return true;
    }
    false
}

extern "C" fn render(instance: *mut c_void, out_rgba: *mut u8, width: u32, height: u32) {
    if instance.is_null() || out_rgba.is_null() || width == 0 || height == 0 {
        return;
    }
    let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let buf = unsafe { std::slice::from_raw_parts_mut(out_rgba, len) };
    let inst = unsafe { &*(instance as *const GfScreensaver) };
    if inst.pzdc.render_into(buf, width, height) {
        return;
    }
    inst.render_into(buf, width, height);
}

extern "C" fn set_pzdc_mode(
    instance: *mut c_void,
    active: bool,
    texture_ptr: *const u8,
    texture_width: u32,
    texture_height: u32,
    texture_stride: u32,
) {
    if instance.is_null() {
        return;
    }
    let inst = unsafe { &mut *(instance as *mut GfScreensaver) };
    unsafe {
        inst.pzdc.set_mode(active, texture_ptr, texture_width, texture_height, texture_stride);
    }
}

static DESCRIPTOR: DockappDescriptor = DockappDescriptor {
    abi_version: GEFACH_DOCKAPP_ABI_VERSION,
    name_ptr: MOD_NAME.as_ptr(),
    name_len: MOD_NAME.len(),
    version_ptr: MOD_VERSION.as_ptr(),
    version_len: MOD_VERSION.len(),
    tick_interval_ms: 40,
    create,
    destroy,
    update_style,
    tick,
    on_task_result,
    on_pointer,
    render,
    set_pzdc_mode,
};

#[unsafe(no_mangle)]
pub extern "C" fn gefach_dockapp_descriptor() -> *const DockappDescriptor {
    &DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_three_styles_render_non_empty_frames() {
        assert_eq!(SaverStyle::parse("gears"), SaverStyle::Gears);
        assert_eq!(SaverStyle::parse("donut"), SaverStyle::Donut);
        assert_eq!(SaverStyle::parse("snow"), SaverStyle::Snow);
        assert_eq!(SaverStyle::parse("бублик"), SaverStyle::Donut);
        assert_eq!(SaverStyle::parse("снег"), SaverStyle::Snow);
        for style in [SaverStyle::Gears, SaverStyle::Donut, SaverStyle::Snow] {
            let f1 = render_saver(style, 48, 48, 0.0);
            let f2 = render_saver(style, 48, 48, 1.5);
            assert_eq!(f1.len(), 48 * 48 * 4);
            assert_ne!(f1, f2, "{style:?} should animate");
        }
    }

    #[test]
    fn gears_are_extruded_and_lit_from_more_than_one_side() {
        let frame = render_gears(64, 64, 0.7);
        let mut red = 0u32;
        let mut green = 0u32;
        let mut blue = 0u32;
        let mut bg = 0u32;
        let mut red_lo = 255u8;
        let mut red_hi = 0u8;
        for px in frame.chunks_exact(4) {
            let (r, g, b) = (px[0], px[1], px[2]);
            if r < 28 && g < 32 && b < 40 {
                bg += 1;
            } else if r > g.saturating_add(28) && r > b.saturating_add(28) {
                red += 1;
                let luma = ((u16::from(r) * 3 + u16::from(g) + u16::from(b)) / 5) as u8;
                red_lo = red_lo.min(luma);
                red_hi = red_hi.max(luma);
            } else if g > r.saturating_add(12) && g > b.saturating_add(8) {
                green += 1;
            } else if b > r.saturating_add(12) && b > g.saturating_add(8) {
                blue += 1;
            }
        }
        assert!(red > 80, "red gear pixels {red}");
        assert!(green > 40, "green gear pixels {green}");
        assert!(blue > 40, "blue gear pixels {blue}");
        assert!(bg > 200, "hole and margin should stay dark, bg {bg}");
        assert!(
            u16::from(red_hi) - u16::from(red_lo) > 50,
            "one flat tint, luma {red_lo}..{red_hi}"
        );
        let later = render_gears(64, 64, 1.8);
        let changed =
            frame.chunks_exact(4).zip(later.chunks_exact(4)).filter(|(a, b)| a != b).count();
        assert!(changed > 150, "spin should move the teeth, changed {changed}");
    }
}
