// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfeyes` — Window Maker `wmeyes`-inspired cursor-tracking eyes dockapp.

use gefach_dockapp_abi::pzdc::PzdcState;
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
/// A 100 ms blink frame advances once per tick. Idle ticks at the same pace and do not redraw.
const TICK_MS: u32 = 100;
const BLINK_HOLD_MS: u32 = 300;
const BLINK_CHECK_MS: u32 = 150;
/// Quiet time with only the master and the tracking pupils, then one blink.
const DEFAULT_EVERY_MS: u32 = 15_000;
const MIN_EVERY_MS: u32 = 1_000;
const MAX_EVERY_MS: u32 = 86_400_000;

/// Seconds of the master and the pupils before the blink plays once.
///
/// `0`, `off`, and `never` stay on the background until a click. Anything else
/// that is not a number uses [`DEFAULT_EVERY_MS`].
fn parse_every_ms(raw: &str) -> u32 {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("default") {
        return DEFAULT_EVERY_MS;
    }
    if raw.eq_ignore_ascii_case("off") || raw.eq_ignore_ascii_case("never") || raw == "0" {
        return 0;
    }
    let bare = raw.strip_suffix('s').or_else(|| raw.strip_suffix('S')).unwrap_or(raw);
    let seconds: f32 = match bare.trim().parse() {
        Ok(n) => n,
        Err(_) => return DEFAULT_EVERY_MS,
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return DEFAULT_EVERY_MS;
    }
    if seconds == 0.0 {
        return 0;
    }
    let ms = (seconds * 1000.0).round() as u32;
    ms.clamp(MIN_EVERY_MS, MAX_EVERY_MS)
}

