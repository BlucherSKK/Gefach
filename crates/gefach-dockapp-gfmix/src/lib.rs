// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfmix` — Window Maker `wmix`-inspired volume/microphone knob + LED meter dockapp.
//!
//! `type="volume"` (default) controls the default audio sink, `type="microphone"`
//! controls the default audio source. Both use the same knob and LED meter.

use gefach_dockapp_abi::pzdc::PzdcState;
use std::ffi::c_void;
use std::process::Command;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::i18n::{self, Phrases};
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_BUTTON_RIGHT, DOCKAPP_JUSTIFY_CENTER, DOCKAPP_JUSTIFY_LEFT,
    DOCKAPP_POINTER_CLICK, DOCKAPP_POINTER_SCROLL, DockappDescriptor, DockappParam,
    DockappPointerEvent, DockappRgba, DockappStyle, GEFACH_DOCKAPP_ABI_VERSION, HostApi,
    find_param,
};

const MOD_NAME: &[u8] = b"gfmix";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};
const TASK_POLL: u64 = 1;
const TASK_APPLY: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MixKind {
    Volume,
    Microphone,
}

impl MixKind {
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "microphone" | "mic" | "micro" | "input" => Self::Microphone,
            _ => Self::Volume,
        }
    }

    fn target(self) -> AudioTarget {
        match self {
            Self::Volume => VOLUME_TARGET,
            Self::Microphone => MICROPHONE_TARGET,
        }
    }

    fn title(self, phrases: &Phrases) -> &'static str {
        match self {
            Self::Volume => phrases.vol,
            Self::Microphone => i18n::microphone_label(phrases.id),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct AudioTarget {
    wpctl_target: &'static str,
    pactl_get_volume: &'static str,
    pactl_get_mute: &'static str,
    pactl_set_volume: &'static str,
    pactl_set_mute: &'static str,
    pactl_target: &'static str,
    alsa_control: &'static str,
}

const VOLUME_TARGET: AudioTarget = AudioTarget {
    wpctl_target: "@DEFAULT_AUDIO_SINK@",
    pactl_get_volume: "get-sink-volume",
    pactl_get_mute: "get-sink-mute",
    pactl_set_volume: "set-sink-volume",
    pactl_set_mute: "set-sink-mute",
    pactl_target: "@DEFAULT_SINK@",
    alsa_control: "Master",
};

const MICROPHONE_TARGET: AudioTarget = AudioTarget {
    wpctl_target: "@DEFAULT_AUDIO_SOURCE@",
    pactl_get_volume: "get-source-volume",
    pactl_get_mute: "get-source-mute",
    pactl_set_volume: "set-source-volume",
    pactl_set_mute: "set-source-mute",
    pactl_target: "@DEFAULT_SOURCE@",
    alsa_control: "Capture",
};

fn query_audio(kind: MixKind) -> Option<(u8, bool)> {
    let target = kind.target();
    // 1. WirePlumber (wpctl)
    if let Ok(out) = Command::new("wpctl").args(["get-volume", target.wpctl_target]).output() {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            let muted = txt.contains("MUTED");
            if let Some(num) = txt.split_whitespace().nth(1).and_then(|s| s.parse::<f32>().ok()) {
                return Some(((num * 100.0).round().clamp(0.0, 100.0) as u8, muted));
            }
        }
    }
    // 2. PulseAudio / pipewire-pulse (pactl)
    if let Ok(out) =
        Command::new("pactl").args([target.pactl_get_volume, target.pactl_target]).output()
    {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            let vol = txt
                .split('%')
                .next()
                .and_then(|p| p.split_whitespace().last())
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(50)
                .min(100);
            let muted = Command::new("pactl")
                .args([target.pactl_get_mute, target.pactl_target])
                .output()
                .ok()
                .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("yes"));
            return Some((vol, muted));
        }
    }
    // 3. ALSA (amixer)
    if let Ok(out) = Command::new("amixer").args(["get", target.alsa_control]).output() {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            let muted = txt.contains("[off]");
            let vol = txt
                .split('[')
                .find_map(|seg| seg.strip_suffix("%]").or_else(|| seg.split("%]").next()))
                .and_then(|s| s.trim().parse::<u8>().ok())
                .unwrap_or(50)
                .min(100);
            return Some((vol, muted));
        }
    }
    None
}

