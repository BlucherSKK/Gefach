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
//! Direct DRM/KMS + GBM + EGL/GLES2 + libseat + udev + libinput backend.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use calloop::generic::Generic;
use calloop::{EventLoop, Interest, Mode as PollMode, PostAction};
use drm::Device as DrmDeviceTrait;
use drm::control::{
    Device as ControlDevice, Event as DrmControlEvent, Mode, ModeFlags, PageFlipFlags, connector,
    crtc, framebuffer,
};
use gbm::{
    AsRaw, BufferObject, BufferObjectFlags, Device as GbmDevice, Format as GbmFormat,
    Surface as GbmSurface,
};
use input::event::keyboard::{KeyState as LiKeyState, KeyboardEventTrait};
use input::event::pointer::{Axis as LiAxis, ButtonState as LiButtonState, PointerScrollEvent};
use input::event::{Event as LiEvent, KeyboardEvent, PointerEvent};
use input::{Libinput, LibinputInterface};
use libseat::{Device as SeatDevice, Seat, SeatEvent};
use tracing::{debug, error, info, warn};
use wayland_server::Display;

use crate::input::{AxisSource, ButtonState, InputEvent, KeyState, handle_input_event};
use crate::output::layout::select_best_mode_index;
use crate::output::{OutputModeInfo, OutputState};
use crate::protocols::screencopy::finish_screencopy;
use crate::render::egl::{EGLSurface, EglDevice};
use crate::render::gles::GlesRenderer;
use crate::render::{backdrop_color, collect_output_render_items};
use crate::state::GefachState;
use crate::types::{Color32F, Point, Subpixel, Transform};
use crate::wayland::compositor::send_surface_frame_callbacks;
use crate::wayland::dmabuf::DmabufState;

/// Shared DRM device fd wrapper implementing `AsFd`, `drm::Device`, and `drm::control::Device`.
#[derive(Debug)]
struct Card {
    file: File,
}

impl Card {
    fn from_seat_device(dev: &SeatDevice) -> Result<Self> {
        let dup_fd = unsafe { libc::dup(dev.as_fd().as_raw_fd()) };
        if dup_fd < 0 {
            return Err(std::io::Error::last_os_error()).context("dup DRM fd");
        }
        Ok(Self {
            file: unsafe { File::from_raw_fd(dup_fd) },
        })
    }
}

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl DrmDeviceTrait for Card {}
impl ControlDevice for Card {}

#[derive(Clone)]
struct SeatLibinputInterface {
    seat: Arc<Mutex<Seat>>,
    devices: Arc<Mutex<HashMap<i32, SeatDevice>>>,
}

impl LibinputInterface for SeatLibinputInterface {
    fn open_restricted(&mut self, path: &Path, _flags: i32) -> Result<OwnedFd, i32> {
        let dev = self.seat.lock().unwrap().open_device(&path).map_err(|e| e.0)?;
        let raw = dev.as_fd().as_raw_fd();
        let dup = unsafe { libc::dup(raw) };
        if dup < 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
        }
        self.devices.lock().unwrap().insert(dup, dev);
        Ok(unsafe { OwnedFd::from_raw_fd(dup) })
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        let raw = fd.as_raw_fd();
        let maybe_dev = self.devices.lock().unwrap().remove(&raw);
        if let Some(dev) = maybe_dev {
            let _ = self.seat.lock().unwrap().close_device(dev);
        }
        drop(fd);
    }
}

struct FrontBuffer {
    bo: BufferObject<()>,
    fb: framebuffer::Handle,
}

struct CrtcSurface {
    output_name: String,
    output_index: usize,
    connector: connector::Handle,
    crtc: crtc::Handle,
    gbm_surface: GbmSurface<()>,
    egl_surface: EGLSurface,
    current_mode: Mode,
    drm_modes: Vec<Mode>,
    width: i32,
    height: i32,
    transform: Transform,
    current_front: Option<FrontBuffer>,
    pending_front: Option<FrontBuffer>,
    pending_vblank: bool,
    needs_modeset: bool,
    next_frame_due: Instant,
}

struct GpuBackend {
    card: Arc<Card>,
    _seat_dev: SeatDevice,
    gbm: GbmDevice<Arc<Card>>,
    egl: EglDevice,
    renderer: GlesRenderer,
    surfaces: HashMap<crtc::Handle, CrtcSurface>,
}

