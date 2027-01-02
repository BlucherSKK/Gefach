// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! `gflayout` — keyboard layout indicator dockapp.
//!
//! Follows the compositor's layout IPC socket
//! (`GEFACH_LAYOUT_SOCKET`, `XDG_RUNTIME_DIR/gefach-layout.sock`, or the
//! `socket` parameter) the same way Waybar's keyboard layout module does.
//! Left-click asks for the next layout, right-click for the previous one.

use gefach_dockapp_abi::pzdc::PzdcState;
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use gefach_dockapp_abi::canvas::Canvas;
use gefach_dockapp_abi::{
    DOCKAPP_BUTTON_LEFT, DOCKAPP_BUTTON_RIGHT, DOCKAPP_JUSTIFY_CENTER, DOCKAPP_JUSTIFY_LEFT,
    DOCKAPP_POINTER_CLICK, DOCKAPP_POINTER_SCROLL, DockappDescriptor, DockappParam,
    DockappPointerEvent, DockappRgba, DockappStyle, GEFACH_DOCKAPP_ABI_VERSION, HostApi,
    find_param,
};

const MOD_NAME: &[u8] = b"gflayout";
const MOD_VERSION: &[u8] = match option_env!("GEFACH_VERSION") {
    Some(v) => v.as_bytes(),
    None => env!("CARGO_PKG_VERSION").as_bytes(),
};
const TICK_INTERVAL_MS: u32 = 100;
const READ_BUF_LIMIT: usize = 16 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LayoutSnapshot {
    code: String,
    short: String,
    capslock: bool,
    numlock: bool,
}

impl LayoutSnapshot {
    fn label(&self) -> String {
        let raw = if !self.short.trim().is_empty() {
            self.short.trim()
        } else if !self.code.trim().is_empty() {
            self.code.trim()
        } else {
            "--"
        };
        raw.chars().take(4).collect::<String>().to_uppercase()
    }
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let mut value = 0u16;
        for _ in 0..4 {
            let b = self.bump()?;
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return None,
            };
            value = (value << 4) | digit;
        }
        Some(value)
    }

    fn parse_string(&mut self) -> Option<String> {
        self.skip_ws();
        if self.bump()? != b'"' {
            return None;
        }
        let mut out = String::new();
        loop {
            let b = self.bump()?;
            match b {
                b'"' => return Some(out),
                b'\\' => {
                    let esc = self.bump()?;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&hi) {
                                let next_is_lo = self.peek() == Some(b'\\')
                                    && self.bytes.get(self.pos + 1) == Some(&b'u');
                                if next_is_lo {
                                    self.pos += 2;
                                    let lo = self.parse_hex4()?;
                                    let cp = 0x10000
                                        + (((hi - 0xD800) as u32) << 10)
                                        + (lo.saturating_sub(0xDC00) as u32);
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push(char::from_u32(hi as u32).unwrap_or('\u{FFFD}'));
                            }
                        }
                        _ => return None,
                    }
                }
                0x00..=0x1f => return None,
                0x20..=0x7f => out.push(b as char),
                _ => {
                    let start = self.pos - 1;
                    let len = if b >= 0xF0 {
                        4
                    } else if b >= 0xE0 {
                        3
                    } else if b >= 0xC0 {
                        2
                    } else {
                        return None;
                    };
                    let slice = self.bytes.get(start..start + len)?;
                    let text = std::str::from_utf8(slice).ok()?;
                    out.push_str(text);
                    self.pos = start + len;
                }
            }
        }
    }

    fn parse_bool(&mut self) -> Option<bool> {
        self.skip_ws();
        if self.bytes.get(self.pos..self.pos + 4) == Some(b"true") {
            self.pos += 4;
            Some(true)
        } else if self.bytes.get(self.pos..self.pos + 5) == Some(b"false") {
            self.pos += 5;
            Some(false)
        } else {
            None
        }
    }

    fn skip_literal(&mut self, lit: &[u8]) -> Option<()> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Some(())
        } else {
            None
        }
    }

    fn skip_number(&mut self) -> Option<()> {
        let start = self.pos;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'-' | b'+')) {
            self.pos += 1;
        }
        (self.pos > start).then_some(())
    }

    fn skip_value(&mut self) -> Option<()> {
        self.skip_ws();
        match self.peek()? {
            b'"' => {
                self.parse_string()?;
                Some(())
            }
            b'{' => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Some(());
                }
                loop {
                    self.parse_string()?;
                    self.skip_ws();
                    if self.bump()? != b':' {
                        return None;
                    }
                    self.skip_value()?;
                    self.skip_ws();
                    match self.bump()? {
                        b',' => continue,
                        b'}' => return Some(()),
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Some(());
                }
                loop {
                    self.skip_value()?;
                    self.skip_ws();
                    match self.bump()? {
                        b',' => continue,
                        b']' => return Some(()),
                        _ => return None,
                    }
                }
            }
            b't' => self.skip_literal(b"true"),
            b'f' => self.skip_literal(b"false"),
            b'n' => self.skip_literal(b"null"),
            _ => self.skip_number(),
        }
    }
}

