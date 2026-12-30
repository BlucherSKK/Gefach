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
//! Nested Winit 0.30 + EGL/GLES2 backend for local development.

use std::ffi::c_void;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use calloop::EventLoop;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use tracing::{info, warn};
use wayland_server::Display;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton as WinitMouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop as WinitEventLoop};
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::platform::scancode::PhysicalKeyExtScancode;
use winit::window::{Window, WindowId};

use crate::input::{AxisSource, ButtonState, InputEvent, KeyState, handle_input_event};
use crate::output::{OutputModeInfo, OutputState};
use crate::protocols::image_copy_capture::finish_image_copy;
use crate::protocols::screencopy::finish_screencopy;
use crate::render::egl::{
    EGLSurface, EglDevice, wl_egl_window_create, wl_egl_window_destroy, wl_egl_window_resize,
};
use crate::render::gles::GlesRenderer;
use crate::render::{backdrop_color, collect_output_render_items};
use crate::state::GefachState;
use crate::types::{Color32F, Point, Subpixel, Transform};
use crate::wayland::compositor::send_surface_frame_callbacks;
use crate::wayland::dmabuf::DmabufState;

pub struct WinitData {
    pub state: GefachState,
    pub display: Display<GefachState>,
}

struct NestedApp {
    title: String,
    window: Option<Window>,
    wl_egl_window: *mut c_void,
    egl: Option<EglDevice>,
    egl_surface: EGLSurface,
    renderer: Option<GlesRenderer>,
    width: i32,
    height: i32,
    scale: f64,
    pending_events: Vec<InputEvent>,
    resized: Option<(i32, i32, f64)>,
    close_requested: bool,
    init_error: Option<anyhow::Error>,
    time_epoch: std::time::Instant,
}

impl NestedApp {
    fn now_msec(&self) -> u32 {
        self.time_epoch.elapsed().as_millis() as u32
    }

    fn init_egl_for_window(&mut self, win: &Window) -> Result<()> {
        let size = win.inner_size();
        let w = size.width.max(1) as i32;
        let h = size.height.max(1) as i32;
        self.width = w;
        self.height = h;
        self.scale = win.scale_factor();

        let dpy_h = win.display_handle()?.as_raw();
        let win_h = win.window_handle()?.as_raw();

        let (egl, egl_surface, wl_egl_win) = match (dpy_h, win_h) {
            (RawDisplayHandle::Wayland(wd), RawWindowHandle::Wayland(ww)) => {
                let egl = EglDevice::from_wayland(wd.display.as_ptr())?;
                let wew = unsafe { wl_egl_window_create(ww.surface.as_ptr(), w, h) };
                if wew.is_null() {
                    bail!("wl_egl_window_create returned null");
                }
                let surf = egl.create_window_surface(wew as usize)?;
                (egl, surf, wew)
            }
            (RawDisplayHandle::Xlib(xd), RawWindowHandle::Xlib(xw)) => {
                let dpy_ptr = xd.display.map(|p| p.as_ptr()).unwrap_or(std::ptr::null_mut());
                let egl = EglDevice::from_x11(dpy_ptr)?;
                let surf = egl.create_window_surface(xw.window as usize)?;
                (egl, surf, std::ptr::null_mut())
            }
            _ => bail!("Unsupported winit window/display handle combination"),
        };

        egl.make_current(egl_surface)?;
        egl.set_swap_interval(0);
        let mut renderer = GlesRenderer::new()?;
        renderer.enable_cpu_release();

        self.wl_egl_window = wl_egl_win;
        self.egl_surface = egl_surface;
        self.egl = Some(egl);
        self.renderer = Some(renderer);
        Ok(())
    }
}

impl Drop for NestedApp {
    fn drop(&mut self) {
        if let Some(ref egl) = self.egl {
            if let Some(ref mut renderer) = self.renderer {
                if egl.make_current(self.egl_surface).is_ok() {
                    renderer.cleanup(egl);
                }
            }
            egl.destroy_surface(self.egl_surface);
        }
        if !self.wl_egl_window.is_null() {
            unsafe {
                wl_egl_window_destroy(self.wl_egl_window);
            }
        }
    }
}