impl Drop for GpuBackend {
    fn drop(&mut self) {
        for surf in self.surfaces.values_mut() {
            if let Some(fb) = surf.pending_front.take() {
                let _ = self.card.destroy_framebuffer(fb.fb);
                drop(fb.bo);
            }
            if let Some(fb) = surf.current_front.take() {
                let _ = self.card.destroy_framebuffer(fb.fb);
                drop(fb.bo);
            }
            self.egl.destroy_surface(surf.egl_surface);
        }
    }
}

pub struct UdevData {
    pub state: GefachState,
    pub display: Display<GefachState>,
    seat: Arc<Mutex<Seat>>,
    libinput: Libinput,
    gpu: Option<GpuBackend>,
    active: bool,
    pending_pause: Arc<Mutex<Option<bool>>>,
}

fn mode_refresh_mhz(mode: &Mode) -> i32 {
    let clock_khz = mode.clock() as u64;
    let htotal = mode.hsync().2 as u64;
    let vtotal = mode.vsync().2 as u64;
    if clock_khz > 0 && htotal > 0 && vtotal > 0 {
        let mut num = clock_khz * 1_000_000;
        let den = htotal * vtotal;
        if mode.flags().contains(ModeFlags::INTERLACE) {
            num *= 2;
        }
        ((num + den / 2) / den) as i32
    } else {
        (mode.vrefresh().max(1) * 1000) as i32
    }
}

fn connector_name(info: &connector::Info) -> String {
    let prefix = match info.interface() {
        connector::Interface::VGA => "VGA",
        connector::Interface::DVII => "DVI-I",
        connector::Interface::DVID => "DVI-D",
        connector::Interface::DVIA => "DVI-A",
        connector::Interface::Composite => "Composite",
        connector::Interface::SVideo => "SVIDEO",
        connector::Interface::LVDS => "LVDS",
        connector::Interface::Component => "Component",
        connector::Interface::NinePinDIN => "DIN",
        connector::Interface::DisplayPort => "DP",
        connector::Interface::HDMIA => "HDMI-A",
        connector::Interface::HDMIB => "HDMI-B",
        connector::Interface::TV => "TV",
        connector::Interface::EmbeddedDisplayPort => "eDP",
        connector::Interface::Virtual => "Virtual",
        connector::Interface::DSI => "DSI",
        connector::Interface::DPI => "DPI",
        connector::Interface::Writeback => "Writeback",
        connector::Interface::SPI => "SPI",
        connector::Interface::USB => "USB",
        _ => "Unknown",
    };
    format!("{}-{}", prefix, info.interface_id())
}

fn discover_drm_cards() -> Vec<PathBuf> {
    let mut cards = Vec::new();
    if let Ok(mut enumerator) = udev::Enumerator::new() {
        let _ = enumerator.match_subsystem("drm");
        if let Ok(devices) = enumerator.scan_devices() {
            for dev in devices {
                if let Some(node) = dev.devnode() {
                    let fname = node.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if fname.starts_with("card") && !fname.contains('-') {
                        cards.push(node.to_path_buf());
                    }
                }
            }
        }
    }
    cards.sort();
    cards
}

fn create_gbm_and_egl_surface(
    gbm: &GbmDevice<Arc<Card>>,
    egl: &EglDevice,
    w: u32,
    h: u32,
) -> Result<(GbmSurface<()>, EGLSurface)> {
    let gbm_surf = gbm
        .create_surface::<()>(
            w.max(1),
            h.max(1),
            egl.gbm_format,
            BufferObjectFlags::SCANOUT | BufferObjectFlags::RENDERING,
        )
        .context("gbm create_surface failed")?;
    let egl_surf = egl.create_window_surface(gbm_surf.as_raw_mut() as usize)?;
    Ok((gbm_surf, egl_surf))
}