/// Play each blink frame once, using that frame's own delay. `finished` is the
/// moment the last frame has been on screen for its delay.
fn advance_playback(
    acc_ms: u32,
    index: usize,
    step_ms: u32,
    delays: &[u16],
) -> (u32, usize, bool, bool) {
    if delays.is_empty() {
        return (0, 0, false, true);
    }
    let mut acc = acc_ms.saturating_add(step_ms);
    let mut index = index.min(delays.len() - 1);
    let mut moved = false;
    loop {
        let delay = u32::from(delays[index]).max(1);
        if acc < delay {
            return (acc, index, moved, false);
        }
        acc -= delay;
        if index + 1 >= delays.len() {
            return (0, 0, true, true);
        }
        index += 1;
        moved = true;
        if acc > 5_000 {
            return (0, index, moved, false);
        }
    }
}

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
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    theme: EyeTheme,
    images: Option<image_theme::ImageTheme>,
    every_ms: u32,
    playing: bool,
    frame_i: usize,
    frame_acc_ms: u32,
    idle_acc_ms: u32,
    last_ms: u64,
    lang: &'static str,
    dx: f32,
    dy: f32,
    blink_left_ms: u32,
    blink_check_acc: u32,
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
        if self.blink_left_ms > 0 {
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

    fn start_anim(&mut self) {
        self.playing = true;
        self.frame_i = 0;
        self.frame_acc_ms = 0;
        self.idle_acc_ms = 0;
    }

    /// Advance a picture-theme blink that is already on screen. `true` when the
    /// tile should be drawn again: the frame changed, or the blink ended and
    /// the master is showing.
    fn advance_anim(&mut self, step_ms: u32) -> bool {
        let Some(images) = self.images.as_ref() else {
            return false;
        };
        if !self.playing {
            if self.every_ms == 0 {
                return false;
            }
            self.idle_acc_ms = self.idle_acc_ms.saturating_add(step_ms);
            if self.idle_acc_ms >= self.every_ms {
                self.start_anim();
                return true;
            }
            return false;
        }
        let (acc, index, moved, finished) =
            advance_playback(self.frame_acc_ms, self.frame_i, step_ms, &images.frame_ms);
        self.frame_acc_ms = acc;
        self.frame_i = index;
        if finished {
            self.playing = false;
            self.idle_acc_ms = 0;
        }
        moved || finished
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        if let Some(images) = self.images.as_ref() {
            image_theme::paint(
                images,
                self.playing.then_some(self.frame_i),
                self.blink_left_ms > 0 && !self.playing,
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
    let every_ms = unsafe {
        find_param(params, "every")
            .or_else(|| find_param(params, "interval"))
            .or_else(|| find_param(params, "frequency"))
    }
    .map(parse_every_ms)
    .unwrap_or(DEFAULT_EVERY_MS);
    let inst = Box::new(GfEyes {
        pzdc: PzdcState::new(),
        host,
        style,
        theme: if images.is_some() {
            EyeTheme::builtin()
        } else {
            theme::load(theme_name)
        },
        images,
        every_ms,
        playing: false,
        frame_i: 0,
        frame_acc_ms: 0,
        idle_acc_ms: 0,
        last_ms: 0,
        lang: unsafe { i18n::lang_from_params(params) },
        dx: 0.0,
        dy: 0.0,
        blink_left_ms: 0,
        blink_check_acc: 0,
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

extern "C" fn tick(instance: *mut c_void, now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfEyes) };
    let step = if inst.last_ms == 0 {
        TICK_MS
    } else {
        now_ms.saturating_sub(inst.last_ms).min(1_000) as u32
    };
    if step == 0 {
        return false;
    }
    inst.last_ms = now_ms;
    let animated = inst.advance_anim(step);
    if inst.blink_left_ms > 0 {
        inst.blink_left_ms = inst.blink_left_ms.saturating_sub(step);
        return true;
    }
    if inst.images.is_none() {
        inst.blink_check_acc = inst.blink_check_acc.saturating_add(step);
        if inst.blink_check_acc >= BLINK_CHECK_MS {
            inst.blink_check_acc -= BLINK_CHECK_MS;
            inst.idle_ticks = inst.idle_ticks.wrapping_add(1);
            inst.submit_blink_timer(inst.idle_ticks);
        }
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
            inst.blink_left_ms = BLINK_HOLD_MS;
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
            if inst.images.is_some() {
                inst.start_anim();
            } else {
                inst.blink_left_ms = BLINK_HOLD_MS;
            }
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
    let inst = unsafe { &mut *(instance as *mut GfEyes) };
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
    tick_interval_ms: TICK_MS,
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
    fn every_is_seconds_of_quiet_before_one_gif_play() {
        assert_eq!(parse_every_ms(""), DEFAULT_EVERY_MS);
        assert_eq!(parse_every_ms("default"), DEFAULT_EVERY_MS);
        assert_eq!(parse_every_ms("nope"), DEFAULT_EVERY_MS);
        assert_eq!(parse_every_ms("0"), 0);
        assert_eq!(parse_every_ms("off"), 0);
        assert_eq!(parse_every_ms("never"), 0);
        assert_eq!(parse_every_ms(" 8 "), 8_000);
        assert_eq!(parse_every_ms("8s"), 8_000);
        assert_eq!(parse_every_ms("1"), 1_000);
        assert_eq!(parse_every_ms("0.2"), 1_000);
        assert_eq!(parse_every_ms("1200"), 1_200_000);
    }

    #[test]
    fn gif_plays_once_on_its_own_delays_then_stops() {
        let delays = [100u16, 100];
        let (acc, index, moved, finished) = advance_playback(0, 0, 50, &delays);
        assert!(!moved);
        assert!(!finished);
        assert_eq!((acc, index), (50, 0));
        let (acc, index, moved, finished) = advance_playback(acc, index, 50, &delays);
        assert!(moved);
        assert!(!finished);
        assert_eq!((acc, index), (0, 1));
        let (acc, index, moved, finished) = advance_playback(acc, index, 100, &delays);
        assert!(moved);
        assert!(finished);
        assert_eq!((acc, index), (0, 0));

        let (acc, index, moved, finished) = advance_playback(0, 0, 1_000, &delays);
        assert!(moved);
        assert!(finished);
        assert_eq!((acc, index), (0, 0));
    }
}
