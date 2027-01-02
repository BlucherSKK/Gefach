// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gfinfo` — one scrolling meter, in the `wmifinfo` tile.
//!
//! `metric` is one of `net-load` (default), `cpu-temp`, `gpu-temp`, `cpu-load`,
//! `gpu-load`, `ram-load`, `vram-load`. The same names are accepted in
//! `interface`. Temperatures and loads rise from the bottom of the well.
//! `unit` is `c` (default) or `f`. `net-load` draws receive upward and transmit
//! downward from a center line; a click still cycles interfaces.

use gefach_dockapp_abi::pzdc::PzdcState;
use std::ffi::c_void;
use std::fs;
use std::path::Path;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::i18n;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_BUTTON_RIGHT, DOCKAPP_JUSTIFY_CENTER, DOCKAPP_JUSTIFY_LEFT,
    DOCKAPP_JUSTIFY_RIGHT, DOCKAPP_POINTER_CLICK, DOCKAPP_POINTER_SCROLL, DockappDescriptor,
    DockappParam, DockappPointerEvent, DockappRgba, DockappStyle, GEFACH_DOCKAPP_ABI_VERSION,
    HostApi, find_param,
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
    const ALL: [Self; 7] = [
        Self::NetLoad,
        Self::CpuTemp,
        Self::GpuTemp,
        Self::CpuLoad,
        Self::GpuLoad,
        Self::RamLoad,
        Self::VramLoad,
    ];

    fn index(self) -> usize {
        match self {
            Self::NetLoad => 0,
            Self::CpuTemp => 1,
            Self::GpuTemp => 2,
            Self::CpuLoad => 3,
            Self::GpuLoad => 4,
            Self::RamLoad => 5,
            Self::VramLoad => 6,
        }
    }

    fn from_index(idx: u8) -> Option<Self> {
        Self::ALL.get(idx as usize).copied()
    }

    fn label(self, lang: &str) -> &'static str {
        let phrases = i18n::phrases(lang);
        match self {
            Metric::NetLoad => "",
            Metric::CpuTemp => phrases.cpu_temp,
            Metric::GpuTemp => phrases.gpu_temp,
            Metric::CpuLoad => phrases.cpu_load,
            Metric::GpuLoad => phrases.gpu_load,
            Metric::RamLoad => phrases.ram_load,
            Metric::VramLoad => phrases.vram_load,
        }
    }

    fn is_temp(self) -> bool {
        matches!(self, Metric::CpuTemp | Metric::GpuTemp)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TempUnit {
    Celsius,
    Fahrenheit,
}

fn parse_metric(raw: &str) -> Option<Metric> {
    let key = raw.trim().to_ascii_lowercase().replace('_', "-");
    match key.as_str() {
        "net-load" | "net" | "network" | "if" | "iface" => Some(Metric::NetLoad),
        "cpu-temp" | "cputemp" => Some(Metric::CpuTemp),
        "gpu-temp" | "gputemp" => Some(Metric::GpuTemp),
        "cpu-load" | "cpul" | "cpu" => Some(Metric::CpuLoad),
        "gpu-load" | "gpul" | "gpu" => Some(Metric::GpuLoad),
        "ram-load" | "ram" | "mem" | "memory" => Some(Metric::RamLoad),
        "vram-load" | "vram" => Some(Metric::VramLoad),
        _ => None,
    }
}

fn is_sandwich_keyword(raw: &str) -> bool {
    let key = raw.trim().to_ascii_lowercase().replace('_', "-");
    matches!(
        key.as_str(),
        "sandwich" | "stack" | "stacked" | "cycle" | "carousel" | "pager" | "all"
    )
}

fn is_truthy(raw: &str) -> bool {
    matches!(raw.trim().to_ascii_lowercase().as_str(), "yes" | "true" | "1" | "on")
}

fn push_unique_metric(out: &mut Vec<Metric>, metric: Metric) {
    if !out.contains(&metric) {
        out.push(metric);
    }
}

fn parse_metric_tokens(raw: &str, out: &mut Vec<Metric>, explicit_sandwich: &mut bool) -> bool {
    let mut matched_any = false;
    for tok in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        if is_sandwich_keyword(tok) {
            *explicit_sandwich = true;
            matched_any = true;
        } else if let Some(m) = parse_metric(tok) {
            push_unique_metric(out, m);
            matched_any = true;
        }
    }
    matched_any
}

