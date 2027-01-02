// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfclock` — Window Maker `wmclock`-inspired digital LCD + calendar dockapp.

use gefach_dockapp_abi::pzdc::PzdcState;
use std::ffi::c_void;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::i18n::{self, Phrases};
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_JUSTIFY_CENTER, DOCKAPP_POINTER_CLICK, DockappDescriptor,
    DockappParam, DockappPointerEvent, DockappRgba, DockappStyle, GEFACH_DOCKAPP_ABI_VERSION,
    HostApi, find_param,
};

const MOD_NAME: &[u8] = b"gfclock";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TimeSnap {
    hour: u8,
    min: u8,
    sec: u8,
    wday: u8,
    mday: u8,
    mon: u8,
}

impl Default for TimeSnap {
    fn default() -> Self {
        Self {
            hour: 0,
            min: 0,
            sec: 0,
            wday: 0,
            mday: 1,
            mon: 0,
        }
    }
}

/// Weekday and month pixel size. Twice the previous label
/// (`row_h * 0.72`, capped at the dock font and at 6..=13).
fn calendar_label_px(row_h: i32, font_size: f32) -> f32 {
    (row_h as f32 * 0.72).min(font_size * 0.72).clamp(6.0, 13.0) * 2.0
}

/// Right column wide enough for three narrow capitals at `label_px`.
fn calendar_right_width(box_w: i32, label_px: f32) -> i32 {
    let month_w = (label_px * 1.56).ceil() as i32;
    let right_min = (box_w * 46 / 100).max(1);
    let right_max = (box_w - 8).max(right_min);
    month_w.clamp(right_min, right_max)
}

fn read_local_time() -> TimeSnap {
    let mut now: libc::time_t = 0;
    let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
    unsafe {
        libc::time(&mut now);
        libc::localtime_r(&now, &mut tm);
    }
    TimeSnap {
        hour: tm.tm_hour.clamp(0, 23) as u8,
        min: tm.tm_min.clamp(0, 59) as u8,
        sec: tm.tm_sec.clamp(0, 59) as u8,
        wday: tm.tm_wday.clamp(0, 6) as u8,
        mday: tm.tm_mday.clamp(1, 31) as u8,
        mon: tm.tm_mon.clamp(0, 11) as u8,
    }
}

struct GfClock {
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    phrases: Phrases,
    use_12h: bool,
    time: TimeSnap,
    in_flight: bool,
}

impl GfClock {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let ok = self.host.submit_boxed_task::<(), _>(1, |emit| {
            let t = read_local_time();
            emit(&[t.hour, t.min, t.sec, t.wday, t.mday, t.mon]);
        });
        if !ok {
            self.in_flight = false;
        }
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let bg = self.style.bg_color;
        let fg = self.style.font_color;
        let lcd_bg = DockappRgba::rgb(0x14, 0x1b, 0x16);
        let lcd_on = DockappRgba::rgb(0x63, 0xe6, 0xbe);
        let lcd_dim = DockappRgba::rgb(0x21, 0x33, 0x29);

        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let pad = (wi / 16).max(2);
        let lcd_span = ((hi - pad * 3) * 42 / 100).max(16);
        let cal_span = (hi - (pad + lcd_span + pad) - pad).max(12);
        let label_half = ((cal_span - 4).max(8) / 2).max(1);
        // Two pixels move from the clock to the calendar so the doubled labels stay apart.
        let lcd_h = if lcd_span > 16 {
            lcd_span - 2
        } else {
            lcd_span
        };
        let lcd_y = pad;
        let lcd_w = (wi - pad * 2).max(10);
        c.fill_rect(pad, lcd_y, lcd_w, lcd_h, lcd_bg);
        c.draw_bevel_inset(
            pad,
            lcd_y,
            lcd_w,
            lcd_h,
            bg.lighten(32),
            DockappRgba::rgb(0x05, 0x05, 0x05),
        );

        let display_hour = if self.use_12h {
            let h12 = self.time.hour % 12;
            if h12 == 0 {
                12
            } else {
                h12
            }
        } else {
            self.time.hour
        };
        let d0 = display_hour / 10;
        let d1 = display_hour % 10;
        let d2 = self.time.min / 10;
        let d3 = self.time.min % 10;

        let inner_w = (lcd_w - 6).max(8);
        let dw = ((inner_w - 7) / 4).clamp(4, 12);
        let dh = (lcd_h - 6).clamp(8, 22);
        let colon_w = 3;
        let total_w = dw * 4 + 2 + colon_w + 2;
        let start_x = pad + (lcd_w - total_w) / 2;
        let dy = lcd_y + (lcd_h - dh) / 2;

        c.draw_7seg_digit(
            start_x,
            dy,
            dw,
            dh,
            d0,
            if self.use_12h && d0 == 0 {
                lcd_dim
            } else {
                lcd_on
            },
        );
        c.draw_7seg_digit(start_x + dw + 1, dy, dw, dh, d1, lcd_on);
        let colon_col = if self.time.sec % 2 == 0 {
            lcd_on
        } else {
            lcd_dim
        };
        let cx = start_x + dw * 2 + 3;
        c.fill_rect(cx, dy + dh / 3 - 1, 2, 2, colon_col);
        c.fill_rect(cx, dy + (dh * 2) / 3, 2, 2, colon_col);
        c.draw_7seg_digit(cx + colon_w + 1, dy, dw, dh, d2, lcd_on);
        c.draw_7seg_digit(cx + colon_w + dw + 2, dy, dw, dh, d3, lcd_on);