fn parse_layout_line(line: &str) -> Option<LayoutSnapshot> {
    let mut c = JsonCursor::new(line);
    c.skip_ws();
    if c.bump()? != b'{' {
        return None;
    }
    let mut snap = LayoutSnapshot::default();
    let mut saw_field = false;
    c.skip_ws();
    if c.peek() == Some(b'}') {
        return None;
    }
    loop {
        let key = c.parse_string()?;
        c.skip_ws();
        if c.bump()? != b':' {
            return None;
        }
        c.skip_ws();
        match key.as_str() {
            "text" | "short" => {
                snap.short = c.parse_string()?;
                saw_field = true;
            }
            "alt" => {
                let alt = c.parse_string()?;
                if snap.code.is_empty() {
                    snap.code = alt;
                }
                saw_field = true;
            }
            "code" => {
                snap.code = c.parse_string()?;
                saw_field = true;
            }
            "capslock" | "caps_lock" => {
                snap.capslock = c.parse_bool()?;
                saw_field = true;
            }
            "numlock" | "num_lock" => {
                snap.numlock = c.parse_bool()?;
                saw_field = true;
            }
            _ => c.skip_value()?,
        }
        c.skip_ws();
        match c.bump()? {
            b',' => continue,
            b'}' => break,
            _ => return None,
        }
    }
    c.skip_ws();
    if c.pos != c.bytes.len() || !saw_field {
        return None;
    }
    Some(snap)
}

struct GfLayout {
    pzdc: PzdcState,
    host: HostApi,
    style: DockappStyle,
    socket_override: Option<String>,
    stream: Option<UnixStream>,
    connected_path: Option<PathBuf>,
    read_buf: Vec<u8>,
    snapshot: Option<LayoutSnapshot>,
    connected: bool,
}