fn open_gpu(path: &Path, seat: &Arc<Mutex<Seat>>, state: &mut GefachState) -> Result<GpuBackend> {
    let seat_dev = seat
        .lock()
        .unwrap()
        .open_device(&path)
        .map_err(|e| anyhow::anyhow!("libseat open_device({}) failed: {e}", path.display()))?;
    let card = Arc::new(Card::from_seat_device(&seat_dev)?);
    let gbm = GbmDevice::new(card.clone()).context("GbmDevice::new failed")?;
    let egl = EglDevice::from_gbm(gbm.as_raw_mut().cast())?;

    // Register DMA-BUF global before initializing the first client if supported.
    if egl.can_import_dmabuf() {
        let fmts = egl.query_dmabuf_formats();
        if !fmts.is_empty() {
            state.dmabuf_state = Some(DmabufState::new(&state.display_handle, fmts, 0));
        }
    }

    let res_handles = card.resource_handles().context("Failed to fetch DRM resource handles")?;
    let mut used_crtcs: HashSet<crtc::Handle> = HashSet::new();
    let mut surfaces: HashMap<crtc::Handle, CrtcSurface> = HashMap::new();
    let mut next_auto_x = 0i32;

    let mut connected: Vec<(connector::Handle, connector::Info, String)> = Vec::new();
    for &conn_h in res_handles.connectors() {
        let Ok(info) = card.get_connector(conn_h, true) else {
            continue;
        };
        if info.state() == connector::State::Connected && !info.modes().is_empty() {
            let cname = connector_name(&info);
            connected.push((conn_h, info, cname));
        }
    }
    connected.sort_by(|a, b| a.2.cmp(&b.2));

    let mut first_egl_surface: EGLSurface = std::ptr::null_mut();

    for (idx, (conn_h, conn_info, name)) in connected.into_iter().enumerate() {
        let mut chosen_crtc = None;
        for &enc_h in conn_info.encoders() {
            if let Ok(enc) = card.get_encoder(enc_h) {
                for crtc_h in res_handles.filter_crtcs(enc.possible_crtcs()) {
                    if !used_crtcs.contains(&crtc_h) {
                        chosen_crtc = Some(crtc_h);
                        break;
                    }
                }
            }
            if chosen_crtc.is_some() {
                break;
            }
        }
        let Some(crtc_h) = chosen_crtc else {
            warn!("No free CRTC for connector {}", name);
            continue;
        };

        let drm_modes: Vec<Mode> = conn_info.modes().to_vec();
        let avail_modes: Vec<OutputModeInfo> = drm_modes
            .iter()
            .map(|m| OutputModeInfo {
                width: m.size().0 as i32,
                height: m.size().1 as i32,
                refresh_mhz: mode_refresh_mhz(m),
                preferred: m.mode_type().contains(drm::control::ModeTypeFlags::PREFERRED),
            })
            .collect();

        let out_cfg = state.rc.output_config_for(&name).cloned();
        let modes_tuple: Vec<(i32, i32, i32, bool)> =
            avail_modes.iter().map(|m| (m.width, m.height, m.refresh_mhz, m.preferred)).collect();

        let mode_idx = if let Some(ref cfg) = out_cfg {
            if let Some((tw, th, tr)) = cfg.mode {
                select_best_mode_index(&modes_tuple, tw, th, tr)
                    .or_else(|| avail_modes.iter().position(|m| m.preferred))
                    .unwrap_or(0)
            } else {
                avail_modes.iter().position(|m| m.preferred).unwrap_or(0)
            }
        } else {
            avail_modes.iter().position(|m| m.preferred).unwrap_or(0)
        };

        let selected_drm_mode = drm_modes[mode_idx];
        let selected_info = avail_modes[mode_idx];
        let transform =
            out_cfg.as_ref().map(|c| c.transform.to_transform()).unwrap_or(Transform::Normal);
        let scale = out_cfg.as_ref().map(|c| c.scale).unwrap_or(1.0);
        let primary = out_cfg.as_ref().map(|c| c.primary).unwrap_or(idx == 0);
        let pos = out_cfg
            .as_ref()
            .and_then(|c| c.pos)
            .map(Point::from)
            .unwrap_or_else(|| Point::from((next_auto_x, 0)));
        let phys_mm = conn_info.size().map(|(w, h)| (w as i32, h as i32)).unwrap_or((320, 180));

        let (gbm_surface, egl_surface) = create_gbm_and_egl_surface(
            &gbm,
            &egl,
            selected_info.width as u32,
            selected_info.height as u32,
        )?;
        if first_egl_surface.is_null() {
            first_egl_surface = egl_surface;
        }

        let out_state = OutputState::new(
            &state.display_handle,
            name.clone(),
            format!("DRM {}", name),
            phys_mm,
            Subpixel::Unknown,
            avail_modes,
            selected_info,
            pos,
            transform,
            scale,
            primary,
        );
        let logical_size = out_state.logical_geometry().size;
        next_auto_x = next_auto_x.max(pos.x + logical_size.w);
        let output_index = state.outputs.len();
        state.outputs.push(out_state);
        used_crtcs.insert(crtc_h);

        info!(
            "Configured DRM output {}: {}x{}@{:.2}Hz pos=({},{}) transform={} scale={} primary={}",
            name,
            selected_info.width,
            selected_info.height,
            selected_info.refresh_mhz as f64 / 1000.0,
            pos.x,
            pos.y,
            transform,
            scale,
            primary
        );

        surfaces.insert(
            crtc_h,
            CrtcSurface {
                output_name: name,
                output_index,
                connector: conn_h,
                crtc: crtc_h,
                gbm_surface,
                egl_surface,
                current_mode: selected_drm_mode,
                drm_modes,
                width: selected_info.width,
                height: selected_info.height,
                transform,
                current_front: None,
                pending_front: None,
                pending_vblank: false,
                needs_modeset: true,
                next_frame_due: Instant::now(),
            },
        );
    }

    if first_egl_surface.is_null() {
        anyhow::bail!("No connected DRM outputs found on {}", path.display());
    }
    egl.make_current(first_egl_surface)?;
    let renderer = GlesRenderer::new()?;

    if let Some(pi) = state.primary_output_index() {
        let g = state.outputs[pi].logical_geometry();
        state.cursor_pos = Point::new(
            g.loc.x as f64 + g.size.w as f64 * 0.5,
            g.loc.y as f64 + g.size.h as f64 * 0.5,
        );
    }
    state.refresh_outputs_and_notify();

    Ok(GpuBackend {
        card,
        _seat_dev: seat_dev,
        gbm,
        egl,
        renderer,
        surfaces,
    })
}

