// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfscreensaver` (`gfsreensaver`) — live runtime-rendered mini screensaver dockapp.
//!
//! Styles:
//! - `gears`: 3 interlocking shaded toothed gears
//! - `donut`: live 3D spinning ASCII torus
//! - `snow`: parallax falling snow with gentle drift accumulation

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

fn draw_gear(
    c: &mut Canvas<'_>,
    cx: f32,
    cy: f32,
    outer_r: f32,
    inner_r: f32,
    teeth: u32,
    angle: f32,
    color: DockappRgba,
    hole_bg: DockappRgba,
) {
    let base_r = (outer_r + inner_r) * 0.5;
    let tooth_amp = (outer_r - inner_r) * 0.5;
    let x0 = (cx - outer_r - 1.0).floor().max(0.0) as i32;
    let y0 = (cy - outer_r - 1.0).floor().max(0.0) as i32;
    let x1 = (cx + outer_r + 1.0).ceil().min(c.width as f32) as i32;
    let y1 = (cy + outer_r + 1.0).ceil().min(c.height as f32) as i32;
    let teeth_f = teeth as f32;
    let hole_r = inner_r * 0.34;
    for py in y0..y1 {
        let dy = py as f32 + 0.5 - cy;
        for px in x0..x1 {
            let dx = px as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > outer_r + 0.8 {
                continue;
            }
            let th = dy.atan2(dx) + angle;
            let wave = (th * teeth_f).cos().clamp(-1.0, 1.0);
            let tooth_shape = (wave * 2.4).clamp(-1.0, 1.0);
            let edge_r = base_r + tooth_amp * tooth_shape;
            let cov = (edge_r + 0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            if dist < hole_r {
                c.blend_pixel(px, py, hole_bg, (hole_r + 0.5 - dist).clamp(0.0, 1.0));
                continue;
            }
            let shade = (0.72 + 0.28 * (-dx - dy) / outer_r.max(1.0)).clamp(0.45, 1.15);
            let shaded = DockappRgba::rgb(
                (color.r as f32 * shade).round().clamp(0.0, 255.0) as u8,
                (color.g as f32 * shade).round().clamp(0.0, 255.0) as u8,
                (color.b as f32 * shade).round().clamp(0.0, 255.0) as u8,
            );
            c.blend_pixel(px, py, shaded, cov);
        }
    }
    c.draw_circle(cx, cy, inner_r * 0.62, 1.2, color.darken(40));
}

fn render_gears(w: u32, h: u32, t: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    let bg = DockappRgba::rgb(0x11, 0x15, 0x1c);
    let mut c = Canvas::new(&mut buf, w, h);
    c.clear(bg);
    let s = w.min(h) as f32;
    let a1 = t * 1.1;
    let a2 = -a1 * (12.0 / 8.0) + 0.25;
    let a3 = -a1 * (12.0 / 10.0) + 0.1;
    draw_gear(
        &mut c,
        s * 0.33,
        s * 0.37,
        s * 0.28,
        s * 0.20,
        12,
        a1,
        DockappRgba::rgb(0x88, 0xc0, 0xd0),
        bg,
    );
    draw_gear(
        &mut c,
        s * 0.72,
        s * 0.28,
        s * 0.20,
        s * 0.13,
        8,
        a2,
        DockappRgba::rgb(0xeb, 0xcb, 0x8b),
        bg,
    );
    draw_gear(
        &mut c,
        s * 0.64,
        s * 0.71,
        s * 0.24,
        s * 0.16,
        10,
        a3,
        DockappRgba::rgb(0xbf, 0x61, 0x6a),
        bg,
    );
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
    inst.render_into(buf, width, height);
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
}
