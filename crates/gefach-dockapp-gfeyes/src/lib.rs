// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfeyes` — Window Maker `wmeyes`-inspired cursor-tracking eyes dockapp.

use std::ffi::c_void;

mod image_theme;
mod theme;

use theme::EyeTheme;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::i18n;
use gefach_dockapp_abi::{
    DOCKAPP_POINTER_CLICK, DOCKAPP_POINTER_MOVE_GLOBAL, DockappDescriptor, DockappParam,
    DockappPointerEvent, DockappStyle, GEFACH_DOCKAPP_ABI_VERSION, HostApi, find_param,
};

const MOD_NAME: &[u8] = b"gfeyes";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};

fn iris_radius(rx: f32, scale: f32) -> f32 {
    let raw = rx * scale;
    if (scale - 0.44).abs() < 0.001 {
        raw.clamp(2.5, 6.0)
    } else {
        raw.clamp(2.0, (rx * 0.85).max(2.0))
    }
}

fn pupil_radius(iris_r: f32, scale: f32) -> f32 {
    let raw = iris_r * scale;
    if (scale - 0.62).abs() < 0.001 {
        raw.clamp(1.6, 4.0)
    } else {
        raw.clamp(1.2, (iris_r * 0.9).max(1.2))
    }
}

struct GfEyes {
    host: HostApi,
    style: DockappStyle,
    theme: EyeTheme,
    images: Option<image_theme::ImageTheme>,
    frame_i: usize,
    frame_acc_ms: u32,
    lang: &'static str,
    dx: f32,
    dy: f32,
    blink_ticks: u8,
    idle_ticks: u32,
    in_flight: bool,
}

impl GfEyes {
    fn submit_blink_timer(&mut self, ticks: u32) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let should_blink = ticks > 0 && ticks % 34 == 0;
        let ok = self.host.submit_boxed_task::<(), _>(1, move |emit| {
            emit(&[u8::from(should_blink)]);
        });
        if !ok {
            self.in_flight = false;
        }
    }

    fn draw_eye(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, rx: f32, ry: f32) {
        let outline = self.theme.outline.unwrap_or_else(|| self.style.font_color.darken(30));
        let sclera = self.theme.sclera;
        if self.blink_ticks > 0 {
            let lid = self.theme.lid.unwrap_or_else(|| self.style.bg_color.darken(28));
            c.fill_ellipse(cx, cy, rx, ry, lid);
            c.draw_line(cx - rx + 1.0, cy, cx + rx - 1.0, cy, 2.0, outline);
            return;
        }
        c.fill_ellipse(cx, cy, rx, ry, outline);
        c.fill_ellipse(cx, cy, (rx - 1.6).max(2.0), (ry - 1.6).max(3.0), sclera);

        let max_px = (rx - 5.0).max(1.5);
        let max_py = (ry - 6.0).max(2.0);
        let dist = (self.dx * self.dx + self.dy * self.dy).sqrt();
        let (nx, ny) = if dist > 1e-3 {
            (self.dx / dist, self.dy / dist)
        } else {
            (0.0, 0.0)
        };
        let mag = (dist / 80.0).clamp(0.0, 1.0);
        let px = cx + nx * max_px * mag;
        let py = cy + ny * max_py * mag;

        let iris_r = iris_radius(rx, self.theme.iris_scale);
        let pupil_r = pupil_radius(iris_r, self.theme.pupil_scale);
        c.fill_circle(px, py, iris_r, self.theme.iris);
        c.fill_circle(px, py, pupil_r, self.theme.pupil);
        c.fill_circle(
            px - iris_r * 0.32,
            py - iris_r * 0.32,
            (pupil_r * 0.38).max(0.8),
            self.theme.highlight,
        );
    }

    fn advance_anim(&mut self, step_ms: u32) -> bool {
        let Some(images) = self.images.as_ref() else {
            return false;
        };
        if images.frames.len() < 2 {
            return false;
        }
        self.frame_acc_ms = self.frame_acc_ms.saturating_add(step_ms);
        let mut moved = false;
        while self.frame_acc_ms >= u32::from(images.delay_ms(self.frame_i)) {
            self.frame_acc_ms -= u32::from(images.delay_ms(self.frame_i));
            self.frame_i = (self.frame_i + 1) % images.frames.len();
            moved = true;
            if self.frame_acc_ms > 5_000 {
                self.frame_acc_ms = 0;
                break;
            }
        }
        moved
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        if let Some(images) = self.images.as_ref() {
            image_theme::paint(
                images,
                self.frame_i,
                self.blink_ticks > 0,
                self.dx,
                self.dy,
                buf,
                w,
                h,
            );
            return;
        }
        let wi = w as i32;
        let hi = h as i32;
        let _lang = i18n::phrases(self.lang).id;
        let bg = self.style.bg_color;
        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let wf = w as f32;
        let hf = h as f32;
        let rx = (wf * 0.21).max(6.0);
        let ry = (hf * 0.34).max(9.0);
        let cy = hf * 0.5;
        let gap = (wf * 0.03).max(1.5);
        self.draw_eye(&mut c, wf * 0.5 - rx - gap * 0.5, cy, rx, ry);
        self.draw_eye(&mut c, wf * 0.5 + rx + gap * 0.5, cy, rx, ry);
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
    let theme_name = unsafe { find_param(params, "theme") }
        .or_else(|| unsafe { find_param(params, "eyes") })
        .unwrap_or("default");
    let images = image_theme::load(theme_name);
    let inst = Box::new(GfEyes {
        host,
        style,
        theme: if images.is_some() {
            EyeTheme::builtin()
        } else {
            theme::load(theme_name)
        },
        images,
        frame_i: 0,
        frame_acc_ms: 0,
        lang: unsafe { i18n::lang_from_params(params) },
        dx: 0.0,
        dy: 0.0,
        blink_ticks: 0,
        idle_ticks: 0,
        in_flight: false,
    });
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfEyes));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            (*(instance as *mut GfEyes)).style = style;
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfEyes) };
    inst.idle_ticks = inst.idle_ticks.wrapping_add(1);
    let animated = inst.advance_anim(150);
    if inst.blink_ticks > 0 {
        inst.blink_ticks -= 1;
        return true;
    }
    if inst.images.is_none() {
        inst.submit_blink_timer(inst.idle_ticks);
    }
    animated
}