impl GfLayout {
    fn resolve_socket_path(&self) -> PathBuf {
        if let Some(ref path) = self.socket_override {
            return PathBuf::from(path);
        }
        if let Some(env_path) = std::env::var_os("GEFACH_LAYOUT_SOCKET") {
            if !env_path.is_empty() {
                return PathBuf::from(env_path);
            }
        }
        if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
            if !runtime_dir.is_empty() {
                return PathBuf::from(runtime_dir).join("gefach-layout.sock");
            }
        }
        let uid = unsafe { libc::geteuid() };
        PathBuf::from(format!("/tmp/gefach-layout-{uid}.sock"))
    }

    fn try_connect_to(&mut self, path: &std::path::Path) -> bool {
        if self.stream.is_some() {
            return false;
        }
        let Ok(stream) = UnixStream::connect(path) else {
            return false;
        };
        if stream.set_nonblocking(true).is_err() {
            return false;
        }
        self.stream = Some(stream);
        self.connected_path = Some(path.to_path_buf());
        self.read_buf.clear();
        let was_connected = self.connected;
        self.connected = true;
        !was_connected
    }

    fn disconnect(&mut self) -> bool {
        self.stream = None;
        self.connected_path = None;
        self.read_buf.clear();
        let was = self.connected;
        self.connected = false;
        was
    }

    fn poll(&mut self) -> bool {
        let desired = self.resolve_socket_path();
        let mut changed = false;
        if self.stream.is_some() && self.connected_path.as_ref() != Some(&desired) {
            changed |= self.disconnect();
        }
        changed |= self.try_connect_to(&desired);
        let mut incoming = Vec::new();
        let mut closed = false;
        if let Some(stream) = self.stream.as_mut() {
            let mut tmp = [0u8; 512];
            loop {
                match stream.read(&mut tmp) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(n) => incoming.extend_from_slice(&tmp[..n]),
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        closed = true;
                        break;
                    }
                }
            }
        }
        if closed {
            changed |= self.disconnect();
        }
        if !incoming.is_empty() {
            self.read_buf.extend_from_slice(&incoming);
            if self.read_buf.len() > READ_BUF_LIMIT {
                self.read_buf.clear();
            }
            while let Some(pos) = self.read_buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.read_buf.drain(..=pos).collect();
                if let Ok(text) = std::str::from_utf8(&line) {
                    if let Some(next) = parse_layout_line(text) {
                        if self.snapshot.as_ref() != Some(&next) {
                            self.snapshot = Some(next);
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    fn send_command(&mut self, command: &str) -> bool {
        let desired = self.resolve_socket_path();
        if self.stream.is_some() && self.connected_path.as_ref() != Some(&desired) {
            self.disconnect();
        }
        if self.stream.is_none() {
            self.try_connect_to(&desired);
        }
        let Some(stream) = self.stream.as_mut() else {
            return false;
        };
        let ok = write_all_nonblocking(stream, command.as_bytes());
        if !ok {
            self.disconnect();
        }
        ok
    }

    fn render_into(&self, buf: &mut [u8], w: u32, h: u32) {
        let wi = w as i32;
        let hi = h as i32;
        let bg = self.style.bg_color;
        let fg = self.style.font_color;
        let panel_bg = DockappRgba::rgb(0x10, 0x16, 0x1d);
        let lcd_on = DockappRgba::rgb(0x63, 0xe6, 0xbe);
        let caps_on = DockappRgba::rgb(0xeb, 0xcb, 0x8b);

        let mut c = Canvas::new(buf, w, h);
        c.clear(bg);
        c.draw_bevel_inset(0, 0, wi, hi, bg.lighten(42), bg.darken(42));

        let pad = (wi.min(hi) / 19).clamp(2, 6);
        let head_h = 12.min((hi / 4).max(9));
        let foot_h = 9.min((hi / 6).max(6));
        let well_x = pad;
        let well_w = (wi - pad * 2).max(4);
        let well_y = pad + head_h + 1;
        let well_h = (hi - well_y - foot_h - pad - 1).max(4);

        c.fill_rect(well_x, well_y, well_w, well_h, panel_bg);

        let label =
            self.snapshot.as_ref().map(LayoutSnapshot::label).unwrap_or_else(|| "--".to_string());
        let text_x = well_x + 2;
        let text_y = well_y + 2;
        let text_w = (well_w - 4).max(1);
        let text_h = (well_h - 4).max(1);
        let chars = label.chars().count().max(1) as f32;
        let by_height = text_h as f32 * 0.82;
        let by_width = text_w as f32 / (chars * 0.68);
        let code_px = by_height.min(by_width).clamp(6.0, 48.0);
        let foot_y = hi - pad - foot_h;
        let caps_active = self.snapshot.as_ref().is_some_and(|snap| snap.capslock);
        let num_active = self.snapshot.as_ref().is_some_and(|snap| snap.numlock);
        let caps_col = if caps_active {
            caps_on
        } else {
            bg.lighten(45)
        };
        let num_col = if num_active {
            caps_on
        } else {
            bg.lighten(45)
        };
        drop(c);

        let header_px = (self.style.font_size * 0.60).clamp(6.0, 12.0);
        let header_h = (head_h as f32 - 5.0).max(6.0);
        self.host.draw_text_str(
            buf,
            w,
            h,
            "LAYOUT",
            pad as f32,
            pad as f32,
            well_w as f32,
            header_h,
            header_px,
            fg,
            DOCKAPP_JUSTIFY_LEFT,
        );
        self.host.draw_text_str(
            buf,
            w,
            h,
            &label,
            text_x as f32,
            text_y as f32,
            text_w as f32,
            text_h as f32,
            code_px,
            lcd_on,
            DOCKAPP_JUSTIFY_CENTER,
        );
        let foot_px = (self.style.font_size * 0.50).clamp(6.0, 9.0).min(foot_h as f32);
        let half_w = (well_w / 2).max(1);
        self.host.draw_text_str(
            buf,
            w,
            h,
            "CAPS",
            pad as f32,
            foot_y as f32,
            half_w as f32,
            foot_h as f32,
            foot_px,
            caps_col,
            DOCKAPP_JUSTIFY_CENTER,
        );
        self.host.draw_text_str(
            buf,
            w,
            h,
            "NUM",
            (pad + well_w - half_w) as f32,
            foot_y as f32,
            half_w as f32,
            foot_h as f32,
            foot_px,
            num_col,
            DOCKAPP_JUSTIFY_CENTER,
        );
    }
}

fn write_all_nonblocking(stream: &mut UnixStream, mut data: &[u8]) -> bool {
    while !data.is_empty() {
        match stream.write(data) {
            Ok(0) => return false,
            Ok(n) => data = &data[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return false,
            Err(_) => return false,
        }
    }
    true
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
    let socket_override = unsafe { find_param(params, "socket") }
        .or_else(|| unsafe { find_param(params, "path") })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut inst = Box::new(GfLayout {
        pzdc: PzdcState::new(),
        host,
        style,
        socket_override,
        stream: None,
        connected_path: None,
        read_buf: Vec::new(),
        snapshot: None,
        connected: false,
    });
    let initial_path = inst.resolve_socket_path();
    inst.try_connect_to(&initial_path);
    Box::into_raw(inst).cast()
}

extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut GfLayout));
        }
    }
}