fn handle_pending_output_reconfig(data: &mut UdevData) {
    if !data.state.pending_output_reconfig {
        return;
    }
    data.state.pending_output_reconfig = false;
    let Some(ref mut gpu) = data.gpu else {
        return;
    };
    for surf in gpu.surfaces.values_mut() {
        let Some(out_state) = data.state.outputs.get_mut(surf.output_index) else {
            continue;
        };
        surf.transform = out_state.transform;
        if let Some(new_mode_info) = out_state.pending_mode_change.take() {
            let modes_tuple: Vec<(i32, i32, i32, bool)> = surf
                .drm_modes
                .iter()
                .map(|m| (m.size().0 as i32, m.size().1 as i32, mode_refresh_mhz(m), false))
                .collect();
            if let Some(mi) = select_best_mode_index(
                &modes_tuple,
                new_mode_info.width,
                new_mode_info.height,
                Some(new_mode_info.refresh_mhz),
            ) {
                let drm_mode = surf.drm_modes[mi];
                let w = drm_mode.size().0 as i32;
                let h = drm_mode.size().1 as i32;
                if drm_mode == surf.current_mode && w == surf.width && h == surf.height {
                    continue;
                }
                if let Ok((new_gbm, new_egl)) =
                    create_gbm_and_egl_surface(&gpu.gbm, &gpu.egl, w as u32, h as u32)
                {
                    let _ = gpu.egl.make_current(new_egl);
                    if let Some(fb) = surf.pending_front.take() {
                        let _ = gpu.card.destroy_framebuffer(fb.fb);
                    }
                    if let Some(fb) = surf.current_front.take() {
                        let _ = gpu.card.destroy_framebuffer(fb.fb);
                    }
                    gpu.egl.destroy_surface(surf.egl_surface);
                    surf.gbm_surface = new_gbm;
                    surf.egl_surface = new_egl;
                    surf.current_mode = drm_mode;
                    surf.width = w;
                    surf.height = h;
                    surf.pending_vblank = false;
                    surf.needs_modeset = true;
                }
            }
            surf.next_frame_due = Instant::now();
        }
    }
}

