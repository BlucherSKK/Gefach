// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfinfo` — one scrolling meter, in the `wmifinfo` tile.
//!
//! `metric` is one of `net-load` (default), `cpu-temp`, `gpu-temp`, `cpu-load`,
//! `gpu-load`, `ram-load`, `vram-load`. The trace rises from the bottom of the well.
//! `net-load` is receive plus transmit; a click still cycles interfaces.

use std::ffi::c_void;
use std::fs;
use std::path::Path;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_JUSTIFY_CENTER, DOCKAPP_JUSTIFY_LEFT, DOCKAPP_POINTER_CLICK,
    DockappDescriptor, DockappParam, DockappPointerEvent, DockappRgba, DockappStyle,
    GEFACH_DOCKAPP_ABI_VERSION, HostApi, find_param,
};

const MOD_NAME: &[u8] = b"gfinfo";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};
const HISTORY_LEN: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Metric {
    NetLoad,
    CpuTemp,
    GpuTemp,
    CpuLoad,
    GpuLoad,
    RamLoad,
    VramLoad,
}

impl Metric {
    fn header(self) -> &'static str {
        match self {
            Metric::NetLoad => "",
            Metric::CpuTemp => "CPU°",
            Metric::GpuTemp => "GPU°",
            Metric::CpuLoad => "CPU%",
            Metric::GpuLoad => "GPU%",
            Metric::RamLoad => "RAM",
            Metric::VramLoad => "VRAM",
        }
    }

    fn fixed_scale(self) -> Option<u64> {
        match self {
            Metric::NetLoad => None,
            Metric::CpuTemp
            | Metric::GpuTemp
            | Metric::CpuLoad
            | Metric::GpuLoad
            | Metric::RamLoad
            | Metric::VramLoad => Some(100),
        }
    }
}

fn parse_metric(raw: &str) -> Metric {
    let key = raw.trim().to_ascii_lowercase().replace('_', "-");
    match key.as_str() {
        "net-load" | "net" | "network" | "if" | "iface" => Metric::NetLoad,
        "cpu-temp" | "cputemp" => Metric::CpuTemp,
        "gpu-temp" | "gputemp" => Metric::GpuTemp,
        "cpu-load" | "cpul" | "cpu" => Metric::CpuLoad,
        "gpu-load" | "gpul" | "gpu" => Metric::GpuLoad,
        "ram-load" | "ram" | "mem" | "memory" => Metric::RamLoad,
        "vram-load" | "vram" => Metric::VramLoad,
        _ => Metric::NetLoad,
    }
}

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
    let mut s = String::from("N");
    for n in samples {
        s.push_str(&format!("{}\t{}\t{}\t{}\n", n.name, u8::from(n.up), n.rx_bytes, n.tx_bytes));
    }
    s.into_bytes()
}

fn decode_samples(bytes: &[u8]) -> Vec<NetSample> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('N').unwrap_or(&text);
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

/// `(total jiffies, idle+iowait)` from the aggregate `cpu` line of `/proc/stat`.
fn parse_cpu_jiffies(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next() != Some("cpu") {
        return None;
    }
    let nums: Vec<u64> = parts.filter_map(|s| s.parse().ok()).collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3].saturating_add(*nums.get(4).unwrap_or(&0));
    let total = nums.iter().fold(0u64, |acc, n| acc.saturating_add(*n));
    Some((total, idle))
}

fn cpu_load_percent(prev_total: u64, prev_idle: u64, total: u64, idle: u64) -> u64 {
    let dt = total.saturating_sub(prev_total);
    let di = idle.saturating_sub(prev_idle);
    if dt == 0 {
        return 0;
    }
    (dt.saturating_sub(di.min(dt)) * 100) / dt
}

fn ram_used_percent(text: &str) -> Option<u64> {
    let mut total = None;
    let mut avail = None;
    for line in text.lines() {
        let (key, rest) = if let Some(rest) = line.strip_prefix("MemTotal:") {
            ("total", rest)
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            ("avail", rest)
        } else {
            continue;
        };
        let n = rest.split_whitespace().next()?.parse::<u64>().ok()?;
        if key == "total" {
            total = Some(n);
        } else {
            avail = Some(n);
        }
    }
    let total = total?;
    let avail = avail?.min(total);
    if total == 0 {
        return None;
    }
    Some(((total - avail) * 100) / total)
}

fn sysfs_u64(path: &Path) -> Option<u64> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse().ok()
}