        // Lower calendar card
        let cal_y = lcd_y + lcd_h + pad;
        let cal_h = (hi - cal_y - pad).max(12);
        let cal_bg = bg.lighten(12);
        c.fill_rect(pad, cal_y, lcd_w, cal_h, cal_bg);
        c.draw_bevel_inset(pad, cal_y, lcd_w, cal_h, bg.lighten(45), bg.darken(40));

        let day_name = self.phrases.days[self.time.wday as usize % 7];
        let mon_name = self.phrases.months[self.time.mon as usize % 12];
        let day_num = format!("{}", self.time.mday);

        // Day number is vertically centered on the left. Month sits above the
        // weekday. Those two labels are twice the previous pixel size.
        let inset = 2;
        let box_x = pad + inset;
        let box_y = cal_y + inset;
        let box_w = (lcd_w - inset * 2).max(8);
        let box_h = (cal_h - inset * 2).max(8);
        let small_px = calendar_label_px(label_half, self.style.font_size);
        let right_w = calendar_right_width(box_w, small_px).clamp(1, box_w - 1);
        let left_w = box_w - right_w;
        let right_x = box_x + left_w;
        let half = box_h / 2;
        let big_px = (box_h as f32 * 0.78).min(left_w as f32 * 0.78).clamp(8.0, 28.0);
        let accent = DockappRgba::rgb(0xbf, 0x61, 0x6a);

        self.host.draw_text_str(
            buf,
            w,
            h,
            &day_num,
            box_x as f32,
            box_y as f32,
            left_w as f32,
            box_h as f32,
            big_px,
            fg,
            DOCKAPP_JUSTIFY_CENTER,
        );
        self.host.draw_text_str(
            buf,
            w,
            h,
            mon_name,
            right_x as f32,
            box_y as f32,
            right_w as f32,
            half as f32,
            small_px,
            fg,
            DOCKAPP_JUSTIFY_CENTER,
        );
        self.host.draw_text_str(
            buf,
            w,
            h,
            day_name,
            right_x as f32,
            (box_y + half) as f32,
            right_w as f32,
            (box_h - half) as f32,
            small_px,
            accent,
            DOCKAPP_JUSTIFY_CENTER,
        );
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
    let use_12h = unsafe { find_param(params, "format") }
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("12h") || v.trim() == "12");
    let phrases = unsafe { i18n::lang_from_params(params) };
    let mut inst = Box::new(GfClock {
        pzdc: PzdcState::new(),
        host,
        style,
        phrases: i18n::phrases(phrases),
        use_12h,
        time: read_local_time(),
        in_flight: false,
    });
    inst.submit_poll();
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfClock));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            (*(instance as *mut GfClock)).style = style;
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfClock) };
    inst.submit_poll();
    false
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
    let inst = unsafe { &mut *(instance as *mut GfClock) };
    inst.in_flight = false;
    if data_ptr.is_null() || data_len < 6 {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data_ptr, data_len) };
    let next = TimeSnap {
        hour: bytes[0].min(23),
        min: bytes[1].min(59),
        sec: bytes[2].min(59),
        wday: bytes[3].min(6),
        mday: bytes[4].clamp(1, 31),
        mon: bytes[5].min(11),
    };
    if next != inst.time {
        inst.time = next;
        true
    } else {
        false
    }
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    if event.kind == DOCKAPP_POINTER_CLICK && event.button == DOCKAPP_BUTTON_LEFT {
        let inst = unsafe { &mut *(instance as *mut GfClock) };
        inst.use_12h = !inst.use_12h;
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
    let inst = unsafe { &*(instance as *const GfClock) };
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
    let inst = unsafe { &mut *(instance as *mut GfClock) };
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
    tick_interval_ms: 500,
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
    use super::{calendar_label_px, calendar_right_width};

    #[test]
    fn weekday_and_month_are_twice_the_previous_label() {
        // 64px tile: the calendar row that used to set the label size.
        let row_h = 13;
        let font_size = 24.0;
        let previous = (row_h as f32 * 0.72).min(font_size * 0.72).clamp(6.0, 13.0);
        let px = calendar_label_px(row_h, font_size);
        assert!((px - previous * 2.0).abs() < f32::EPSILON);
        assert!((px - 18.72).abs() < 0.01);
    }

    #[test]
    fn month_column_fits_three_narrow_capitals() {
        let px = calendar_label_px(13, 24.0);
        let box_w = 52;
        let right = calendar_right_width(box_w, px);
        let three = px * 0.5 * 3.0;
        assert!(
            (right as f32) + 0.01 >= three,
            "right {right} is narrower than three capitals {three}"
        );
        assert!(box_w - right >= 8);
    }
}