fn render_output_surface(data: &mut UdevData, crtc_h: crtc::Handle) {
    if !data.active {
        return;
    }
    let Some(ref mut gpu) = data.gpu else {
        return;
    };
    let Some(surf) = gpu.surfaces.get_mut(&crtc_h) else {
        return;
    };
    let now = Instant::now();
    if surf.pending_vblank || now < surf.next_frame_due {
        return;
    }

    let interval = data
        .state
        .outputs
        .get(surf.output_index)
        .map(|o| o.refresh_interval())
        .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 60.0));

    let out_idx = surf.output_index;
    let out_name = surf.output_name.clone();
    let bg = backdrop_color(out_idx);
    let clear = Color32F::new(bg[0], bg[1], bg[2], bg[3]);

    if let Err(err) = gpu.egl.make_current(surf.egl_surface) {
        warn!("DRM eglMakeCurrent failed for {}: {err:?}", out_name);
        surf.next_frame_due = now + Duration::from_millis(50);
        return;
    }

    let items = collect_output_render_items(&mut data.state, &out_name, true);
    gpu.renderer.render_items(&gpu.egl, surf.width, surf.height, surf.transform, clear, &items);

    // Fulfill any pending screencopy requests targeting this output.
    let mut keep = Vec::new();
    let mut take = Vec::new();
    for p in data.state.screencopy.pending.drain(..) {
        if p.output_name == out_name {
            take.push(p);
        } else {
            keep.push(p);
        }
    }
    data.state.screencopy.pending = keep;
    if !take.is_empty() {
        let (pixels, out_w, out_h) =
            gpu.renderer.read_pixels_xrgb(surf.width, surf.height, surf.transform);
        let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        for copy in take {
            finish_screencopy(copy, &pixels, out_w, out_h, dur.as_secs(), dur.subsec_nanos());
        }
    }

    if let Err(err) = gpu.egl.swap_buffers(surf.egl_surface) {
        warn!("DRM eglSwapBuffers failed for {}: {err:?}", out_name);
        surf.next_frame_due = now + Duration::from_millis(50);
        return;
    }

    let bo = match unsafe { surf.gbm_surface.lock_front_buffer() } {
        Ok(b) => b,
        Err(err) => {
            debug!("lock_front_buffer failed on {}: {err:?}", out_name);
            surf.next_frame_due = now + interval;
            return;
        }
    };

    let depth = if gpu.egl.gbm_format == GbmFormat::Argb8888 {
        32
    } else {
        24
    };
    let fb = match gpu.card.add_framebuffer(&bo, depth, 32).or_else(|e| {
        if depth == 32 {
            gpu.card.add_framebuffer(&bo, 24, 32)
        } else {
            Err(e)
        }
    }) {
        Ok(h) => h,
        Err(err) => {
            warn!("add_framebuffer failed on {}: {err:?}", out_name);
            drop(bo);
            surf.next_frame_due = now + Duration::from_millis(50);
            return;
        }
    };

    if surf.needs_modeset {
        match gpu.card.set_crtc(
            surf.crtc,
            Some(fb),
            (0, 0),
            &[surf.connector],
            Some(surf.current_mode),
        ) {
            Ok(()) => {
                if let Some(old) = surf.current_front.replace(FrontBuffer {
                    bo,
                    fb,
                }) {
                    let _ = gpu.card.destroy_framebuffer(old.fb);
                }
                surf.needs_modeset = false;
                surf.next_frame_due = now + interval;
            }
            Err(err) => {
                warn!("set_crtc failed on {}: {err:?}", out_name);
                let _ = gpu.card.destroy_framebuffer(fb);
                drop(bo);
                surf.next_frame_due = now + Duration::from_millis(100);
            }
        }
    } else {
        match gpu.card.page_flip(surf.crtc, fb, PageFlipFlags::EVENT, None) {
            Ok(()) => {
                surf.pending_front = Some(FrontBuffer {
                    bo,
                    fb,
                });
                surf.pending_vblank = true;
                surf.next_frame_due = now + interval;
            }
            Err(err) => {
                debug!("page_flip failed on {}: {err:?}", out_name);
                let _ = gpu.card.destroy_framebuffer(fb);
                drop(bo);
                surf.next_frame_due = now + interval;
            }
        }
    }

    let now_msec = data.state.now_msec();
    let views: Vec<_> = data.state.views.iter().map(|v| v.toplevel.wl_surface()).collect();
    for s in views {
        send_surface_frame_callbacks(&s, now_msec);
    }
    if let Some(out) = data.state.outputs.get(out_idx) {
        for ls in out.layer_map.layers() {
            ls.send_frame(now_msec);
        }
    }
}