impl ApplicationHandler for NestedApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_inner_size(LogicalSize::new(1280.0, 720.0))
            .with_title(&self.title)
            .with_visible(true);
        match event_loop.create_window(attrs) {
            Ok(win) => {
                if let Err(err) = self.init_egl_for_window(&win) {
                    self.init_error = Some(err);
                    return;
                }
                self.window = Some(win);
            }
            Err(err) => {
                self.init_error = Some(err.into());
            }
        }
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = self.now_msec();
        match event {
            WindowEvent::CloseRequested => self.close_requested = true,
            WindowEvent::Resized(new_size) => {
                let w = new_size.width.max(1) as i32;
                let h = new_size.height.max(1) as i32;
                self.width = w;
                self.height = h;
                if !self.wl_egl_window.is_null() {
                    unsafe {
                        wl_egl_window_resize(self.wl_egl_window, w, h, 0, 0);
                    }
                }
                self.resized = Some((w, h, self.scale));
            }
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                ..
            } => {
                self.scale = scale_factor;
                self.resized = Some((self.width, self.height, self.scale));
            }
            WindowEvent::KeyboardInput {
                event: key_ev,
                ..
            } => {
                if let Some(scancode) = key_ev.physical_key.to_scancode() {
                    let state = match key_ev.state {
                        ElementState::Pressed => KeyState::Pressed,
                        ElementState::Released => KeyState::Released,
                    };
                    self.pending_events.push(InputEvent::Keyboard {
                        keycode: scancode,
                        state,
                        time_msec: now,
                    });
                }
            }
            WindowEvent::CursorMoved {
                position,
                ..
            } => {
                let nx = (position.x / self.width.max(1) as f64).clamp(0.0, 1.0);
                let ny = (position.y / self.height.max(1) as f64).clamp(0.0, 1.0);
                self.pending_events.push(InputEvent::PointerMotionAbsolute {
                    norm_x: nx,
                    norm_y: ny,
                    time_msec: now,
                });
            }
            WindowEvent::MouseInput {
                state,
                button,
                ..
            } => {
                let code = match button {
                    WinitMouseButton::Left => 0x110,
                    WinitMouseButton::Right => 0x111,
                    WinitMouseButton::Middle => 0x112,
                    WinitMouseButton::Back => 0x113,
                    WinitMouseButton::Forward => 0x114,
                    WinitMouseButton::Other(c) => c as u32,
                };
                self.pending_events.push(InputEvent::PointerButton {
                    button_code: code,
                    state: if state == ElementState::Pressed {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    },
                    time_msec: now,
                });
            }
            WindowEvent::MouseWheel {
                delta,
                ..
            } => {
                let (hx, vy, source) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (-x as f64 * 15.0, -y as f64 * 15.0, AxisSource::Wheel)
                    }
                    MouseScrollDelta::PixelDelta(pos) => (-pos.x, -pos.y, AxisSource::Finger),
                };
                self.pending_events.push(InputEvent::PointerAxis {
                    horizontal: hx,
                    vertical: vy,
                    horizontal_v120: None,
                    vertical_v120: None,
                    source,
                    time_msec: now,
                });
            }
            _ => {}
        }
    }
}

