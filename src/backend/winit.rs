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
//! Nested Winit backend for rapid local development inside an existing Wayland/X11 session.

use std::time::Duration;

use anyhow::Result;
use calloop::EventLoop;
use smithay::backend::renderer::Color32F;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::winit::{self, WinitEvent};
use smithay::output::Subpixel;
use smithay::utils::{Point, Transform};
use tracing::{info, warn};
use wayland_server::Display;

use crate::input::handle_input_event;
use crate::output::{OutputModeInfo, OutputState};
use crate::render::{backdrop_color, collect_output_elements};
use crate::state::GefachState;

pub struct WinitData {
    pub state: GefachState,
    pub display: Display<GefachState>,
}

pub fn run_winit(
    display: Display<GefachState>,
    mut state: GefachState,
    event_loop: &mut EventLoop<'static, WinitData>,
    title: &str,
    on_ready: impl FnOnce(&mut GefachState),
) -> Result<()> {
    let attrs = smithay::reexports::winit::window::Window::default_attributes()
        .with_inner_size(smithay::reexports::winit::dpi::LogicalSize::new(1280.0, 720.0))
        .with_title(title)
        .with_visible(true);

    let (mut backend, winit_loop) = winit::init_from_attributes::<GlesRenderer>(attrs)
        .map_err(|e| anyhow::anyhow!("Failed to initialize winit backend: {e}"))?;

    let initial_size = backend.window_size();
    let mode = OutputModeInfo {
        width: initial_size.w.max(1),
        height: initial_size.h.max(1),
        refresh_mhz: 60_000,
        preferred: true,
    };

    let out = OutputState::new(
        &state.display_handle,
        "WINIT-1".to_string(),
        "gefach nested window".to_string(),
        (320, 180),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    );
    let primary_output = out.output.clone();
    state.outputs.push(out);
    state.refresh_outputs_and_notify();
    on_ready(&mut state);

    let mut damage_tracker = OutputDamageTracker::from_output(&primary_output);
    let mut data = WinitData {
        state,
        display,
    };

    let handle = event_loop.handle();
    handle
        .insert_source(winit_loop, move |event, _, d| match event {
            WinitEvent::Resized {
                size,
                scale_factor,
            } => {
                if let Some(out) = d.state.outputs.first_mut() {
                    let m = OutputModeInfo {
                        width: size.w.max(1),
                        height: size.h.max(1),
                        refresh_mhz: 60_000,
                        preferred: true,
                    };
                    out.available_modes = vec![m];
                    out.current_mode = Some(m);
                    out.scale = scale_factor;
                }
                d.state.refresh_outputs_and_notify();
            }
            WinitEvent::Input(input_event) => handle_input_event(&mut d.state, input_event),
            WinitEvent::CloseRequested => {
                d.state.running = false;
            }
            WinitEvent::Redraw => {}
            WinitEvent::Focus(_) => {}
        })
        .map_err(|e| anyhow::anyhow!("Failed to insert winit source: {e}"))?;

    info!("Winit nested backend started ({}x{})", mode.width, mode.height);

    while data.state.running {
        data.state.tick_timers();
        if data.state.pending_reconfigure {
            data.state.pending_reconfigure = false;
            data.state.reconfigure();
        }

        let size = backend.window_size();
        let damage = [smithay::utils::Rectangle::from_size(size)];

        {
            let bg = backdrop_color(0);
            let clear = Color32F::new(bg[0], bg[1], bg[2], bg[3]);
            let (renderer, mut framebuffer) = backend.bind()?;
            let elements =
                collect_output_elements(&mut data.state, renderer, &primary_output, true);
            if let Err(err) =
                damage_tracker.render_output(renderer, &mut framebuffer, 0, &elements, clear)
            {
                warn!("winit render error: {err:?}");
            }
        }
        backend.submit(Some(&damage))?;

        let now = data.state.clock_start.elapsed();
        for v in &data.state.views {
            v.window.send_frame(&primary_output, now, Some(Duration::from_millis(16)), |_, _| {
                Some(primary_output.clone())
            });
        }

        let _ = data.display.dispatch_clients(&mut data.state);
        let _ = data.display.flush_clients();
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut data)?;
    }

    Ok(())
}