fn dispatch_libinput_events(data: &mut UdevData) {
    let _ = data.libinput.dispatch();
    while let Some(ev) = data.libinput.next() {
        let now = data.state.now_msec();
        match ev {
            LiEvent::Keyboard(KeyboardEvent::Key(k)) => {
                let st = match k.key_state() {
                    LiKeyState::Pressed => KeyState::Pressed,
                    LiKeyState::Released => KeyState::Released,
                };
                handle_input_event(
                    &mut data.state,
                    InputEvent::Keyboard {
                        keycode: k.key(),
                        state: st,
                        time_msec: now,
                    },
                );
            }
            LiEvent::Pointer(PointerEvent::Motion(m)) => {
                handle_input_event(
                    &mut data.state,
                    InputEvent::PointerMotion {
                        dx: m.dx(),
                        dy: m.dy(),
                        time_msec: now,
                    },
                );
            }
            LiEvent::Pointer(PointerEvent::MotionAbsolute(m)) => {
                handle_input_event(
                    &mut data.state,
                    InputEvent::PointerMotionAbsolute {
                        norm_x: m.absolute_x_transformed(1),
                        norm_y: m.absolute_y_transformed(1),
                        time_msec: now,
                    },
                );
            }
            LiEvent::Pointer(PointerEvent::Button(b)) => {
                let st = match b.button_state() {
                    LiButtonState::Pressed => ButtonState::Pressed,
                    LiButtonState::Released => ButtonState::Released,
                };
                handle_input_event(
                    &mut data.state,
                    InputEvent::PointerButton {
                        button_code: b.button(),
                        state: st,
                        time_msec: now,
                    },
                );
            }
            LiEvent::Pointer(PointerEvent::ScrollWheel(s)) => {
                let h = s.scroll_value(LiAxis::Horizontal);
                let v = s.scroll_value(LiAxis::Vertical);
                let hv = s.scroll_value_v120(LiAxis::Horizontal) as i32;
                let vv = s.scroll_value_v120(LiAxis::Vertical) as i32;
                handle_input_event(
                    &mut data.state,
                    InputEvent::PointerAxis {
                        horizontal: h,
                        vertical: v,
                        horizontal_v120: (hv != 0).then_some(hv),
                        vertical_v120: (vv != 0).then_some(vv),
                        source: AxisSource::Wheel,
                        time_msec: now,
                    },
                );
            }
            LiEvent::Pointer(PointerEvent::ScrollFinger(s)) => {
                handle_input_event(
                    &mut data.state,
                    InputEvent::PointerAxis {
                        horizontal: s.scroll_value(LiAxis::Horizontal),
                        vertical: s.scroll_value(LiAxis::Vertical),
                        horizontal_v120: None,
                        vertical_v120: None,
                        source: AxisSource::Finger,
                        time_msec: now,
                    },
                );
            }
            _ => {}
        }
    }
}