fn apply_audio(kind: MixKind, volume: u8, muted: bool) {
    let target = kind.target();
    let pct = volume.min(100);
    if Command::new("wpctl")
        .args(["set-volume", target.wpctl_target, &format!("{pct}%")])
        .status()
        .is_ok_and(|s| s.success())
    {
        let _ = Command::new("wpctl")
            .args([
                "set-mute",
                target.wpctl_target,
                if muted {
                    "1"
                } else {
                    "0"
                },
            ])
            .status();
        return;
    }
    if Command::new("pactl")
        .args([target.pactl_set_volume, target.pactl_target, &format!("{pct}%")])
        .status()
        .is_ok_and(|s| s.success())
    {
        let _ = Command::new("pactl")
            .args([
                target.pactl_set_mute,
                target.pactl_target,
                if muted {
                    "1"
                } else {
                    "0"
                },
            ])
            .status();
        return;
    }
    let _ = Command::new("amixer")
        .args([
            "set",
            target.alsa_control,
            &format!("{pct}%"),
            if muted {
                "mute"
            } else {
                "unmute"
            },
        ])
        .status();
}

struct GfMix {
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    phrases: Phrases,
    kind: MixKind,
    volume: u8,
    muted: bool,
    step: u8,
    dummy: bool,
    in_flight: bool,
}