pub fn run_winit(
    display: Display<GefachState>,
    mut state: GefachState,
    event_loop: &mut EventLoop<'static, WinitData>,
    title: &str,
    on_ready: impl FnOnce(&mut GefachState),
) -> Result<()> {
    let mut winit_el =
        WinitEventLoop::new().map_err(|e| anyhow::anyhow!("winit EventLoop: {e}"))?;
    let mut app = NestedApp {
        title: title.to_string(),
        window: None,
        wl_egl_window: std::ptr::null_mut(),
        egl: None,
        egl_surface: std::ptr::null_mut(),
        renderer: None,
        width: 1280,
        height: 720,
        scale: 1.0,
        pending_events: Vec::new(),
        resized: None,
        close_requested: false,
        init_error: None,
        time_epoch: std::time::Instant::now(),
    };

    // Create the nested window and EGL context.
    let _ = winit_el.pump_app_events(Some(Duration::from_millis(16)), &mut app);
    if let Some(err) = app.init_error.take() {
        return Err(err);
    }

    if let Some(ref egl) = app.egl {
        if egl.can_import_dmabuf() {
            let fmts = egl.query_dmabuf_formats();
            if !fmts.is_empty() {
                state.dmabuf_state = Some(DmabufState::new(&state.display_handle, fmts, 0));
            }
        }
    }

    let mode = OutputModeInfo {
        width: app.width.max(1),
        height: app.height.max(1),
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
        app.scale,
        true,
    );
    state.outputs.push(out);
    state.refresh_outputs_and_notify();
    on_ready(&mut state);

    let mut data = WinitData {
        state,
        display,
    };
    info!("Winit nested backend started ({}x{}, EGL/GLES2)", mode.width, mode.height);

    while data.state.running {
        let _ = winit_el.pump_app_events(Some(Duration::from_millis(1)), &mut app);
        if app.close_requested {
            data.state.running = false;
            break;
        }
        if let Some((w, h, sc)) = app.resized.take() {
            if let Some(out) = data.state.outputs.first_mut() {
                let m = OutputModeInfo {
                    width: w,
                    height: h,
                    refresh_mhz: 60_000,
                    preferred: true,
                };
                out.available_modes = vec![m];
                out.current_mode = Some(m);
                out.scale = sc;
            }
            data.state.refresh_outputs_and_notify();
        }
        for ev in app.pending_events.drain(..) {
            handle_input_event(&mut data.state, ev);
        }

        data.state.tick_timers();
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
        let has_capture = data.state.screencopy.pending.iter().any(|p| p.output_name == "WINIT-1")
            || data.state.image_copy.pending.iter().any(|p| p.output_name == "WINIT-1")
            || crate::protocols::drm_ext::export_pending(&data.state, "WINIT-1");
        let need_frame = data.state.output_needs_redraw(0) || has_capture;

        if need_frame {
            data.state.clear_output_redraw(0);
            if let (Some(egl), Some(renderer)) = (&app.egl, &mut app.renderer) {
                if let Err(err) = egl.make_current(app.egl_surface) {
                    warn!("winit eglMakeCurrent error: {err:?}");
                    data.state.mark_output_dirty(0);
                } else {
                    let bg = backdrop_color(0);
                    let clear = Color32F::new(bg[0], bg[1], bg[2], bg[3]);
                    renderer.bake_pending_burns(egl, &data.state.burn_animations);
                    let cursor_snapshot = if data
                        .state
                        .image_copy
                        .pending
                        .iter()
                        .any(|pending| pending.output_name == "WINIT-1")
                    {
                        let icon = data.state.cursor_icon;
                        let img = data.state.cursor_manager.get(icon);
                        Some((
                            img.buffer.bytes.to_vec(),
                            img.buffer.width.max(1) as u32,
                            img.buffer.height.max(1) as u32,
                        ))
                    } else {
                        None
                    };
                    let items = collect_output_render_items(&mut data.state, "WINIT-1", true);
                    renderer.render_items(
                        egl,
                        app.width,
                        app.height,
                        Transform::Normal,
                        clear,
                        &items,
                    );

                    // Serve screencopy if requested
                    let mut keep = Vec::new();
                    let mut take = Vec::new();
                    for p in data.state.screencopy.pending.drain(..) {
                        if p.output_name == "WINIT-1" {
                            take.push(p);
                        } else {
                            keep.push(p);
                        }
                    }
                    data.state.screencopy.pending = keep;
                    if !take.is_empty() {
                        let (pixels, rw, rh) =
                            renderer.read_pixels_xrgb(app.width, app.height, Transform::Normal);
                        let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                        for copy in take {
                            finish_screencopy(
                                copy,
                                pixels,
                                rw,
                                rh,
                                dur.as_secs(),
                                dur.subsec_nanos(),
                            );
                        }
                    }

                    let mut ic_keep = Vec::new();
                    let mut ic_take = Vec::new();
                    for p in data.state.image_copy.pending.drain(..) {
                        if p.output_name == "WINIT-1" {
                            ic_take.push(p);
                        } else {
                            ic_keep.push(p);
                        }
                    }
                    data.state.image_copy.pending = ic_keep;
                    if !ic_take.is_empty() {
                        let (cursor_bytes, cursor_w, cursor_h) =
                            cursor_snapshot.clone().unwrap_or_else(|| (Vec::new(), 1, 1));
                        let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                        let fb = if ic_take.iter().any(|p| !p.cursor) {
                            Some(renderer.read_pixels_xrgb(
                                app.width,
                                app.height,
                                Transform::Normal,
                            ))
                        } else {
                            None
                        };
                        let (fb_px, fb_w, fb_h) = match fb.as_ref() {
                            Some((pixels, w, h)) => (*pixels, *w, *h),
                            None => (&[][..], 0, 0),
                        };
                        for copy in ic_take {
                            finish_image_copy(
                                copy,
                                fb_px,
                                fb_w,
                                fb_h,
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
                        .first()
                        .map(|o| u32::try_from(o.refresh_interval().as_nanos()).unwrap_or(u32::MAX))
                        .unwrap_or(16_666_667);
                    let shown = crate::render::presented_surfaces(&items);
                    crate::protocols::feedback::present_frame(
                        &mut data.state,
                        &shown,
                        refresh_ns,
                        "WINIT-1",
                    );
                    if crate::protocols::drm_ext::export_pending(&data.state, "WINIT-1") {
                        let (pixels, pw, ph) =
                            renderer.read_pixels_xrgb(app.width, app.height, Transform::Normal);
                        crate::protocols::drm_ext::finish_exports(
                            &mut data.state,
                            "WINIT-1",
                            Some(pixels),
                            pw,
                            ph,
                        );
                    }

                    if let Err(err) = egl.swap_buffers(app.egl_surface) {
                        warn!("winit eglSwapBuffers error: {err:?}");
                    }

                    let now_msec = data.state.now_msec();
                    for s in &shown {
                        send_surface_frame_callbacks(s, now_msec);
                    }
                    if let Some(icon) = data.state.data_device_state.drag_icon() {
                        send_surface_frame_callbacks(&icon, now_msec);
                    }
                    data.state.send_layer_frame_callbacks(0, now_msec);
                    data.state.send_queued_frame_callbacks(now_msec);
                }
            }
        }
        if data.state.boot_splash {
            data.state.mark_output_dirty(0);
        }
        if data.state.snap_preview_animating_rect().is_some() {
            data.state.mark_output_dirty(0);
        }
        if data.state.has_active_burn_animations() {
            data.state.mark_output_dirty(0);
        }

        let _ = data.display.dispatch_clients(&mut data.state);
        data.state.after_dispatch();
        let _ = data.display.flush_clients();
        let wait = if data.state.output_needs_redraw(0) {
            Duration::from_millis(8)
        } else {
            data.state
                .next_timer_wait()
                .map(|d| d.min(Duration::from_millis(16)))
                .unwrap_or(Duration::from_millis(16))
        };
        event_loop.dispatch(Some(wait), &mut data)?;
    }

    Ok(())
}