pub fn run_udev(
    display: Display<GefachState>,
    mut state: GefachState,
    event_loop: &mut EventLoop<'static, UdevData>,
    on_ready: impl FnOnce(&mut GefachState),
) -> Result<()> {
    let pending_pause = Arc::new(Mutex::new(None));
    let pause_flag = pending_pause.clone();
    let seat_raw = Seat::open(move |_seat, event| match event {
        SeatEvent::Enable => {
            *pause_flag.lock().unwrap() = Some(false);
        }
        SeatEvent::Disable => {
            *pause_flag.lock().unwrap() = Some(true);
        }
    })
    .map_err(|e| anyhow::anyhow!("Failed to open libseat session: {e}"))?;
    let seat = Arc::new(Mutex::new(seat_raw));
    let seat_name = seat.lock().unwrap().name().to_string();
    info!("Opened libseat session on seat '{}'", seat_name);

    let iface = SeatLibinputInterface {
        seat: seat.clone(),
        devices: Arc::new(Mutex::new(HashMap::new())),
    };
    let mut libinput = Libinput::new_with_udev(iface);
    libinput
        .udev_assign_seat(&seat_name)
        .map_err(|_| anyhow::anyhow!("Failed to assign seat '{}' to libinput", seat_name))?;

    let cards = discover_drm_cards();
    let gpu_path = cards.first().cloned().context("No DRM GPU device found in /dev/dri")?;
    info!("Using DRM device {} (custom GBM/EGL/GLES2 stack)", gpu_path.display());

    let gpu = open_gpu(&gpu_path, &seat, &mut state)?;
    on_ready(&mut state);

    let drm_dup = unsafe { libc::dup(gpu.card.as_fd().as_raw_fd()) };
    let drm_poll_file = unsafe { File::from_raw_fd(drm_dup) };
    let li_dup = unsafe { libc::dup(libinput.as_raw_fd()) };
    let li_poll_file = unsafe { File::from_raw_fd(li_dup) };

    let mut data = UdevData {
        state,
        display,
        seat,
        libinput,
        gpu: Some(gpu),
        active: true,
        pending_pause,
    };

    let handle = event_loop.handle();
    handle
        .insert_source(
            Generic::new(li_poll_file, Interest::READ, PollMode::Level),
            |_, _, d: &mut UdevData| {
                dispatch_libinput_events(d);
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| anyhow::anyhow!("libinput source error: {e}"))?;

    handle
        .insert_source(
            Generic::new(drm_poll_file, Interest::READ, PollMode::Level),
            |_, _, d: &mut UdevData| {
                if let Some(ref mut gpu) = d.gpu {
                    match gpu.card.receive_events() {
                        Ok(events) => {
                            for ev in events {
                                if let DrmControlEvent::PageFlip(pf) = ev {
                                    if let Some(surf) = gpu.surfaces.get_mut(&pf.crtc) {
                                        surf.pending_vblank = false;
                                        if let Some(new_front) = surf.pending_front.take() {
                                            if let Some(old) = surf.current_front.replace(new_front)
                                            {
                                                let _ = gpu.card.destroy_framebuffer(old.fb);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => error!("DRM receive_events error: {err:?}"),
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| anyhow::anyhow!("drm event source error: {e}"))?;

    info!("DRM/KMS event loop running");

    while data.state.running {
        let _ = data.seat.lock().unwrap().dispatch(0);
        if let Some(pause) = data.pending_pause.lock().unwrap().take() {
            if pause && data.active {
                info!("Session paused (VT switch away)");
                data.active = false;
                data.libinput.suspend();
                let _ = data.seat.lock().unwrap().disable();
            } else if !pause && !data.active {
                info!("Session resumed (VT switch back)");
                data.active = true;
                let _ = data.libinput.resume();
                if let Some(ref mut gpu) = data.gpu {
                    for surf in gpu.surfaces.values_mut() {
                        surf.pending_vblank = false;
                        surf.needs_modeset = true;
                        surf.next_frame_due = Instant::now();
                    }
                }
            }
        }

        if let Some(vt) = data.state.pending_vt_switch.take() {
            if let Err(err) = data.seat.lock().unwrap().switch_session(vt) {
                warn!("VT switch to {} failed: {}", vt, err);
            }
        }

        if data.state.pending_reconfigure {
            data.state.pending_reconfigure = false;
            data.state.reconfigure();
        }
        handle_pending_output_reconfig(&mut data);
        data.state.tick_timers();

        let _ = data.display.dispatch_clients(&mut data.state);

        let crtcs: Vec<crtc::Handle> =
            data.gpu.as_ref().map(|g| g.surfaces.keys().copied().collect()).unwrap_or_default();
        for crtc_h in crtcs {
            render_output_surface(&mut data, crtc_h);
        }

        let _ = data.display.flush_clients();

        let now = Instant::now();
        let next_wait = data
            .gpu
            .as_ref()
            .and_then(|g| {
                g.surfaces.values().map(|s| s.next_frame_due.saturating_duration_since(now)).min()
            })
            .unwrap_or_else(|| Duration::from_millis(8))
            .clamp(Duration::from_millis(1), Duration::from_millis(16));

        event_loop.dispatch(Some(next_wait), &mut data)?;
    }

    Ok(())
}