fn cpu_temp_c() -> Option<u64> {
    let root = Path::new("/sys/class/hwmon");
    let mut best_score = 0u8;
    let mut best = None;
    let entries = fs::read_dir(root).ok()?;
    for ent in entries.flatten() {
        let dir = ent.path();
        let name = fs::read_to_string(dir.join("name")).unwrap_or_default();
        let name = name.trim();
        let score = if matches!(name, "k10temp" | "coretemp" | "zenpower") {
            3
        } else if name.to_ascii_lowercase().contains("cpu") {
            2
        } else {
            0
        };
        if score == 0 || score < best_score {
            continue;
        }
        if let Some(temp) = hwmon_temp_c(&dir) {
            if score > best_score {
                best_score = score;
                best = Some(temp);
            }
        }
    }
    best
}

fn hwmon_temp_c(dir: &Path) -> Option<u64> {
    let mut fallback = None;
    for idx in 1..=8 {
        let input = dir.join(format!("temp{idx}_input"));
        let Some(milli) = sysfs_u64(&input) else {
            continue;
        };
        let label = fs::read_to_string(dir.join(format!("temp{idx}_label"))).unwrap_or_default();
        let label = label.to_ascii_lowercase();
        if label.contains("tdie") || label.contains("tctl") || label.contains("package") {
            return Some(milli / 1000);
        }
        if fallback.is_none() {
            fallback = Some(milli / 1000);
        }
    }
    fallback
}

struct GpuReading {
    temp_c: Option<u64>,
    busy: Option<u64>,
    vram_pct: Option<u64>,
}

fn gpu_reading() -> GpuReading {
    let mut best_vram = 0u64;
    let mut best: Option<GpuReading> = None;
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return GpuReading {
            temp_c: None,
            busy: None,
            vram_pct: None,
        };
    };
    for ent in entries.flatten() {
        let name = ent.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = ent.path().join("device");
        let total = sysfs_u64(&dev.join("mem_info_vram_total")).unwrap_or(0);
        let used = sysfs_u64(&dev.join("mem_info_vram_used")).unwrap_or(0);
        let busy = sysfs_u64(&dev.join("gpu_busy_percent"));
        let temp = hwmon_under(&dev.join("hwmon"));
        if total == 0 && busy.is_none() && temp.is_none() {
            continue;
        }
        if best.is_none() || total >= best_vram {
            best_vram = total;
            let vram_pct = (total > 0).then(|| (used.min(total) * 100) / total);
            best = Some(GpuReading {
                temp_c: temp,
                busy,
                vram_pct,
            });
        }
    }
    best.unwrap_or(GpuReading {
        temp_c: None,
        busy: None,
        vram_pct: None,
    })
}

