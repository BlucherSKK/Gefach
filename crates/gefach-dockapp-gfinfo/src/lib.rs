// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfinfo` — Window Maker `wmifinfo`-inspired network interface monitor dockapp.

use std::ffi::c_void;
use std::fs;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_JUSTIFY_CENTER, DOCKAPP_JUSTIFY_LEFT, DOCKAPP_JUSTIFY_RIGHT,
    DOCKAPP_POINTER_CLICK, DockappDescriptor, DockappParam, DockappPointerEvent, DockappRgba,
    DockappStyle, GEFACH_DOCKAPP_ABI_VERSION, HostApi, find_param,
};

const MOD_NAME: &[u8] = b"gfinfo";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};
const HISTORY_LEN: usize = 24;

#[derive(Clone, Debug)]
struct NetSample {
    name: String,
    up: bool,
    rx_bytes: u64,
    tx_bytes: u64,
}

fn read_net_samples() -> Vec<NetSample> {
    let Ok(text) = fs::read_to_string("/proc/net/dev") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines().skip(2) {
        let Some((name_part, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name_part.trim();
        if name.is_empty() {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 9 {
            continue;
        }
        let rx_bytes = cols[0].parse::<u64>().unwrap_or(0);
        let tx_bytes = cols[8].parse::<u64>().unwrap_or(0);
        let state =
            fs::read_to_string(format!("/sys/class/net/{name}/operstate")).unwrap_or_default();
        let up = state.trim().eq_ignore_ascii_case("up") || name == "lo";
        out.push(NetSample {
            name: name.to_string(),
            up,
            rx_bytes,
            tx_bytes,
        });
    }
    out
}

fn encode_samples(samples: &[NetSample]) -> Vec<u8> {
    let mut s = String::new();
    for n in samples {
        s.push_str(&format!("{}\t{}\t{}\t{}\n", n.name, u8::from(n.up), n.rx_bytes, n.tx_bytes));
    }
    s.into_bytes()
}

fn decode_samples(bytes: &[u8]) -> Vec<NetSample> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    for line in text.lines() {
        let mut p = line.split('\t');
        let (Some(name), Some(up), Some(rx), Some(tx)) = (p.next(), p.next(), p.next(), p.next())
        else {
            continue;
        };
        out.push(NetSample {
            name: name.to_string(),
            up: up == "1",
            rx_bytes: rx.parse().unwrap_or(0),
            tx_bytes: tx.parse().unwrap_or(0),
        });
    }
    out
}

fn format_rate(bytes_per_sec: u64) -> String {
    if bytes_per_sec >= 1024 * 1024 * 1024 {
        format!("{:.1}G", bytes_per_sec as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes_per_sec >= 1024 * 1024 {
        format!("{:.1}M", bytes_per_sec as f64 / (1024.0 * 1024.0))
    } else if bytes_per_sec >= 1024 {
        format!("{}K", bytes_per_sec / 1024)
    } else {
        format!("{}B", bytes_per_sec)
    }
}

struct GfInfo {
    host: HostApi,
    style: DockappStyle,
    preferred_iface: Option<String>,
    selected_idx: usize,
    ifaces: Vec<NetSample>,
    prev_rx: u64,
    prev_tx: u64,
    rx_hist: [u64; HISTORY_LEN],
    tx_hist: [u64; HISTORY_LEN],
    has_prev: bool,
    in_flight: bool,
}

impl GfInfo {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let ok = self.host.submit_boxed_task::<(), _>(1, |emit| {
            let samples = read_net_samples();
            emit(&encode_samples(&samples));
        });
        if !ok {
            self.in_flight = false;
        }
    }

    fn current(&self) -> Option<&NetSample> {
        if self.ifaces.is_empty() {
            return None;
        }
        if let Some(ref pref) = self.preferred_iface {
            if let Some(s) = self.ifaces.iter().find(|i| i.name.eq_ignore_ascii_case(pref)) {
                return Some(s);
            }
        }
        self.ifaces.get(self.selected_idx % self.ifaces.len())
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let bg = self.style.bg_color;
        let fg = self.style.font_color;
        let panel_bg = DockappRgba::rgb(0x10, 0x16, 0x1d);
        let rx_col = DockappRgba::rgb(0x63, 0xe6, 0x8d);
        let tx_col = DockappRgba::rgb(0xf0, 0xb3, 0x57);

        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let pad = 3;
        let head_h = 12.min((hi / 4).max(9));
        let foot_h = 12.min((hi / 4).max(9));
        let graph_y = pad + head_h + 1;
        let graph_h = (hi - graph_y - foot_h - pad).max(10);
        let graph_w = (wi - pad * 2).max(10);

        let (iface_name, is_up) = match self.current() {
            Some(s) => (s.name.as_str(), s.up),
            None => ("N/A", false),
        };
        // Carrier status LED
        let led_col = if is_up {
            rx_col
        } else {
            DockappRgba::rgb(0xd9, 0x53, 0x4f)
        };
        c.fill_circle((wi - pad - 4) as f32, (pad + head_h / 2) as f32, 3.0, led_col);

        // Recessed graph well
        c.fill_rect(pad, graph_y, graph_w, graph_h, panel_bg);
        c.draw_bevel_inset(
            pad,
            graph_y,
            graph_w,
            graph_h,
            bg.lighten(32),
            DockappRgba::rgb(0x04, 0x04, 0x04),
        );

        let max_rate =
            self.rx_hist.iter().chain(self.tx_hist.iter()).copied().max().unwrap_or(1).max(1024);
        let bar_area_w = (graph_w - 2).max(1);
        let mid_y = graph_y + graph_h / 2;
        c.fill_rect(pad + 1, mid_y, bar_area_w, 1, DockappRgba::rgb(0x2b, 0x33, 0x3d));

        let half_h = (graph_h / 2 - 2).max(2);
        for x in 0..bar_area_w {
            let idx = (x as usize * HISTORY_LEN) / bar_area_w as usize;
            let rx_v = self.rx_hist[idx.min(HISTORY_LEN - 1)];
            let tx_v = self.tx_hist[idx.min(HISTORY_LEN - 1)];
            let rh = ((rx_v as f64 / max_rate as f64) * half_h as f64).round() as i32;
            let th = ((tx_v as f64 / max_rate as f64) * half_h as f64).round() as i32;
            if rh > 0 {
                c.fill_rect(pad + 1 + x, mid_y - rh, 1, rh, rx_col);
            }
            if th > 0 {
                c.fill_rect(pad + 1 + x, mid_y + 1, 1, th, tx_col);
            }
        }
        drop(c);

        let px = (self.style.font_size * 0.72).clamp(6.0, 12.0);
        let short_name = if iface_name.len() > 6 {
            &iface_name[..6]
        } else {
            iface_name
        };
        self.host.draw_text_str(
            buf,
            w,
            h,
            short_name,
            pad as f32,
            pad as f32,
            (wi - pad * 2 - 9) as f32,
            head_h as f32,
            px,
            fg,
            DOCKAPP_JUSTIFY_LEFT,
        );
        let rx_rate = self.rx_hist[HISTORY_LEN - 1];
        let tx_rate = self.tx_hist[HISTORY_LEN - 1];
        let foot_y = (hi - foot_h - 1) as f32;
        self.host.draw_text_str(
            buf,
            w,
            h,
            &format_rate(rx_rate),
            pad as f32,
            foot_y,
            (graph_w / 2) as f32,
            foot_h as f32,
            (px * 0.92).max(6.0),
            rx_col,
            DOCKAPP_JUSTIFY_LEFT,
        );
        self.host.draw_text_str(
            buf,
            w,
            h,
            &format_rate(tx_rate),
            (pad + graph_w / 2) as f32,
            foot_y,
            (graph_w / 2) as f32,
            foot_h as f32,
            (px * 0.92).max(6.0),
            tx_col,
            DOCKAPP_JUSTIFY_RIGHT,
        );
        let _ = DOCKAPP_JUSTIFY_CENTER;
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
    let preferred_iface = unsafe { find_param(params, "interface") }
        .or_else(|| unsafe { find_param(params, "iface") })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut inst = Box::new(GfInfo {
        host,
        style,
        preferred_iface,
        selected_idx: 0,
        ifaces: Vec::new(),
        prev_rx: 0,
        prev_tx: 0,
        rx_hist: [0; HISTORY_LEN],
        tx_hist: [0; HISTORY_LEN],
        has_prev: false,
        in_flight: false,
    });
    inst.submit_poll();
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfInfo));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            (*(instance as *mut GfInfo)).style = style;
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfInfo) };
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
    let inst = unsafe { &mut *(instance as *mut GfInfo) };
    inst.in_flight = false;
    let bytes = if data_ptr.is_null() || data_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data_ptr, data_len) }
    };
    let next = decode_samples(bytes);
    if !next.is_empty() && inst.ifaces.is_empty() && inst.preferred_iface.is_none() {
        if let Some(pos) = next.iter().position(|s| s.name != "lo" && s.up) {
            inst.selected_idx = pos;
        }
    }
    inst.ifaces = next;
    let (rx, tx) = match inst.current() {
        Some(s) => (s.rx_bytes, s.tx_bytes),
        None => (0, 0),
    };
    if inst.has_prev {
        let drx = rx.saturating_sub(inst.prev_rx);
        let dtx = tx.saturating_sub(inst.prev_tx);
        inst.rx_hist.rotate_left(1);
        inst.tx_hist.rotate_left(1);
        inst.rx_hist[HISTORY_LEN - 1] = drx;
        inst.tx_hist[HISTORY_LEN - 1] = dtx;
    }
    inst.prev_rx = rx;
    inst.prev_tx = tx;
    inst.has_prev = true;
    true
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    if event.kind == DOCKAPP_POINTER_CLICK && event.button == DOCKAPP_BUTTON_LEFT {
        let inst = unsafe { &mut *(instance as *mut GfInfo) };
        if !inst.ifaces.is_empty() {
            inst.preferred_iface = None;
            inst.selected_idx = (inst.selected_idx + 1) % inst.ifaces.len();
            inst.has_prev = false;
            inst.rx_hist = [0; HISTORY_LEN];
            inst.tx_hist = [0; HISTORY_LEN];
            return true;
        }
    }
    false
}

extern "C" fn render(instance: *mut c_void, out_rgba: *mut u8, width: u32, height: u32) {
    if instance.is_null() || out_rgba.is_null() || width == 0 || height == 0 {
        return;
    }
    let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let buf = unsafe { std::slice::from_raw_parts_mut(out_rgba, len) };
    let inst = unsafe { &*(instance as *const GfInfo) };
    inst.render_into(buf, width, height);
}

static DESCRIPTOR: DockappDescriptor = DockappDescriptor {
    abi_version: GEFACH_DOCKAPP_ABI_VERSION,
    name_ptr: MOD_NAME.as_ptr(),
    name_len: MOD_NAME.len(),
    version_ptr: MOD_VERSION.as_ptr(),
    version_len: MOD_VERSION.len(),
    tick_interval_ms: 1000,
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
