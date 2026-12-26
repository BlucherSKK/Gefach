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
//! Headless backend for automated testing without DRM hardware or nested display.

use std::time::Duration;

use anyhow::Result;
use calloop::EventLoop;
use calloop::timer::{TimeoutAction, Timer};
use smithay::backend::renderer::pixman::PixmanRenderer;
use smithay::output::Subpixel;
use smithay::utils::{Point, Transform};
use tracing::info;
use wayland_server::Display;

use crate::output::layout::select_best_mode_index;
use crate::output::{OutputModeInfo, OutputState};
use crate::render::{backdrop_color, collect_output_elements};
use crate::state::GefachState;

pub struct HeadlessData {
    pub state: GefachState,
    pub display: Display<GefachState>,
}

pub fn run_headless(
    display: Display<GefachState>,
    mut state: GefachState,
    event_loop: &mut EventLoop<'static, HeadlessData>,
    on_ready: impl FnOnce(&mut GefachState),
) -> Result<()> {
    // Populate outputs from rc.xml <outputs> or create a default 1280x720@60 virtual output.
    if state.rc.outputs.is_empty() {
        let mode = OutputModeInfo {
            width: 1280,
            height: 720,
            refresh_mhz: 60_000,
            preferred: true,
        };
        let out = OutputState::new(
            &state.display_handle,
            "HEADLESS-1".to_string(),
            "gefach headless output".to_string(),
            (320, 180),
            Subpixel::Unknown,
            vec![mode],
            mode,
            Point::from((0, 0)),
            Transform::Normal,
            1.0,
            true,
        );
        state.outputs.push(out);
    } else {
        let cfgs = state.rc.outputs.clone();
        let mut next_x = 0;
        for (i, cfg) in cfgs.iter().enumerate() {
            let (w, h, r) = cfg.mode.unwrap_or((1280, 720, Some(60_000)));
            let mode = OutputModeInfo {
                width: w,
                height: h,
                refresh_mhz: r.unwrap_or(60_000),
                preferred: true,
            };
            let modes = vec![mode];
            let modes_t = vec![(mode.width, mode.height, mode.refresh_mhz, true)];
            let idx = select_best_mode_index(&modes_t, w, h, r).unwrap_or(0);
            let pos = cfg.pos.map(Point::from).unwrap_or_else(|| Point::from((next_x, 0)));
            let out = OutputState::new(
                &state.display_handle,
                cfg.name.clone(),
                format!("Headless {}", cfg.name),
                (320, 180),
                Subpixel::Unknown,
                modes,
                mode,
                pos,
                cfg.transform.to_smithay(),
                cfg.scale,
                cfg.primary || i == 0,
            );
            next_x = next_x.max(pos.x + out.logical_geometry().size.w);
            let _ = idx;
            state.outputs.push(out);
        }
    }

    state.refresh_outputs_and_notify();
    on_ready(&mut state);
    info!("Headless backend initialized with {} output(s)", state.outputs.len());

    let mut renderer = PixmanRenderer::new()?;
    let mut data = HeadlessData {
        state,
        display,
    };

    let handle = event_loop.handle();
    handle
        .insert_source(
            Timer::from_duration(Duration::from_millis(16)),
            move |_deadline, _meta, d| {
                d.state.tick_timers();
                let _ = d.display.dispatch_clients(&mut d.state);
                let _ = d.display.flush_clients();
                TimeoutAction::ToDuration(Duration::from_millis(16))
            },
        )
        .map_err(|e| anyhow::anyhow!("timer insert error: {e}"))?;

    while data.state.running {
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut data)?;
        // Perform lightweight render pass for frame callbacks
        for oi in 0..data.state.outputs.len() {
            let output = data.state.outputs[oi].output.clone();
            let geo = data.state.outputs[oi].logical_geometry();
            let bg = backdrop_color(oi);
            let elems = collect_output_elements(&mut data.state, &mut renderer, &output, true);
            let _ = (geo, bg, elems);
            let now = data.state.clock_start.elapsed();
            for v in &data.state.views {
                v.window.send_frame(&output, now, Some(Duration::from_millis(16)), |_, _| {
                    Some(output.clone())
                });
            }
        }
        let _ = data.display.flush_clients();
    }

    Ok(())
}