extern "C" fn update_style(instance: *mut c_void, style: DockappStyle) {
    if !instance.is_null() {
        unsafe {
            (*(instance as *mut GfLayout)).style = style;
        }
    }
}

extern "C" fn tick(instance: *mut c_void, _now_ms: u64) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfLayout) };
    inst.poll()
}

extern "C" fn on_task_result(
    _instance: *mut c_void,
    _task_id: u64,
    _data_ptr: *const u8,
    _data_len: usize,
) -> bool {
    false
}

extern "C" fn on_pointer(instance: *mut c_void, event: DockappPointerEvent) -> bool {
    if instance.is_null() {
        return false;
    }
    let inst = unsafe { &mut *(instance as *mut GfLayout) };
    match event.kind {
        DOCKAPP_POINTER_CLICK if event.button == DOCKAPP_BUTTON_LEFT => inst.send_command("next\n"),
        DOCKAPP_POINTER_CLICK if event.button == DOCKAPP_BUTTON_RIGHT => {
            inst.send_command("prev\n")
        }
        DOCKAPP_POINTER_SCROLL => {
            if event.scroll_y < 0.0 {
                inst.send_command("next\n")
            } else if event.scroll_y > 0.0 {
                inst.send_command("prev\n")
            } else {
                false
            }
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
    let inst = unsafe { &*(instance as *const GfLayout) };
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
    let inst = unsafe { &mut *(instance as *mut GfLayout) };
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
    tick_interval_ms: TICK_INTERVAL_MS,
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

    extern "C" fn stub_submit_task(
        _host_ctx: *mut c_void,
        _task_id: u64,
        _task_data: *mut c_void,
        _run: gefach_dockapp_abi::WorkerTaskFn,
        drop_data: gefach_dockapp_abi::WorkerDropFn,
    ) -> bool {
        drop_data(_task_data);
        false
    }

    #[allow(clippy::too_many_arguments)]
    extern "C" fn stub_draw_text(
        _host_ctx: *mut c_void,
        rgba_buf: *mut u8,
        _buf_w: u32,
        _buf_h: u32,
        text_ptr: *const u8,
        text_len: usize,
        _x: f32,
        _y: f32,
        _max_w: f32,
        _height: f32,
        _px_size: f32,
        color: DockappRgba,
        _justify: u32,
    ) {
        if rgba_buf.is_null() || text_ptr.is_null() || text_len == 0 {
            return;
        }
        let text = unsafe { std::slice::from_raw_parts(text_ptr, text_len) };
        let pixel = if text.starts_with(b"CAPS") {
            0
        } else if text.starts_with(b"NUM") {
            1
        } else {
            2
        };
        let offset = pixel * 4;
        // Record each text's color in a known pixel for the test.
        unsafe {
            *rgba_buf.add(offset) = color.r;
            *rgba_buf.add(offset + 1) = color.g;
            *rgba_buf.add(offset + 2) = color.b;
            *rgba_buf.add(offset + 3) = color.a;
        }
    }

    extern "C" fn stub_lookup_icon(
        _host_ctx: *mut c_void,
        _name_ptr: *const u8,
        _name_len: usize,
        _size: u32,
        _out_rgba: *mut u8,
    ) -> bool {
        false
    }

    extern "C" fn stub_request_redraw(_host_ctx: *mut c_void) {}

    fn stub_host() -> HostApi {
        HostApi {
            host_ctx: std::ptr::null_mut(),
            submit_task: stub_submit_task,
            draw_text: stub_draw_text,
            lookup_icon: stub_lookup_icon,
            request_redraw: stub_request_redraw,
        }
    }

    fn pixel(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn parses_waybar_compatible_layout_line() {
        let line = "{\"text\":\"RU\",\"alt\":\"ru\",\"tooltip\":\"Russian\",\"class\":\"ru\",\"index\":1,\"code\":\"ru\",\"name\":\"Russian\",\"layouts\":[\"us\",\"ru\"],\"capslock\":true,\"numlock\":true}\n";
        let snap = parse_layout_line(line).expect("snapshot");
        assert_eq!(snap.short, "RU");
        assert_eq!(snap.code, "ru");
        assert!(snap.capslock);
        assert!(snap.numlock);
        assert_eq!(snap.label(), "RU");
    }

    #[test]
    fn parses_escaped_names_and_rejects_garbage() {
        let line = "{\"text\":\"US\",\"index\":0,\"code\":\"us\",\"name\":\"English (US) \\\"q\\\"\",\"layouts\":[\"us\"],\"extra\":{\"a\":[1,true,null]},\"capslock\":false,\"numlock\":false}";
        let snap = parse_layout_line(line).expect("snapshot");
        assert_eq!(snap.short, "US");
        assert_eq!(snap.code, "us");
        assert!(!snap.capslock);
        assert!(!snap.numlock);
        let bare = parse_layout_line("{\"text\":\"US\"}").expect("no locks");
        assert!(!bare.capslock);
        assert!(!bare.numlock);
        assert!(parse_layout_line("not json").is_none());
        assert!(parse_layout_line("{\"text\":\"US\"} trailing").is_none());
        assert!(parse_layout_line("{}").is_none());
    }

    #[test]
    fn label_prefers_short_then_code_and_truncates() {
        let snap = LayoutSnapshot {
            code: "ru".to_string(),
            short: "  ".to_string(),
            capslock: false,
            numlock: false,
        };
        assert_eq!(snap.label(), "RU");
        let snap = LayoutSnapshot {
            short: "US-INTL".to_string(),
            ..snap
        };
        assert_eq!(snap.label(), "US-I");
    }

    #[test]
    fn renders_layout_well_and_lock_states() {
        let mut inst = GfLayout {
            pzdc: PzdcState::new(),
            host: stub_host(),
            style: DockappStyle::default(),
            socket_override: None,
            stream: None,
            connected_path: None,
            read_buf: Vec::new(),
            snapshot: Some(LayoutSnapshot {
                code: "ru".to_string(),
                short: "RU".to_string(),
                capslock: true,
                numlock: false,
            }),
            connected: true,
        };
        let bg = DockappStyle::default().bg_color;
        let dim = [bg.r.saturating_add(45), bg.g.saturating_add(45), bg.b.saturating_add(45)];
        let amber = [0xeb, 0xcb, 0x8b];
        let mut buf = vec![0u8; 58 * 58 * 4];
        inst.render_into(&mut buf, 58, 58);
        assert!(buf.iter().any(|&b| b != 0));
        // The dark well is filled behind the layout code.
        assert_eq!(pixel(&buf, 58, 5, 20), [0x10, 0x16, 0x1d, 0xff]);
        // Stub draw_text records CAPS in pixel (0,0) and NUM in (1,0).
        assert_eq!(pixel(&buf, 58, 0, 0)[..3], amber);
        assert_eq!(pixel(&buf, 58, 1, 0)[..3], dim);

        inst.snapshot.as_mut().unwrap().capslock = false;
        inst.snapshot.as_mut().unwrap().numlock = true;
        let mut buf = vec![0u8; 58 * 58 * 4];
        inst.render_into(&mut buf, 58, 58);
        assert_eq!(pixel(&buf, 58, 0, 0)[..3], dim);
        assert_eq!(pixel(&buf, 58, 1, 0)[..3], amber);

        inst.snapshot.as_mut().unwrap().numlock = false;
        let mut buf = vec![0u8; 58 * 58 * 4];
        inst.render_into(&mut buf, 58, 58);
        assert_eq!(pixel(&buf, 58, 0, 0)[..3], dim);
        assert_eq!(pixel(&buf, 58, 1, 0)[..3], dim);
    }
}