/// Resolve single-metric or sandwich (stacked cycler) configuration from module params.
fn resolve_config(params: &[DockappParam]) -> (Vec<Metric>, bool, Option<String>) {
    let mut explicit_sandwich = false;
    let mut saw_metric_param = false;
    let mut listed: Vec<Metric> = Vec::new();
    let mut iface_raw: Option<&str> = None;

    for p in params {
        let key = unsafe { p.key() };
        let val = unsafe { p.val() }.trim();
        if key.eq_ignore_ascii_case("mode")
            || key.eq_ignore_ascii_case("layout")
            || key.eq_ignore_ascii_case("display")
        {
            if is_sandwich_keyword(val) {
                explicit_sandwich = true;
            }
        } else if key.eq_ignore_ascii_case("sandwich")
            || key.eq_ignore_ascii_case("stack")
            || key.eq_ignore_ascii_case("stacked")
        {
            if is_truthy(val) {
                explicit_sandwich = true;
            }
        } else if key.eq_ignore_ascii_case("metric") || key.eq_ignore_ascii_case("metrics") {
            saw_metric_param = true;
            parse_metric_tokens(val, &mut listed, &mut explicit_sandwich);
        } else if key.eq_ignore_ascii_case("interface") || key.eq_ignore_ascii_case("iface") {
            if !val.is_empty() {
                iface_raw = Some(val);
            }
        }
    }

    let mut preferred_iface: Option<String> = None;
    if let Some(iface) = iface_raw {
        if !saw_metric_param && listed.is_empty() {
            let mut iface_metrics = Vec::new();
            let mut iface_sandwich = false;
            if parse_metric_tokens(iface, &mut iface_metrics, &mut iface_sandwich) {
                explicit_sandwich |= iface_sandwich;
                for m in iface_metrics {
                    push_unique_metric(&mut listed, m);
                }
            } else {
                preferred_iface = Some(iface.to_string());
            }
        } else if parse_metric(iface).is_none() && !is_sandwich_keyword(iface) {
            preferred_iface = Some(iface.to_string());
        }
    }

    let (metrics, sandwich) = if listed.len() > 1 {
        (listed, true)
    } else if explicit_sandwich && listed.len() == 1 {
        let first = listed[0];
        let start = first.index();
        let mut rotated = Vec::with_capacity(Metric::ALL.len());
        for offset in 0..Metric::ALL.len() {
            rotated.push(Metric::ALL[(start + offset) % Metric::ALL.len()]);
        }
        (rotated, true)
    } else if explicit_sandwich {
        (Metric::ALL.to_vec(), true)
    } else if listed.len() == 1 {
        (listed, false)
    } else {
        (vec![Metric::NetLoad], false)
    };

    (metrics, sandwich, preferred_iface)
}

/// `metric` wins. A metric name in `interface` selects that meter; anything else is a NIC name.
#[cfg_attr(not(test), allow(dead_code))]
fn resolve_selection(
    metric_raw: Option<&str>,
    iface_raw: Option<&str>,
) -> (Metric, Option<String>) {
    let iface_raw = iface_raw.map(str::trim).filter(|s| !s.is_empty());
    let metric = match metric_raw {
        Some(raw) => parse_metric(raw).unwrap_or(Metric::NetLoad),
        None => iface_raw.and_then(parse_metric).unwrap_or(Metric::NetLoad),
    };
    let preferred = if metric == Metric::NetLoad {
        iface_raw.filter(|name| parse_metric(name).is_none()).map(str::to_string)
    } else {
        None
    };
    (metric, preferred)
}

fn parse_temp_unit(raw: &str) -> TempUnit {
    let key = raw.trim().to_ascii_lowercase().replace('_', "-");
    match key.as_str() {
        "f" | "fahrenheit" | "farenheit" | "°f" | "degf" => TempUnit::Fahrenheit,
        _ => TempUnit::Celsius,
    }
}

