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
//! Headless backend powered by Gefach's pure-Rust `SoftwareRenderer` (zero Pixman).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use calloop::EventLoop;
use calloop::timer::{TimeoutAction, Timer};
use tracing::info;
use wayland_server::Display;

use crate::output::layout::select_best_mode_index;
use crate::output::{OutputModeInfo, OutputState};
use crate::protocols::image_copy_capture::finish_image_copy;
use crate::protocols::screencopy::finish_screencopy;
use crate::render::software::SoftwareRenderer;
use crate::render::{backdrop_color, collect_output_render_items};
use crate::state::GefachState;
use crate::types::{Color32F, Point, Subpixel, Transform};
use crate::wayland::compositor::send_surface_frame_callbacks;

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
            let _idx = select_best_mode_index(&modes_t, w, h, r).unwrap_or(0);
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
                cfg.transform.to_transform(),
                cfg.scale,
                cfg.primary || i == 0,
            );
            next_x = next_x.max(pos.x + out.logical_geometry().size.w);
            state.outputs.push(out);
        }
    }

    state.refresh_outputs_and_notify();
    // TEMP-TEST-DMABUF
    if std::env::var_os("GEFACH_TEST_DMABUF").is_some() {
        use std::os::unix::fs::MetadataExt;
        let dev = std::fs::metadata("/dev/dri/renderD128").map(|m| m.rdev()).unwrap_or(0);
        let fmts = vec![crate::wayland::dmabuf::DmabufFormatEntry {
            format: drm_fourcc::DrmFourcc::Xrgb8888 as u32,
            modifier: 0,
        }];
        state.dmabuf_state =
            Some(crate::wayland::dmabuf::DmabufState::new(&state.display_handle, fmts, dev));
    }
    on_ready(&mut state);
    info!(
        "Headless backend initialized with {} output(s) (pure-Rust software renderer)",
        state.outputs.len()
    );

    let mut renderer = SoftwareRenderer::new();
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
                d.state.after_dispatch();
                let _ = d.display.flush_clients();
                TimeoutAction::ToDuration(Duration::from_millis(16))
            },
        )
        .map_err(|e| anyhow::anyhow!("timer insert error: {e}"))?;

    while data.state.running {
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut data)?;

        if data.state.pending_reconfigure {
            data.state.pending_reconfigure = false;
            data.state.reconfigure();
        }
        if data.state.desktop_state_dirty {
            data.state.desktop_state_dirty = false;
            crate::protocols::shell::publish_desktop(&mut data.state);
        }
        if data.state.xwayland_sync_dirty {
            data.state.xwayland_sync_dirty = false;
            crate::xwayland::sync_views(&mut data.state);
        }

        if data.state.boot_splash {
            data.state.advance_boot_splash();
        }
        let out_count = data.state.outputs.len();
        let now_msec = data.state.now_msec();
        let mut any_rendered = false;
        for oi in 0..out_count {
            let name = data.state.outputs[oi].name.clone();
            let has_capture = data.state.screencopy.pending.iter().any(|p| p.output_name == name)
                || data.state.image_copy.pending.iter().any(|p| p.output_name == name)
                || crate::protocols::drm_ext::export_pending(&data.state, &name);
            if !data.state.output_needs_redraw(oi) && !has_capture {
                continue;
            }
            any_rendered = true;
            data.state.clear_output_redraw(oi);
            let geo = data.state.outputs[oi].logical_geometry();
            let bg = backdrop_color(oi);
            let clear = Color32F::new(bg[0], bg[1], bg[2], bg[3]);
            let items = collect_output_render_items(&mut data.state, &name, true);
            renderer.render_items(geo.size.w, geo.size.h, clear, &items);

            // Serve pending screencopy requests for this output.
            let mut keep = Vec::new();
            let mut take = Vec::new();
            for p in data.state.screencopy.pending.drain(..) {
                if p.output_name == name {
                    take.push(p);
                } else {
                    keep.push(p);
                }
            }
            data.state.screencopy.pending = keep;
            if !take.is_empty() {
                let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                for copy in take {
                    finish_screencopy(
                        copy,
                        &renderer.pixels,
                        renderer.width as u32,
                        renderer.height as u32,
                        dur.as_secs(),
                        dur.subsec_nanos(),
                    );
                }
            }

            let mut ic_keep = Vec::new();
            let mut ic_take = Vec::new();
            for p in data.state.image_copy.pending.drain(..) {
                if p.output_name == name {
                    ic_take.push(p);
                } else {
                    ic_keep.push(p);
                }
            }
            data.state.image_copy.pending = ic_keep;
            if !ic_take.is_empty() {
                let icon = data.state.cursor_icon;
                let (cursor_bytes, cursor_w, cursor_h) = {
                    let img = data.state.cursor_manager.get(icon);
                    (
                        img.buffer.bytes.to_vec(),
                        img.buffer.width.max(1) as u32,
                        img.buffer.height.max(1) as u32,
                    )
                };
                let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                for copy in ic_take {
                    finish_image_copy(
                        copy,
                        &renderer.pixels,
                        renderer.width as u32,
                        renderer.height as u32,
                        &cursor_bytes,
                        cursor_w,
                        cursor_h,
                        dur.as_secs(),
                        dur.subsec_nanos(),
                    );
                }
            }

            let refresh_ns = data
                .state
                .outputs
                .get(oi)
                .map(|o| u32::try_from(o.refresh_interval().as_nanos()).unwrap_or(u32::MAX))
                .unwrap_or(16_666_667);
            let shown = crate::render::presented_surfaces(&items);
            crate::protocols::feedback::present_frame(&mut data.state, &shown, refresh_ns, &name);
            if crate::protocols::drm_ext::export_pending(&data.state, &name) {
                crate::protocols::drm_ext::finish_exports(
                    &mut data.state,
                    &name,
                    Some(&renderer.pixels),
                    renderer.width as u32,
                    renderer.height as u32,
                );
            }

            for s in &shown {
                send_surface_frame_callbacks(s, now_msec);
            }
            data.state.send_layer_frame_callbacks(oi, now_msec);
            data.state.send_queued_frame_callbacks(now_msec);
        }
        if any_rendered {
            if let Some(icon) = data.state.data_device_state.drag_icon() {
                send_surface_frame_callbacks(&icon, now_msec);
            }
        }
        if data.state.boot_splash {
            data.state.mark_all_outputs_dirty();
        }
        data.state.mark_active_burn_animations_dirty();
        let _ = data.display.flush_clients();
    }

    Ok(())
}