impl GfMix {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let ok = if self.dummy {
            let vol = self.volume;
            let muted = self.muted;
            self.host.submit_boxed_task::<(), _>(TASK_POLL, move |emit| {
                emit(&[vol, u8::from(muted)]);
            })
        } else {
            let kind = self.kind;
            self.host.submit_boxed_task::<(), _>(TASK_POLL, move |emit| {
                if let Some((vol, muted)) = query_audio(kind) {
                    emit(&[vol, u8::from(muted)]);
                } else {
                    // Keep the poll cycle alive while PipeWire/PulseAudio is
                    // still starting after login; an empty result clears
                    // in_flight so the next tick retries.
                    emit(&[]);
                }
            })
        };
        if !ok {
            self.in_flight = false;
        }
    }

    fn submit_apply(&self) {
        if self.dummy {
            self.host.submit_boxed_task::<(), _>(TASK_APPLY, |_emit| {});
            return;
        }
        let vol = self.volume;
        let muted = self.muted;
        let kind = self.kind;
        self.host.submit_boxed_task::<(), _>(TASK_APPLY, move |_emit| {
            apply_audio(kind, vol, muted);
        });
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let bg = self.style.bg_color;
        let fg = self.style.font_color;

        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let pad = 3;
        let head_h = 12.min((hi / 4).max(9));
        let foot_h = 11.min((hi / 4).max(8));

        // Mute LED indicator button (top-right)
        let led_col = if self.muted {
            DockappRgba::rgb(0xbf, 0x61, 0x6a)
        } else {
            DockappRgba::rgb(0x63, 0xe6, 0x8d)
        };
        c.fill_circle((wi - pad - 4) as f32, (pad + head_h / 2) as f32, 3.0, led_col);

        // Rotary knob (left-center)
        let body_y = pad + head_h + 1;
        let body_h = (hi - body_y - foot_h - pad).max(16);
        let meter_w = (wi / 5).clamp(8, 14);
        let meter_x = wi - pad - meter_w;
        let knob_cx = (pad + meter_x - 2) as f32 * 0.5;
        let knob_cy = body_y as f32 + body_h as f32 * 0.5;
        let knob_r = ((meter_x - pad - 6).min(body_h - 4) as f32 * 0.48).max(7.0);

        // Dial ticks from 135 deg to 405 deg
        for i in 0..=8 {
            let frac = i as f32 / 8.0;
            let ang = (135.0 + frac * 270.0).to_radians();
            let (s, cs) = ang.sin_cos();
            let tick_col = if frac * 100.0 <= self.volume as f32 && !self.muted {
                DockappRgba::rgb(0x63, 0xe6, 0xbe)
            } else {
                fg.darken(45)
            };
            c.draw_line(
                knob_cx + cs * (knob_r + 1.0),
                knob_cy + s * (knob_r + 1.0),
                knob_cx + cs * (knob_r + 3.0),
                knob_cy + s * (knob_r + 3.0),
                1.0,
                tick_col,
            );
        }
        c.fill_circle(knob_cx, knob_cy, knob_r, bg.darken(30));
        c.draw_circle(knob_cx, knob_cy, knob_r, 1.3, bg.lighten(38));

        let needle_ang = (135.0 + (self.volume as f32 / 100.0) * 270.0).to_radians();
        let (ns, nc) = needle_ang.sin_cos();
        let needle_col = if self.muted {
            DockappRgba::rgb(0xbf, 0x61, 0x6a)
        } else {
            fg
        };
        c.draw_line(
            knob_cx + nc * (knob_r * 0.2),
            knob_cy + ns * (knob_r * 0.2),
            knob_cx + nc * (knob_r - 1.5),
            knob_cy + ns * (knob_r - 1.5),
            1.8,
            needle_col,
        );

        // Vertical segmented LED meter (right)
        c.fill_rect(meter_x, body_y, meter_w, body_h, DockappRgba::rgb(0x0c, 0x10, 0x14));
        let segs = 10i32;
        let seg_h = ((body_h - 4) / segs).max(1);
        for i in 0..segs {
            let threshold = ((i + 1) * 100 / segs) as u8;
            let lit = !self.muted && self.volume >= threshold.saturating_sub(4);
            let sy = body_y + body_h - 2 - (i + 1) * seg_h;
            let col = if lit {
                if i >= 8 {
                    DockappRgba::rgb(0xbf, 0x61, 0x6a)
                } else if i >= 6 {
                    DockappRgba::rgb(0xeb, 0xcb, 0x8b)
                } else {
                    DockappRgba::rgb(0x63, 0xe6, 0x8d)
                }
            } else {
                DockappRgba::rgb(0x23, 0x2a, 0x33)
            };
            c.fill_rect(meter_x + 2, sy + 1, meter_w - 4, (seg_h - 1).max(1), col);
        }
        drop(c);

        let px = (self.style.font_size * 0.72).clamp(6.0, 12.0);
        let title = if self.muted {
            self.phrases.mute
        } else {
            self.kind.title(&self.phrases)
        };
        self.host.draw_text_str(
            buf,
            w,
            h,
            title,
            pad as f32,
            pad as f32,
            (wi - pad * 2 - 9) as f32,
            head_h as f32,
            px,
            fg,
            DOCKAPP_JUSTIFY_LEFT,
        );
        let pct_label = format!("{}%", self.volume);
        self.host.draw_text_str(
            buf,
            w,
            h,
            &pct_label,
            pad as f32,
            (hi - foot_h - 1) as f32,
            (wi - pad * 2) as f32,
            foot_h as f32,
            (px * 0.92).max(6.0),
            fg,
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
    let step = unsafe { find_param(params, "step") }
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|s| s.clamp(1, 25))
        .unwrap_or(5);
    let dummy = unsafe { find_param(params, "backend") }
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("dummy"));
    let kind = unsafe { find_param(params, "type") }.map(MixKind::parse).unwrap_or(MixKind::Volume);
    let lang = unsafe { i18n::lang_from_params(params) };
    let mut inst = Box::new(GfMix {
        pzdc: PzdcState::new(),
        host,
        style,
        phrases: i18n::phrases(lang),
        kind,
        volume: 50,
        muted: false,
        step,
        dummy,
        in_flight: false,
    });
    inst.submit_poll();
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfMix));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            (*(instance as *mut GfMix)).style = style;
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfMix) };
    inst.submit_poll();
    false
}