extern "C" fn on_task_result(
    instance: *mut c_void,
    task_id: u64,
    data_ptr: *const u8,
    data_len: usize,
) -> bool {
    if instance.is_null() || task_id != 1 {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfEyes) };
    inst.in_flight = false;
    if !data_ptr.is_null() && data_len >= 1 {
        let blink = unsafe { *data_ptr } != 0;
        if blink {
            inst.blink_ticks = 2;
            return true;
        }
    }
    false
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfEyes) };
    match event.kind {
        DOCKAPP_POINTER_MOVE_GLOBAL => {
            let cx = event.tile_x + event.tile_size * 0.5;
            let cy = event.tile_y + event.tile_size * 0.5;
            let ndx = event.global_x - cx;
            let ndy = event.global_y - cy;
            if (ndx - inst.dx).abs() > 0.75 || (ndy - inst.dy).abs() > 0.75 {
                inst.dx = ndx;
                inst.dy = ndy;
                return true;
            }
            false
        }
        DOCKAPP_POINTER_CLICK => {
            inst.blink_ticks = 2;
            true
        }
        _ => false,
    }
}

extern "C" fn render(instance: *mut c_void, out_rgba: *mut u8, width: u32, height: u32) {
    if instance.is_null() || out_rgba.is_null() || width == 0 || height == 0 {
        return;
    }
    let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let buf = unsafe { std::slice::from_raw_parts_mut(out_rgba, len) };
    let inst = unsafe { &*(instance as *const GfEyes) };
    inst.render_into(buf, width, height);
}

static DESCRIPTOR: DockappDescriptor = DockappDescriptor {
    abi_version: GEFACH_DOCKAPP_ABI_VERSION,
    name_ptr: MOD_NAME.as_ptr(),
    name_len: MOD_NAME.len(),
    version_ptr: MOD_VERSION.as_ptr(),
    version_len: MOD_VERSION.len(),
    tick_interval_ms: 150,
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
