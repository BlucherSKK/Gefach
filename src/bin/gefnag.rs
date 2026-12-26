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

use std::io::Write;
use std::os::unix::io::AsFd;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use gefach::theme::color::Rgba;
use gefach::theme::font::{FontRenderer, Justification};
use gefach::theme::render::{fill_rect, pixmap_to_argb8888, stroke_rect};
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

#[derive(Parser, Debug)]
#[command(name = "gefnag", about = "Layer-shell message/prompt bar for gefach (Rust)")]
struct Args {
    /// Message to display
    #[arg(short = 'm', long = "message", default_value = "gefach notification")]
    message: String,

    /// Button specification as "Label" (repeatable)
    #[arg(short = 'b', long = "button")]
    buttons: Vec<String>,

    /// Bar type: warning or error
    #[arg(short = 't', long = "type", default_value = "warning")]
    bar_type: String,

    /// Anchor edge: top or bottom
    #[arg(short = 'e', long = "edge", default_value = "top")]
    edge: String,

    /// Auto-dismiss timeout in seconds (0 = stay open)
    #[arg(long = "timeout", default_value_t = 0)]
    timeout: u64,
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
    _pool: Option<WlShmPool>,
    _file: Option<std::fs::File>,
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

        let bytes = pixmap_to_argb8888(&pixmap);
        let mut file = tempfile::tempfile()?;
        file.write_all(&bytes)?;
        file.flush()?;

        let stride = (w * 4) as i32;
        let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, qh, ());
        let buffer =
            pool.create_buffer(0, w as i32, h as i32, stride, wl_shm::Format::Argb8888, qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.commit();

        self._file = Some(file);
        self._pool = Some(pool);
        self.buffer = Some(buffer);
        Ok(())
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let conn = Connection::connect_to_env().context("Failed to connect to Wayland display")?;
    let display = conn.display();
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();

    let mut buttons: Vec<BtnRect> = if args.buttons.is_empty() {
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
    let _ = &mut buttons;

    let mut state = NagState {
        compositor: None,
        shm: None,
        layer_shell: None,
        seat: None,
        surface: None,
        layer_surface: None,
        buffer: None,
        _pool: None,
        _file: None,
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