fn celsius_to_fahrenheit(celsius: u64) -> u64 {
    celsius.saturating_mul(9) / 5 + 32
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

fn format_value(metric: Metric, celsius_or_raw: u64, unit: TempUnit) -> String {
    match metric {
        Metric::NetLoad => format_rate(celsius_or_raw),
        Metric::CpuTemp | Metric::GpuTemp => match unit {
            TempUnit::Celsius => format!("{celsius_or_raw}°C"),
            TempUnit::Fahrenheit => format!("{}°F", celsius_to_fahrenheit(celsius_or_raw)),
        },
        Metric::CpuLoad | Metric::GpuLoad | Metric::RamLoad | Metric::VramLoad => {
            format!("{celsius_or_raw}%")
        }
    }
}

/// Bar value and its full-scale mark. History for a temperature stays in Celsius.
fn plot_sample(metric: Metric, raw: u64, unit: TempUnit) -> (u64, u64) {
    if metric.is_temp() && unit == TempUnit::Fahrenheit {
        (celsius_to_fahrenheit(raw), 212)
    } else if metric.is_temp() {
        (raw, 100)
    } else {
        (raw, 100)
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

/// Height of one half of the `net-load` chart. `half_h` is the room on one side of the midline.
fn bar_from_center(value: u64, scale: u64, half_h: i32) -> i32 {
    if scale == 0 || half_h <= 0 || value == 0 {
        return 0;
    }
    let v = value.min(scale);
    let h = ((v as f64 / scale as f64) * half_h as f64).round() as i32;
    h.clamp(0, half_h)
}

#[derive(Clone, Copy)]
struct MetricSeries {
    hist: [u64; HISTORY_LEN],
    rx_hist: [u64; HISTORY_LEN],
    tx_hist: [u64; HISTORY_LEN],
    has_prev: bool,
    live: bool,
    led_on: bool,
}

impl Default for MetricSeries {
    fn default() -> Self {
        Self {
            hist: [0; HISTORY_LEN],
            rx_hist: [0; HISTORY_LEN],
            tx_hist: [0; HISTORY_LEN],
            has_prev: false,
            live: false,
            led_on: false,
        }
    }
}

struct GfInfo {
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    lang: &'static str,
    metric: Metric,
    metrics: Vec<Metric>,
    metric_idx: usize,
    sandwich: bool,
    temp_unit: TempUnit,
    preferred_iface: Option<String>,
    selected_idx: usize,
    ifaces: Vec<NetSample>,
    prev_rx: u64,
    prev_tx: u64,
    prev_cpu_total: u64,
    prev_cpu_idle: u64,
    series: [MetricSeries; 7],
    in_flight: bool,
}

impl GfInfo {
    fn submit_poll(&mut self) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        if self.sandwich {
            let metrics = self.metrics.clone();
            let ok = self.host.submit_boxed_task::<(), _>(1, move |emit| {
                emit(&read_metrics_batch(&metrics));
            });
            if !ok {
                self.in_flight = false;
            }
        } else {
            let metric = self.metric;
            let ok = self.host.submit_boxed_task::<(), _>(1, move |emit| {
                emit(&read_metric(metric));
            });
            if !ok {
                self.in_flight = false;
            }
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

    fn push_hist_for(&mut self, metric: Metric, value: u64) {
        let s = &mut self.series[metric.index()];
        s.hist.rotate_left(1);
        s.hist[HISTORY_LEN - 1] = value;
        s.live = true;
    }

    fn active_series(&self) -> &MetricSeries {
        &self.series[self.metric.index()]
    }

    fn step_metric(&mut self, forward: bool) {
        let len = self.metrics.len();
        if len <= 1 {
            return;
        }
        self.metric_idx = if forward {
            (self.metric_idx + 1) % len
        } else {
            (self.metric_idx + len - 1) % len
        };
        self.metric = self.metrics[self.metric_idx];
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let bg = self.style.bg_color;
        let fg = self.style.font_color;
        let panel_bg = DockappRgba::rgb(0x10, 0x16, 0x1d);
        let series_col = DockappRgba::rgb(0x63, 0xe6, 0x8d);
        let active = self.active_series();

        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let pad = 3;
        let head_h = 12.min((hi / 4).max(9));
        let foot_h = 12.min((hi / 4).max(9));
        let graph_y = pad + head_h + 1;
        let graph_h = (hi - graph_y - foot_h - pad).max(10);
        let graph_w = (wi - pad * 2).max(10);

        let led_col = if active.led_on {
            series_col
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

        let bar_area_w = (graph_w - 2).max(1);
        if self.metric == Metric::NetLoad {
            let rx_col = series_col;
            let tx_col = DockappRgba::rgb(0xf0, 0xb3, 0x57);
            let max_rate = active
                .rx_hist
                .iter()
                .chain(active.tx_hist.iter())
                .copied()
                .max()
                .unwrap_or(1)
                .max(1024);
            let mid_y = graph_y + graph_h / 2;
            c.fill_rect(pad + 1, mid_y, bar_area_w, 1, DockappRgba::rgb(0x2b, 0x33, 0x3d));
            let half_h = (graph_h / 2 - 2).max(2);
            for x in 0..bar_area_w {
                let idx = (x as usize * HISTORY_LEN) / bar_area_w as usize;
                let rx_v = active.rx_hist[idx.min(HISTORY_LEN - 1)];
                let tx_v = active.tx_hist[idx.min(HISTORY_LEN - 1)];
                let rh = bar_from_center(rx_v, max_rate, half_h);
                let th = bar_from_center(tx_v, max_rate, half_h);
                if rh > 0 {
                    c.fill_rect(pad + 1 + x, mid_y - rh, 1, rh, rx_col);
                }
                if th > 0 {
                    c.fill_rect(pad + 1 + x, mid_y + 1, 1, th, tx_col);
                }
            }
        } else {
            let plot_h = (graph_h - 2).max(2);
            let bottom = graph_y + graph_h - 2;
            for x in 0..bar_area_w {
                let idx = (x as usize * HISTORY_LEN) / bar_area_w as usize;
                let (value, scale) =
                    plot_sample(self.metric, active.hist[idx.min(HISTORY_LEN - 1)], self.temp_unit);
                let bh = bar_from_bottom(value, scale, bottom, plot_h);
                if bh > 0 {
                    c.fill_rect(pad + 1 + x, bottom - bh + 1, 1, bh, series_col);
                }
            }
        }
        drop(c);

        let px = (self.style.font_size * 0.72).clamp(6.0, 12.0);
        let header = if self.metric == Metric::NetLoad {
            match self.current() {
                Some(s) if s.name.len() > 6 => s.name[..6].to_string(),
                Some(s) => s.name.clone(),
                None => i18n::phrases(self.lang).na.to_string(),
            }
        } else {
            self.metric.label(self.lang).to_string()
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
        let foot_y = (hi - foot_h - 1) as f32;
        let foot_px = (px * 0.92).max(6.0);
        if self.metric == Metric::NetLoad && active.live {
            let rx_col = series_col;
            let tx_col = DockappRgba::rgb(0xf0, 0xb3, 0x57);
            self.host.draw_text_str(
                buf,
                w,
                h,
                &format_rate(active.rx_hist[HISTORY_LEN - 1]),
                pad as f32,
                foot_y,
                (graph_w / 2) as f32,
                foot_h as f32,
                foot_px,
                rx_col,
                DOCKAPP_JUSTIFY_LEFT,
            );
            self.host.draw_text_str(
                buf,
                w,
                h,
                &format_rate(active.tx_hist[HISTORY_LEN - 1]),
                (pad + graph_w / 2) as f32,
                foot_y,
                (graph_w / 2) as f32,
                foot_h as f32,
                foot_px,
                tx_col,
                DOCKAPP_JUSTIFY_RIGHT,
            );
        } else {
            let foot = if active.live {
                format_value(self.metric, active.hist[HISTORY_LEN - 1], self.temp_unit)
            } else {
                i18n::phrases(self.lang).na.to_string()
            };
            self.host.draw_text_str(
                buf,
                w,
                h,
                &foot,
                pad as f32,
                foot_y,
                graph_w as f32,
                foot_h as f32,
                foot_px,
                series_col,
                DOCKAPP_JUSTIFY_CENTER,
            );
        }
    }
}

fn read_metric_with_gpu(metric: Metric, gpu: Option<&GpuReading>) -> Vec<u8> {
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
        Metric::GpuTemp => encode_instant(gpu.and_then(|g| g.temp_c)),
        Metric::GpuLoad => encode_instant(gpu.and_then(|g| g.busy)),
        Metric::VramLoad => encode_instant(gpu.and_then(|g| g.vram_pct)),
    }
}

fn read_metric(metric: Metric) -> Vec<u8> {
    let gpu =
        matches!(metric, Metric::GpuTemp | Metric::GpuLoad | Metric::VramLoad).then(gpu_reading);
    read_metric_with_gpu(metric, gpu.as_ref())
}

fn read_metrics_batch(metrics: &[Metric]) -> Vec<u8> {
    let need_gpu =
        metrics.iter().any(|m| matches!(m, Metric::GpuTemp | Metric::GpuLoad | Metric::VramLoad));
    let gpu = need_gpu.then(gpu_reading);
    let mut out = Vec::with_capacity(1 + metrics.len() * 24);
    out.push(b'B');
    for &m in metrics {
        let payload = read_metric_with_gpu(m, gpu.as_ref());
        out.push(m.index() as u8);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
    }
    out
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
    let (metrics, sandwich, preferred_iface) = resolve_config(params);
    let metric = metrics[0];
    let temp_unit = unsafe { find_param(params, "unit") }
        .or_else(|| unsafe { find_param(params, "temp-unit") })
        .map(parse_temp_unit)
        .unwrap_or(TempUnit::Celsius);
    let lang = unsafe { i18n::lang_from_params(params) };
    let mut inst = Box::new(GfInfo {
        pzdc: PzdcState::new(),
        host,
        style,
        lang,
        metric,
        metrics,
        metric_idx: 0,
        sandwich,
        temp_unit,
        preferred_iface,
        selected_idx: 0,
        ifaces: Vec::new(),
        prev_rx: 0,
        prev_tx: 0,
        prev_cpu_total: 0,
        prev_cpu_idle: 0,
        series: [MetricSeries::default(); 7],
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
    if bytes.first().copied() == Some(b'B') {
        let mut cursor = &bytes[1..];
        while cursor.len() >= 5 {
            let metric_id = cursor[0];
            let len = u32::from_le_bytes([cursor[1], cursor[2], cursor[3], cursor[4]]) as usize;
            cursor = &cursor[5..];
            if cursor.len() < len {
                break;
            }
            let payload = &cursor[..len];
            cursor = &cursor[len..];
            if let Some(m) = Metric::from_index(metric_id) {
                apply_metric_sample(inst, m, payload);
            }
        }
        return;
    }
    apply_metric_sample(inst, inst.metric, bytes);
}

fn apply_metric_sample(inst: &mut GfInfo, metric: Metric, bytes: &[u8]) {
    match bytes.first().copied() {
        Some(b'N') => apply_net(inst, bytes),
        Some(b'C') => apply_cpu(inst, bytes),
        Some(b'I') => apply_instant(inst, metric, bytes),
        _ => {
            inst.series[metric.index()].led_on = false;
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
    let s = &mut inst.series[Metric::NetLoad.index()];
    s.led_on = up;
    if s.has_prev {
        s.rx_hist.rotate_left(1);
        s.tx_hist.rotate_left(1);
        s.rx_hist[HISTORY_LEN - 1] = rx.saturating_sub(inst.prev_rx);
        s.tx_hist[HISTORY_LEN - 1] = tx.saturating_sub(inst.prev_tx);
        s.live = true;
    }
    inst.prev_rx = rx;
    inst.prev_tx = tx;
    s.has_prev = true;
}

fn apply_cpu(inst: &mut GfInfo, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    let body = text.trim_start_matches('C').trim();
    let mut parts = body.split('\t');
    let (Some(total), Some(idle)) = (parts.next(), parts.next()) else {
        inst.series[Metric::CpuLoad.index()].led_on = false;
        return;
    };
    let Ok(total) = total.parse::<u64>() else {
        inst.series[Metric::CpuLoad.index()].led_on = false;
        return;
    };
    let Ok(idle) = idle.parse::<u64>() else {
        inst.series[Metric::CpuLoad.index()].led_on = false;
        return;
    };
    if total == 0 && idle == 0 {
        inst.series[Metric::CpuLoad.index()].led_on = false;
        return;
    }
    let had_prev = inst.series[Metric::CpuLoad.index()].has_prev;
    if had_prev {
        let pct = cpu_load_percent(inst.prev_cpu_total, inst.prev_cpu_idle, total, idle);
        inst.push_hist_for(Metric::CpuLoad, pct);
        inst.series[Metric::CpuLoad.index()].led_on = true;
    }
    inst.prev_cpu_total = total;
    inst.prev_cpu_idle = idle;
    inst.series[Metric::CpuLoad.index()].has_prev = true;
}

fn apply_instant(inst: &mut GfInfo, metric: Metric, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    let body = text.trim_start_matches('I').trim();
    if body.is_empty() {
        inst.series[metric.index()].led_on = false;
        return;
    }
    let Ok(value) = body.parse::<u64>() else {
        inst.series[metric.index()].led_on = false;
        return;
    };
    inst.push_hist_for(metric, value);
    inst.series[metric.index()].led_on = true;
}

fn cycle_net_iface(inst: &mut GfInfo) -> bool {
    if inst.ifaces.is_empty() {
        return false;
    }
    inst.preferred_iface = None;
    inst.selected_idx = (inst.selected_idx + 1) % inst.ifaces.len();
    inst.series[Metric::NetLoad.index()] = MetricSeries::default();
    true
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfInfo) };
    if inst.sandwich && inst.metrics.len() > 1 {
        match event.kind {
            DOCKAPP_POINTER_CLICK => match event.button {
                DOCKAPP_BUTTON_RIGHT => {
                    inst.step_metric(true);
                    return true;
                }
                DOCKAPP_BUTTON_LEFT => {
                    inst.step_metric(false);
                    return true;
                }
                _ => {}
            },
            DOCKAPP_POINTER_SCROLL if inst.metric == Metric::NetLoad => {
                return cycle_net_iface(inst);
            }
            _ => {}
        }
        return false;
    }
    if event.kind == DOCKAPP_POINTER_CLICK
        && event.button == DOCKAPP_BUTTON_LEFT
        && inst.metric == Metric::NetLoad
    {
        return cycle_net_iface(inst);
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
    let inst = unsafe { &mut *(instance as *mut GfInfo) };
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
    tick_interval_ms: 1000,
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
    fn metric_names_map_to_one_series() {
        assert_eq!(parse_metric("net-load"), Some(Metric::NetLoad));
        assert_eq!(parse_metric("CPU_TEMP"), Some(Metric::CpuTemp));
        assert_eq!(parse_metric("gpu-temp"), Some(Metric::GpuTemp));
        assert_eq!(parse_metric("cpu"), Some(Metric::CpuLoad));
        assert_eq!(parse_metric("gpu-load"), Some(Metric::GpuLoad));
        assert_eq!(parse_metric("ram"), Some(Metric::RamLoad));
        assert_eq!(parse_metric("vram-load"), Some(Metric::VramLoad));
        assert_eq!(parse_metric("nope"), None);
        assert_eq!(parse_metric("lo"), None);
    }

    #[test]
    fn interface_names_a_temperature_and_unit_picks_the_scale() {
        assert_eq!(resolve_selection(None, Some("gpu-temp")), (Metric::GpuTemp, None));
        assert_eq!(resolve_selection(None, Some("cpu-temp")), (Metric::CpuTemp, None));
        assert_eq!(resolve_selection(Some("cpu-temp"), Some("lo")), (Metric::CpuTemp, None));
        assert_eq!(resolve_selection(None, Some("lo")), (Metric::NetLoad, Some("lo".to_string())));
        assert_eq!(parse_temp_unit("f"), TempUnit::Fahrenheit);
        assert_eq!(parse_temp_unit("celsius"), TempUnit::Celsius);
        assert_eq!(format_value(Metric::CpuTemp, 46, TempUnit::Celsius), "46°C");
        assert_eq!(format_value(Metric::GpuTemp, 0, TempUnit::Fahrenheit), "32°F");
        assert_eq!(format_value(Metric::CpuTemp, 100, TempUnit::Fahrenheit), "212°F");
        assert_eq!(plot_sample(Metric::CpuTemp, 100, TempUnit::Fahrenheit), (212, 212));
        assert_eq!(Metric::CpuTemp.label("en"), "cpu-temp");
        assert_eq!(Metric::GpuTemp.label("en"), "gpu-temp");
        assert_eq!(Metric::CpuTemp.label("ru"), "цп°");
    }

    #[test]
    fn bars_rise_from_the_bottom_and_do_not_cross_it() {
        assert_eq!(bar_from_bottom(50, 100, 40, 20), 10);
        assert_eq!(bar_from_bottom(100, 100, 40, 20), 20);
        assert_eq!(bar_from_bottom(0, 100, 40, 20), 0);
        assert_eq!(bar_from_bottom(500, 100, 40, 20), 20);
    }

    #[test]
    fn net_bars_leave_the_center_and_stay_inside_one_half() {
        assert_eq!(bar_from_center(50, 100, 10), 5);
        assert_eq!(bar_from_center(100, 100, 10), 10);
        assert_eq!(bar_from_center(0, 100, 10), 0);
        assert_eq!(bar_from_center(500, 100, 10), 10);
    }

    fn silent_host() -> HostApi {
        extern "C" fn submit(
            _host_ctx: *mut std::ffi::c_void,
            _task_id: u64,
            _task_data: *mut std::ffi::c_void,
            _run: gefach_dockapp_abi::WorkerTaskFn,
            _drop_data: gefach_dockapp_abi::WorkerDropFn,
        ) -> bool {
            false
        }
        extern "C" fn draw_text(
            _host_ctx: *mut std::ffi::c_void,
            _rgba_buf: *mut u8,
            _buf_w: u32,
            _buf_h: u32,
            _text_ptr: *const u8,
            _text_len: usize,
            _x: f32,
            _y: f32,
            _max_w: f32,
            _height: f32,
            _px_size: f32,
            _color: DockappRgba,
            _justify: u32,
        ) {
        }
        extern "C" fn lookup_icon(
            _host_ctx: *mut std::ffi::c_void,
            _name_ptr: *const u8,
            _name_len: usize,
            _size: u32,
            _out_rgba: *mut u8,
        ) -> bool {
            false
        }
        extern "C" fn request_redraw(_host_ctx: *mut std::ffi::c_void) {}
        HostApi {
            host_ctx: std::ptr::null_mut(),
            submit_task: submit,
            draw_text,
            lookup_icon,
            request_redraw,
        }
    }

    fn blank_info(metric: Metric) -> GfInfo {
        GfInfo {
            pzdc: PzdcState::new(),
            host: silent_host(),
            style: DockappStyle::default(),
            lang: "en",
            metric,
            metrics: vec![metric],
            metric_idx: 0,
            sandwich: false,
            temp_unit: TempUnit::Celsius,
            preferred_iface: None,
            selected_idx: 0,
            ifaces: Vec::new(),
            prev_rx: 0,
            prev_tx: 0,
            prev_cpu_total: 0,
            prev_cpu_idle: 0,
            series: [MetricSeries::default(); 7],
            in_flight: false,
        }
    }

    fn count_color(buf: &[u8], w: u32, y0: i32, y1: i32, rgb: (u8, u8, u8)) -> usize {
        let mut n = 0;
        for y in y0..y1 {
            for x in 0..w as i32 {
                let i = ((y as u32 * w + x as u32) * 4) as usize;
                if buf[i] == rgb.0 && buf[i + 1] == rgb.1 && buf[i + 2] == rgb.2 {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn net_load_splits_receive_up_and_transmit_down() {
        let mut inst = blank_info(Metric::NetLoad);
        apply_sample(&mut inst, b"Neth0\t1\t100\t40\n");
        assert!(!inst.active_series().live);
        apply_sample(&mut inst, b"Neth0\t1\t1124\t1064\n");
        assert!(inst.active_series().live);
        assert_eq!(inst.active_series().rx_hist[HISTORY_LEN - 1], 1024);
        assert_eq!(inst.active_series().tx_hist[HISTORY_LEN - 1], 1024);
        assert_eq!(inst.active_series().hist[HISTORY_LEN - 1], 0);

        let mut buf = vec![0u8; 64 * 64 * 4];
        inst.render_into(&mut buf, 64, 64);
        let rx = (0x63, 0xe6, 0x8d);
        let tx = (0xf0, 0xb3, 0x57);
        // graph_y = 16, graph_h = 33, mid_y = 32 on a 64px tile.
        assert!(count_color(&buf, 64, 16, 32, rx) > 0);
        assert_eq!(count_color(&buf, 64, 16, 32, tx), 0);
        assert!(count_color(&buf, 64, 33, 49, tx) > 0);
        assert_eq!(count_color(&buf, 64, 33, 49, rx), 0);
    }

    #[test]
    fn other_metrics_still_rise_from_the_bottom() {
        let mut inst = blank_info(Metric::CpuLoad);
        inst.series[Metric::CpuLoad.index()].hist = [50; HISTORY_LEN];
        inst.series[Metric::CpuLoad.index()].live = true;
        let mut buf = vec![0u8; 64 * 64 * 4];
        inst.render_into(&mut buf, 64, 64);
        let series = (0x63, 0xe6, 0x8d);
        let tx = (0xf0, 0xb3, 0x57);
        assert_eq!(count_color(&buf, 64, 18, 30, series), 0);
        assert!(count_color(&buf, 64, 34, 48, series) > 0);
        assert_eq!(count_color(&buf, 64, 16, 49, tx), 0);
    }

    fn make_param(k: &str, v: &str) -> DockappParam {
        DockappParam {
            key_ptr: k.as_ptr(),
            key_len: k.len(),
            val_ptr: v.as_ptr(),
            val_len: v.len(),
        }
    }

    #[test]
    fn sandwich_config_parsing_and_rmb_lmb_cycling() {
        let p_mode = [make_param("mode", "sandwich")];
        let (m, sw, iface) = resolve_config(&p_mode);
        assert!(sw);
        assert_eq!(m, Metric::ALL.to_vec());
        assert_eq!(iface, None);

        let p_flag = [make_param("sandwich", "yes")];
        let (m, sw, _) = resolve_config(&p_flag);
        assert!(sw);
        assert_eq!(m.len(), 7);

        let p_all = [make_param("metric", "all")];
        let (m, sw, _) = resolve_config(&p_all);
        assert!(sw);
        assert_eq!(m, Metric::ALL.to_vec());

        let p_list = [make_param("metric", "cpu-load,ram-load,gpu-temp")];
        let (m, sw, _) = resolve_config(&p_list);
        assert!(sw);
        assert_eq!(m, vec![Metric::CpuLoad, Metric::RamLoad, Metric::GpuTemp]);

        let p_rot = [make_param("mode", "sandwich"), make_param("metric", "gpu-load")];
        let (m, sw, _) = resolve_config(&p_rot);
        assert!(sw);
        assert_eq!(m[0], Metric::GpuLoad);
        assert_eq!(m.len(), 7);

        let p_single = [make_param("metric", "cpu-temp")];
        let (m, sw, _) = resolve_config(&p_single);
        assert!(!sw);
        assert_eq!(m, vec![Metric::CpuTemp]);

        let p_iface = [make_param("interface", "eth0")];
        let (m, sw, iface) = resolve_config(&p_iface);
        assert!(!sw);
        assert_eq!(m, vec![Metric::NetLoad]);
        assert_eq!(iface.as_deref(), Some("eth0"));

        // Verify RMB cycles next and LMB cycles previous with wrap-around, keeping batch histories.
        let mut inst = blank_info(Metric::CpuLoad);
        inst.metrics = vec![Metric::CpuLoad, Metric::RamLoad, Metric::GpuTemp];
        inst.sandwich = true;

        let mut batch = vec![b'B'];
        let push_item = |buf: &mut Vec<u8>, m: Metric, payload: &[u8]| {
            buf.push(m.index() as u8);
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(payload);
        };
        push_item(&mut batch, Metric::RamLoad, b"I55\n");
        push_item(&mut batch, Metric::GpuTemp, b"I67\n");
        apply_sample(&mut inst, &batch);

        let click = |button: u32| DockappPointerEvent {
            kind: DOCKAPP_POINTER_CLICK,
            button,
            ..Default::default()
        };
        let ptr = (&mut inst as *mut GfInfo).cast();
        // Starts at CpuLoad (index 0). RMB -> RamLoad (1).
        assert!(on_pointer(ptr, click(DOCKAPP_BUTTON_RIGHT)));
        assert_eq!(inst.metric, Metric::RamLoad);
        assert_eq!(inst.active_series().hist[HISTORY_LEN - 1], 55);
        // RMB -> GpuTemp (2).
        assert!(on_pointer(ptr, click(DOCKAPP_BUTTON_RIGHT)));
        assert_eq!(inst.metric, Metric::GpuTemp);
        assert_eq!(inst.active_series().hist[HISTORY_LEN - 1], 67);
        // RMB wraps -> CpuLoad (0).
        assert!(on_pointer(ptr, click(DOCKAPP_BUTTON_RIGHT)));
        assert_eq!(inst.metric, Metric::CpuLoad);
        // LMB wraps back -> GpuTemp (2).
        assert!(on_pointer(ptr, click(DOCKAPP_BUTTON_LEFT)));
        assert_eq!(inst.metric, Metric::GpuTemp);
        assert!(inst.active_series().live);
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
