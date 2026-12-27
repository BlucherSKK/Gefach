// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
//! Layer-shell notification & prompt bar for Gefach.

use std::os::unix::io::{AsFd, AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gefach::theme::color::Rgba;
use gefach::theme::font::{FontRenderer, Justification};
use gefach::theme::render::{fill_rect, stroke_rect};
use tiny_skia::Pixmap;
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_pointer, wl_seat::WlSeat, wl_shm,
    wl_shm_pool::WlShmPool, wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, ZwlrLayerSurfaceV1},
};

const HELP_TEXT: &str = "\
Layer-shell message/prompt bar for gefach (Rust)

Usage: gefnag [OPTIONS]

Options:
  -m, --message <TEXT>  Message to display [default: gefach notification]
  -b, --button <LABEL>  Button specification as \"Label\" (repeatable)
  -t, --type <TYPE>     Bar type: warning or error [default: warning]
  -e, --edge <EDGE>     Anchor edge: top or bottom [default: top]
      --timeout <SECS>  Auto-dismiss timeout in seconds (0 = stay open) [default: 0]
  -h, --help            Print help
";

#[derive(Debug)]
struct Args {
    message: String,
    buttons: Vec<String>,
    bar_type: String,
    edge: String,
    timeout: u64,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            message: "gefach notification".to_string(),
            buttons: Vec::new(),
            bar_type: "warning".to_string(),
            edge: "top".to_string(),
            timeout: 0,
        }
    }
}

fn next_val(
    flag: &str,
    inline: Option<&str>,
    iter: &mut std::vec::IntoIter<String>,
) -> Result<String> {
    if let Some(v) = inline {
        return Ok(v.to_string());
    }
    iter.next().ok_or_else(|| anyhow::anyhow!("option '{flag}' requires a value"))
}

fn parse_args() -> Result<Args> {
    let mut args = Args::default();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut iter = raw.into_iter();
    while let Some(arg) = iter.next() {
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (long, None),
            };
            match name {
                "help" => {
                    print!("{HELP_TEXT}");
                    std::process::exit(0);
                }
                "message" => args.message = next_val(&arg, inline, &mut iter)?,
                "button" => args.buttons.push(next_val(&arg, inline, &mut iter)?),
                "type" => args.bar_type = next_val(&arg, inline, &mut iter)?,
                "edge" => args.edge = next_val(&arg, inline, &mut iter)?,
                "timeout" => {
                    let s = next_val(&arg, inline, &mut iter)?;
                    args.timeout =
                        s.parse::<u64>().with_context(|| format!("invalid --timeout: {s}"))?;
                }
                other => anyhow::bail!("unknown option '--{other}'. Use --help for usage."),
            }
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            let mut chars = short.chars();
            if let Some(ch) = chars.next() {
                let rest = chars.as_str();
                let val_inline = (!rest.is_empty()).then_some(rest);
                match ch {
                    'h' => {
                        print!("{HELP_TEXT}");
                        std::process::exit(0);
                    }
                    'm' => args.message = next_val("-m", val_inline, &mut iter)?,
                    'b' => args.buttons.push(next_val("-b", val_inline, &mut iter)?),
                    't' => args.bar_type = next_val("-t", val_inline, &mut iter)?,
                    'e' => args.edge = next_val("-e", val_inline, &mut iter)?,
                    other => anyhow::bail!("unknown option '-{other}'. Use --help for usage."),
                }
            }
            continue;
        }
        anyhow::bail!("unexpected argument '{arg}'. Use --help for usage.");
    }
    Ok(args)
}

#[derive(Default)]
struct BtnRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: String,
    exit_code: i32,
}

struct NagState {
    compositor: Option<WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    seat: Option<WlSeat>,
    surface: Option<WlSurface>,
    layer_surface: Option<ZwlrLayerSurfaceV1>,
    buffer: Option<WlBuffer>,
    pool: Option<WlShmPool>,
    _shm_fd: Option<OwnedFd>,
    width: u32,
    height: u32,
    configured: bool,
    pointer_pos: (f64, f64),
    buttons: Vec<BtnRect>,
    message: String,
    bar_type: String,
    font: FontRenderer,
    exit_code: Option<i32>,
}