fn hwmon_under(dir: &Path) -> Option<u64> {
    let entries = fs::read_dir(dir).ok()?;
    for ent in entries.flatten() {
        if let Some(temp) = hwmon_temp_c(&ent.path()) {
            return Some(temp);
        }
    }
    None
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

fn format_value(metric: Metric, value: u64) -> String {
    match metric {
        Metric::NetLoad => format_rate(value),
        Metric::CpuTemp | Metric::GpuTemp => format!("{value}°"),
        Metric::CpuLoad | Metric::GpuLoad | Metric::RamLoad | Metric::VramLoad => {
            format!("{value}%")
        }
    }
}

/// Height of one upward bar. `bottom` is the last row inside the well.
fn bar_from_bottom(value: u64, scale: u64, bottom: i32, plot_h: i32) -> i32 {
    if scale == 0 || plot_h <= 0 || value == 0 {
        return 0;
    }
    let v = value.min(scale);
    let h = ((v as f64 / scale as f64) * plot_h as f64).round() as i32;
    h.clamp(0, plot_h).min(bottom)
}

struct GfInfo {
    host: HostApi,
    style: DockappStyle,
    metric: Metric,
    preferred_iface: Option<String>,
    selected_idx: usize,
    ifaces: Vec<NetSample>,
    prev_rx: u64,
    prev_tx: u64,
    prev_cpu_total: u64,
    prev_cpu_idle: u64,
    hist: [u64; HISTORY_LEN],
    has_prev: bool,
    live: bool,
    led_on: bool,
    in_flight: bool,
}

impl GfInfo {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let metric = self.metric;
        let ok = self.host.submit_boxed_task::<(), _>(1, move |emit| {
            emit(&read_metric(metric));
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

    fn push_hist(&mut self, value: u64) {
        self.hist.rotate_left(1);
        self.hist[HISTORY_LEN - 1] = value;
        self.live = true;
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let bg = self.style.bg_color;
        let fg = self.style.font_color;
        let panel_bg = DockappRgba::rgb(0x10, 0x16, 0x1d);
        let series = DockappRgba::rgb(0x63, 0xe6, 0x8d);

        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let pad = 3;
        let head_h = 12.min((hi / 4).max(9));
        let foot_h = 12.min((hi / 4).max(9));
        let graph_y = pad + head_h + 1;
        let graph_h = (hi - graph_y - foot_h - pad).max(10);
        let graph_w = (wi - pad * 2).max(10);

        let led_col = if self.led_on {
            series
        } else {
            DockappRgba::rgb(0xd9, 0x53, 0x4f)
        };
        c.fill_circle((wi - pad - 4) as f32, (pad + head_h / 2) as f32, 3.0, led_col);

        c.fill_rect(pad, graph_y, graph_w, graph_h, panel_bg);
        c.draw_bevel_inset(
            pad,
            graph_y,
            graph_w,
            graph_h,
            bg.lighten(32),
            DockappRgba::rgb(0x04, 0x04, 0x04),
        );

        let scale = self
            .metric
            .fixed_scale()
            .unwrap_or_else(|| self.hist.iter().copied().max().unwrap_or(1).max(1024));
        let bar_area_w = (graph_w - 2).max(1);
        let plot_h = (graph_h - 2).max(2);
        let bottom = graph_y + graph_h - 2;
        for x in 0..bar_area_w {
            let idx = (x as usize * HISTORY_LEN) / bar_area_w as usize;
            let value = self.hist[idx.min(HISTORY_LEN - 1)];
            let bh = bar_from_bottom(value, scale, bottom, plot_h);
            if bh > 0 {
                c.fill_rect(pad + 1 + x, bottom - bh + 1, 1, bh, series);
            }
        }
        drop(c);

        let px = (self.style.font_size * 0.72).clamp(6.0, 12.0);
        let header = if self.metric == Metric::NetLoad {
            match self.current() {
                Some(s) if s.name.len() > 6 => s.name[..6].to_string(),
                Some(s) => s.name.clone(),
                None => "N/A".to_string(),
            }
        } else {
            self.metric.header().to_string()
        };
        self.host.draw_text_str(
            buf,
            w,
            h,
            &header,
            pad as f32,
            pad as f32,
            (wi - pad * 2 - 9) as f32,
            head_h as f32,
            px,
            fg,
            DOCKAPP_JUSTIFY_LEFT,
        );
        let foot = if self.live {
            format_value(self.metric, self.hist[HISTORY_LEN - 1])
        } else {
            "N/A".to_string()
        };
        self.host.draw_text_str(
            buf,
            w,
            h,
            &foot,
            pad as f32,
            (hi - foot_h - 1) as f32,
            graph_w as f32,
            foot_h as f32,
            (px * 0.92).max(6.0),
            series,
            DOCKAPP_JUSTIFY_CENTER,
        );
    }
}

fn read_metric(metric: Metric) -> Vec<u8> {
    match metric {
        Metric::NetLoad => encode_samples(&read_net_samples()),
        Metric::CpuLoad => {
            match fs::read_to_string("/proc/stat").ok().as_deref().and_then(parse_cpu_jiffies) {
                Some((total, idle)) => format!("C{total}\t{idle}\n").into_bytes(),
                None => b"C0\t0\n".to_vec(),
            }
        }
        Metric::CpuTemp => encode_instant(cpu_temp_c()),
        Metric::RamLoad => encode_instant(
            fs::read_to_string("/proc/meminfo").ok().as_deref().and_then(ram_used_percent),
        ),
        Metric::GpuTemp => encode_instant(gpu_reading().temp_c),
        Metric::GpuLoad => encode_instant(gpu_reading().busy),
        Metric::VramLoad => encode_instant(gpu_reading().vram_pct),
    }
}

fn encode_instant(value: Option<u64>) -> Vec<u8> {
    match value {
        Some(v) => format!("I{v}\n").into_bytes(),
        None => b"I\n".to_vec(),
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
    let metric =
        unsafe { find_param(params, "metric") }.map(parse_metric).unwrap_or(Metric::NetLoad);
    let mut inst = Box::new(GfInfo {
        host,
        style,
        metric,
        preferred_iface,
        selected_idx: 0,
        ifaces: Vec::new(),
        prev_rx: 0,
        prev_tx: 0,
        prev_cpu_total: 0,
        prev_cpu_idle: 0,
        hist: [0; HISTORY_LEN],
        has_prev: false,
        live: false,
        led_on: false,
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
    apply_sample(inst, bytes);
    true
}

fn apply_sample(inst: &mut GfInfo, bytes: &[u8]) {
    match bytes.first().copied() {
        Some(b'N') => apply_net(inst, bytes),
        Some(b'C') => apply_cpu(inst, bytes),
        Some(b'I') => apply_instant(inst, bytes),
        _ => {
            inst.led_on = false;
        }
    }
}

fn apply_net(inst: &mut GfInfo, bytes: &[u8]) {
    let next = decode_samples(bytes);
    if !next.is_empty() && inst.ifaces.is_empty() && inst.preferred_iface.is_none() {
        if let Some(pos) = next.iter().position(|s| s.name != "lo" && s.up) {
            inst.selected_idx = pos;
        }
    }
    inst.ifaces = next;
    let (rx, tx, up) = match inst.current() {
        Some(s) => (s.rx_bytes, s.tx_bytes, s.up),
        None => (0, 0, false),
    };
    inst.led_on = up;
    if inst.has_prev {
        let rate = rx.saturating_sub(inst.prev_rx).saturating_add(tx.saturating_sub(inst.prev_tx));
        inst.push_hist(rate);
    }
    inst.prev_rx = rx;
    inst.prev_tx = tx;
    inst.has_prev = true;
}

fn apply_cpu(inst: &mut GfInfo, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    let body = text.trim_start_matches('C').trim();
    let mut parts = body.split('\t');
    let (Some(total), Some(idle)) = (parts.next(), parts.next()) else {
        inst.led_on = false;
        return;
    };
    let Ok(total) = total.parse::<u64>() else {
        inst.led_on = false;
        return;
    };
    let Ok(idle) = idle.parse::<u64>() else {
        inst.led_on = false;
        return;
    };
    if total == 0 && idle == 0 {
        inst.led_on = false;
        return;
    }
    if inst.has_prev {
        inst.push_hist(cpu_load_percent(inst.prev_cpu_total, inst.prev_cpu_idle, total, idle));
        inst.led_on = true;
    }
    inst.prev_cpu_total = total;
    inst.prev_cpu_idle = idle;
    inst.has_prev = true;
}

fn apply_instant(inst: &mut GfInfo, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    let body = text.trim_start_matches('I').trim();
    if body.is_empty() {
        inst.led_on = false;
        return;
    }
    let Ok(value) = body.parse::<u64>() else {
        inst.led_on = false;
        return;
    };
    inst.push_hist(value);
    inst.led_on = true;
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    if event.kind == DOCKAPP_POINTER_CLICK && event.button == DOCKAPP_BUTTON_LEFT {
        let inst = unsafe { &mut *(instance as *mut GfInfo) };
        if inst.metric == Metric::NetLoad && !inst.ifaces.is_empty() {
            inst.preferred_iface = None;
            inst.selected_idx = (inst.selected_idx + 1) % inst.ifaces.len();
            inst.has_prev = false;
            inst.hist = [0; HISTORY_LEN];
            inst.live = false;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_names_map_to_one_series() {
        assert_eq!(parse_metric("net-load"), Metric::NetLoad);
        assert_eq!(parse_metric("CPU_TEMP"), Metric::CpuTemp);
        assert_eq!(parse_metric("gpu-temp"), Metric::GpuTemp);
        assert_eq!(parse_metric("cpu"), Metric::CpuLoad);
        assert_eq!(parse_metric("gpu-load"), Metric::GpuLoad);
        assert_eq!(parse_metric("ram"), Metric::RamLoad);
        assert_eq!(parse_metric("vram-load"), Metric::VramLoad);
        assert_eq!(parse_metric("nope"), Metric::NetLoad);
    }

    #[test]
    fn bars_rise_from_the_bottom_and_do_not_cross_it() {
        assert_eq!(bar_from_bottom(50, 100, 40, 20), 10);
        assert_eq!(bar_from_bottom(100, 100, 40, 20), 20);
        assert_eq!(bar_from_bottom(0, 100, 40, 20), 0);
        assert_eq!(bar_from_bottom(500, 100, 40, 20), 20);
    }

    #[test]
    fn cpu_and_ram_parsers() {
        let stat = "cpu  100 0 50 750 100 0 0 0\ncpu0 10 0 5 80 5 0 0 0\n";
        assert_eq!(parse_cpu_jiffies(stat), Some((1000, 850)));
        assert_eq!(cpu_load_percent(0, 0, 1000, 850), 15);
        let mem = "MemTotal:       1000 kB\nMemFree:         100 kB\nMemAvailable:    400 kB\n";
        assert_eq!(ram_used_percent(mem), Some(60));
    }

    #[test]
    fn net_payload_still_decodes() {
        let samples = decode_samples(b"Neth0\t1\t10\t4\n");
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].name, "eth0");
        assert!(samples[0].up);
        assert_eq!(samples[0].rx_bytes, 10);
        assert_eq!(samples[0].tx_bytes, 4);
    }
}