extern "C" fn on_task_result(
    instance: *mut c_void,
    task_id: u64,
    data_ptr: *const u8,
    data_len: usize,
) -> bool {
    if instance.is_null() || task_id != TASK_POLL {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfMix) };
    inst.in_flight = false;
    if data_ptr.is_null() || data_len < 2 {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data_ptr, data_len) };
    let vol = bytes[0].min(100);
    let muted = bytes[1] != 0;
    if vol != inst.volume || muted != inst.muted {
        inst.volume = vol;
        inst.muted = muted;
        true
    } else {
        false
    }
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfMix) };
    match event.kind {
        DOCKAPP_POINTER_SCROLL => {
            if event.scroll_y < 0.0 {
                inst.volume = inst.volume.saturating_add(inst.step).min(100);
            } else if event.scroll_y > 0.0 {
                inst.volume = inst.volume.saturating_sub(inst.step);
            } else {
                return false;
            }
            inst.submit_apply();
            true
        }
        DOCKAPP_POINTER_CLICK => {
            let ts = inst.style.tile_size.max(1) as f32;
            let pad = 3.0;
            let head_h = 12.0_f32.min((ts * 0.25).max(9.0));
            let foot_h = 11.0_f32.min((ts * 0.25).max(8.0));
            let meter_w = (ts * 0.2).clamp(8.0, 14.0);
            let meter_x = ts - pad - meter_w;
            if event.button == DOCKAPP_BUTTON_RIGHT
                || (event.button == DOCKAPP_BUTTON_LEFT && event.local_y <= pad + head_h + 2.0)
            {
                inst.muted = !inst.muted;
                inst.submit_apply();
                return true;
            }
            if event.button == DOCKAPP_BUTTON_LEFT && event.local_x >= meter_x {
                let body_y = pad + head_h + 1.0;
                let body_h = (ts - body_y - foot_h - pad).max(16.0);
                let frac = 1.0 - ((event.local_y - body_y) / body_h).clamp(0.0, 1.0);
                inst.volume = (frac * 100.0).round() as u8;
                inst.muted = false;
                inst.submit_apply();
                return true;
            }
            false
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
    let inst = unsafe { &*(instance as *const GfMix) };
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
    let inst = unsafe { &mut *(instance as *mut GfMix) };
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
    tick_interval_ms: 1500,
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
    fn type_defaults_to_volume_and_accepts_microphone() {
        assert_eq!(MixKind::parse(""), MixKind::Volume);
        assert_eq!(MixKind::parse("volume"), MixKind::Volume);
        assert_eq!(MixKind::parse("nonsense"), MixKind::Volume);
        assert_eq!(MixKind::parse("microphone"), MixKind::Microphone);
        assert_eq!(MixKind::parse("  MIC "), MixKind::Microphone);
    }

    #[test]
    fn microphone_uses_input_target_and_localized_title() {
        let mic = MixKind::Microphone.target();
        assert_eq!(mic.wpctl_target, "@DEFAULT_AUDIO_SOURCE@");
        assert_eq!(mic.pactl_target, "@DEFAULT_SOURCE@");
        assert_eq!(mic.pactl_set_volume, "set-source-volume");
        assert_eq!(mic.alsa_control, "Capture");
        let vol = MixKind::Volume.target();
        assert_eq!(vol.wpctl_target, "@DEFAULT_AUDIO_SINK@");
        assert_eq!(vol.alsa_control, "Master");

        let en = i18n::phrases("en");
        let ru = i18n::phrases("ru");
        assert_eq!(MixKind::Volume.title(&en), "VOL");
        assert_eq!(MixKind::Microphone.title(&en), "MIC");
        assert_eq!(MixKind::Microphone.title(&ru), "МИКРО");
    }
}