impl Dispatch<wayland_client::protocol::wl_registry::WlRegistry, ()> for NagState {
    fn event(
        state: &mut Self,
        registry: &wayland_client::protocol::wl_registry::WlRegistry,
        event: wayland_client::protocol::wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor =
                        Some(registry.bind::<WlCompositor, _, _>(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm =
                        Some(registry.bind::<wl_shm::WlShm, _, _>(name, version.min(1), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell =
                        Some(registry.bind::<ZwlrLayerShellV1, _, _>(name, version.min(4), qh, ()));
                }
                "wl_seat" => {
                    let seat = registry.bind::<WlSeat, _, _>(name, version.min(5), qh, ());
                    state.seat = Some(seat);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlCompositor, ()> for NagState {
    fn event(
        _: &mut Self,
        _: &WlCompositor,
        _: wayland_client::protocol::wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for NagState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlShmPool, ()> for NagState {
    fn event(
        _: &mut Self,
        _: &WlShmPool,
        _: wayland_client::protocol::wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for NagState {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: wayland_client::protocol::wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSurface, ()> for NagState {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: wayland_client::protocol::wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrLayerShellV1, ()> for NagState {
    fn event(
        _: &mut Self,
        _: &ZwlrLayerShellV1,
        _: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for NagState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrLayerSurfaceV1,
        event: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event;
        match event {
            Event::Configure {
                serial,
                width,
                height,
            } => {
                proxy.ack_configure(serial);
                if width > 0 {
                    state.width = width;
                }
                if height > 0 {
                    state.height = height;
                }
                state.configured = true;
                let _ = state.render(qh);
            }
            Event::Closed => {
                state.exit_code = Some(0);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for NagState {
    fn event(
        _: &mut Self,
        seat: &WlSeat,
        event: wayland_client::protocol::wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wayland_client::protocol::wl_seat::Capability::Pointer) {
                let _ = seat.get_pointer(qh, ());
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for NagState {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_pos = (surface_x, surface_y);
            }
            wl_pointer::Event::Button {
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                let (px, py) = state.pointer_pos;
                for btn in &state.buttons {
                    if px >= btn.x as f64
                        && py >= btn.y as f64
                        && px < (btn.x + btn.w) as f64
                        && py < (btn.y + btn.h) as f64
                    {
                        state.exit_code = Some(btn.exit_code);
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

fn create_shm_fd(len: usize) -> Result<OwnedFd> {
    let fd = rustix::fs::memfd_create(c"gefnag-shm", rustix::fs::MemfdFlags::CLOEXEC)
        .context("memfd_create failed")?;
    rustix::fs::ftruncate(&fd, len as u64).context("ftruncate failed")?;
    Ok(fd)
}

impl NagState {
    fn render(&mut self, qh: &QueueHandle<Self>) -> Result<()> {
        let (Some(shm), Some(surface)) = (&self.shm, &self.surface) else {
            return Ok(());
        };
        let w = self.width.max(320);
        let h = self.height.max(36);
        let mut pixmap = Pixmap::new(w, h).context("alloc gefnag pixmap")?;

        let (bg, border, text_color) = if self.bar_type.eq_ignore_ascii_case("error") {
            (Rgba::rgb(0x90, 0x20, 0x20), Rgba::rgb(0xee, 0x55, 0x55), Rgba::rgb(0xff, 0xff, 0xff))
        } else {
            (Rgba::rgb(0x28, 0x33, 0x42), Rgba::rgb(0x58, 0x9b, 0xda), Rgba::rgb(0xf0, 0xf4, 0xf8))
        };

        fill_rect(&mut pixmap, 0.0, 0.0, w as f32, h as f32, bg);
        fill_rect(&mut pixmap, 0.0, (h - 2) as f32, w as f32, 2.0, border);

        // Layout buttons on the right
        let mut rx = w as i32 - 12;
        for btn in self.buttons.iter_mut().rev() {
            let bw = (self.font.measure_text(&btn.label, 13.0).ceil() as i32 + 20).max(52);
            let bh = (h as i32 - 12).max(22);
            rx -= bw;
            btn.x = rx;
            btn.y = (h as i32 - bh) / 2;
            btn.w = bw;
            btn.h = bh;
            fill_rect(
                &mut pixmap,
                btn.x as f32,
                btn.y as f32,
                btn.w as f32,
                btn.h as f32,
                Rgba::rgb(0x3a, 0x48, 0x5c),
            );
            stroke_rect(
                &mut pixmap,
                btn.x as f32,
                btn.y as f32,
                btn.w as f32,
                btn.h as f32,
                1.0,
                border,
            );
            self.font.draw_text(
                &mut pixmap,
                &btn.label,
                btn.x as f32,
                btn.y as f32,
                btn.w as f32,
                btn.h as f32,
                13.0,
                text_color,
                Justification::Center,
            );
            rx -= 8;
        }

        self.font.draw_text(
            &mut pixmap,
            &self.message,
            14.0,
            0.0,
            (rx - 24).max(40) as f32,
            h as f32,
            14.0,
            text_color,
            Justification::Left,
        );

        let src = pixmap.data();
        let len = src.len();
        let fd = create_shm_fd(len)?;
        unsafe {
            let ptr = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            );
            if ptr == libc::MAP_FAILED {
                anyhow::bail!("mmap failed for gefnag shm buffer");
            }
            let dst = std::slice::from_raw_parts_mut(ptr.cast::<u8>(), len);
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                // tiny-skia premultiplied RGBA -> little-endian ARGB8888 (B, G, R, A)
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }
            libc::munmap(ptr, len);
        }

        if let Some(old_buf) = self.buffer.take() {
            old_buf.destroy();
        }
        if let Some(old_pool) = self.pool.take() {
            old_pool.destroy();
        }

        let stride = (w * 4) as i32;
        let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
        let buffer =
            pool.create_buffer(0, w as i32, h as i32, stride, wl_shm::Format::Argb8888, qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.commit();

        self._shm_fd = Some(fd);
        self.pool = Some(pool);
        self.buffer = Some(buffer);
        Ok(())
    }
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let conn = Connection::connect_to_env().context("Failed to connect to Wayland display")?;
    let display = conn.display();
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();

    let buttons: Vec<BtnRect> = if args.buttons.is_empty() {
        vec![BtnRect {
            label: "X".to_string(),
            exit_code: 0,
            ..Default::default()
        }]
    } else {
        args.buttons
            .iter()
            .enumerate()
            .map(|(i, label)| BtnRect {
                label: label.clone(),
                exit_code: i as i32,
                ..Default::default()
            })
            .collect()
    };

    let mut state = NagState {
        compositor: None,
        shm: None,
        layer_shell: None,
        seat: None,
        surface: None,
        layer_surface: None,
        buffer: None,
        pool: None,
        _shm_fd: None,
        width: 800,
        height: 36,
        configured: false,
        pointer_pos: (0.0, 0.0),
        buttons,
        message: args.message,
        bar_type: args.bar_type,
        font: FontRenderer::load(None),
        exit_code: None,
    };

    let _registry = display.get_registry(&qh, ());
    event_queue.roundtrip(&mut state)?;

    let compositor = state.compositor.clone().context("Missing wl_compositor global")?;
    let layer_shell = state.layer_shell.clone().context("Missing zwlr_layer_shell_v1 global")?;

    let surface = compositor.create_surface(&qh, ());
    let layer_surface =
        layer_shell.get_layer_surface(&surface, None, Layer::Top, "gefnag".to_string(), &qh, ());
    let edge = if args.edge.eq_ignore_ascii_case("bottom") {
        Anchor::Bottom
    } else {
        Anchor::Top
    };
    layer_surface.set_anchor(edge | Anchor::Left | Anchor::Right);
    layer_surface.set_size(0, state.height);
    layer_surface.set_exclusive_zone(state.height as i32);
    surface.commit();

    state.surface = Some(surface);
    state.layer_surface = Some(layer_surface);

    let deadline = if args.timeout > 0 {
        Some(Instant::now() + Duration::from_secs(args.timeout))
    } else {
        None
    };

    while state.exit_code.is_none() {
        event_queue.blocking_dispatch(&mut state)?;
        if let Some(d) = deadline {
            if Instant::now() >= d {
                break;
            }
        }
    }

    if let Some(code) = state.exit_code {
        std::process::exit(code);
    }
    Ok(())
}
