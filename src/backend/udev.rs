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
//! DRM/KMS + udev + libinput + libseat backend supporting multi-monitor setups,
//! custom modes, rotated outputs (`Transform::_90`), per-output refresh pacing,
//! live reconfiguration via `zwlr_output_manager_v1`, and `zwlr_screencopy_manager_v1`.

use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::os::unix::io::AsFd;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use calloop::EventLoop;
use drm::control::{Device as ControlDevice, Mode, ModeFlags, connector, crtc};
use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::drm::compositor::{DrmCompositor, FrameFlags};
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode};
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::{Element, RenderElement};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Frame, Offscreen, Renderer};
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent, all_gpus};
use smithay::desktop::layer_map_for_output;
use smithay::output::{Output, Subpixel};
use smithay::reexports::input::Libinput;
use smithay::utils::{DeviceFd, Point, Rectangle, Size, Transform};
use tracing::{debug, error, info, warn};
use wayland_server::Display;

use crate::input::handle_input_event;
use crate::output::layout::{
    choose_primary_output_index, logical_output_size, select_best_mode_index,
};
use crate::output::{OutputModeInfo, OutputState};
use crate::protocols::screencopy::finish_screencopy;
use crate::render::{backdrop_color, collect_output_elements};
use crate::state::GefachState;

type GefachDrmCompositor =
    DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

struct CrtcSurface {
    output_name: String,
    output_index: usize,
    output: Output,
    _connector: connector::Handle,
    _crtc: crtc::Handle,
    compositor: GefachDrmCompositor,
    pending_vblank: bool,
    last_flip: Instant,
    next_frame_due: Instant,
    current_drm_mode: Mode,
    drm_modes: Vec<Mode>,
}

struct GpuBackend {
    _node: DrmNode,
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    renderer: GlesRenderer,
    surfaces: HashMap<crtc::Handle, CrtcSurface>,
}

pub struct UdevData {
    pub state: GefachState,
    pub display: Display<GefachState>,
    pub session: LibSeatSession,
    pub libinput: Libinput,
    gpu: Option<GpuBackend>,
    pub active: bool,
}

/// Convert a DRM `Mode` to exact refresh rate in millihertz (mHz).
fn mode_refresh_mhz(mode: &Mode) -> i32 {
    let clock_khz = mode.clock() as u64;
    let htotal = mode.hsync().2 as u64;
    let vtotal = mode.vsync().2 as u64;
    if clock_khz > 0 && htotal > 0 && vtotal > 0 {
        let mut mhz = (clock_khz * 1_000_000) / (htotal * vtotal);
        if mode.flags().contains(ModeFlags::INTERLACE) {
            mhz *= 2;
        }
        return mhz as i32;
    }
    (mode.vrefresh() as i32) * 1000
}

fn connector_name(conn: &connector::Info) -> String {
    let iface = match conn.interface() {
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
    format!("{}-{}", iface, conn.interface_id())
}

fn open_gpu(
    path: &Path,
    session: &mut LibSeatSession,
    state: &mut GefachState,
) -> Result<(GpuBackend, smithay::backend::drm::DrmDeviceNotifier)> {
    use rustix::fs::OFlags;
    let fd = session
        .open(path, OFlags::RDWR | OFlags::CLOEXEC)
        .map_err(|e| anyhow::anyhow!("Failed to open DRM device {}: {e}", path.display()))?;
    let device_fd = DrmDeviceFd::new(DeviceFd::from(fd));

    let (mut drm, drm_notifier) = DrmDevice::new(device_fd.clone(), false)
        .with_context(|| format!("DrmDevice::new failed on {}", path.display()))?;
    let gbm = GbmDevice::new(device_fd.clone())
        .with_context(|| format!("GbmDevice::new failed on {}", path.display()))?;

    let node = DrmNode::from_file(device_fd.as_fd())
        .with_context(|| format!("DrmNode::from_file failed on {}", path.display()))?;

    let egl_display = unsafe { EGLDisplay::new(gbm.clone()) }
        .context("EGLDisplay::new failed (ensure Mesa libegl-mesa0/libgl1-mesa-dri installed)")?;
    let egl_ctx = EGLContext::new(&egl_display).context("EGLContext::new failed")?;
    let renderer = unsafe { GlesRenderer::new(egl_ctx) }.context("GlesRenderer::new failed")?;

    // Set up connectors and CRTCs
    let res_handles = drm.resource_handles().context("Failed to fetch DRM resource handles")?;

    let mut used_crtcs: HashSet<crtc::Handle> = HashSet::new();
    let mut surfaces: HashMap<crtc::Handle, CrtcSurface> = HashMap::new();
    let mut next_auto_x = 0i32;

    let renderer_formats = renderer.egl_context().dmabuf_render_formats().clone();
    let color_formats = [Fourcc::Xrgb8888, Fourcc::Argb8888];

    // Collect connected connectors sorted deterministically by name (Virtual-1, Virtual-2, Virtual-3)
    let mut connected: Vec<(connector::Handle, connector::Info, String)> = Vec::new();
    for &conn_h in res_handles.connectors() {
        let Ok(info) = drm.get_connector(conn_h, true) else {
            continue;
        };
        if info.state() == connector::State::Connected && !info.modes().is_empty() {
            let name = connector_name(&info);
            info!(
                "DRM connector {} connected ({} modes): {:?}",
                name,
                info.modes().len(),
                info.modes()
                    .iter()
                    .take(8)
                    .map(|m| format!(
                        "{}x{}@{:.2}",
                        m.size().0,
                        m.size().1,
                        mode_refresh_mhz(m) as f64 / 1000.0
                    ))
                    .collect::<Vec<_>>()
            );
            connected.push((conn_h, info, name));
        }
    }
    connected.sort_by(|a, b| a.2.cmp(&b.2));

    struct PreparedConnector {
        conn_h: connector::Handle,
        crtc_h: crtc::Handle,
        name: String,
        drm_modes: Vec<Mode>,
        avail_modes: Vec<OutputModeInfo>,
        selected_drm_mode: Mode,
        selected_info: OutputModeInfo,
        transform: Transform,
        scale: f64,
        explicit_primary: bool,
        explicit_pos: Option<Point<i32, smithay::utils::Logical>>,
        phys_mm: (i32, i32),
    }

    let mut prepared: Vec<PreparedConnector> = Vec::new();
    for (conn_h, conn_info, name) in connected {
        // Find a free compatible CRTC
        let mut chosen_crtc = None;
        for &enc_h in conn_info.encoders() {
            if let Ok(enc) = drm.get_encoder(enc_h) {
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

        // If the configured refresh rate wasn't reported identically by DRM, preserve exact target
        // pacing metadata only if resolution matches (DRM mode still drives hardware scanout).
        if let Some(ref cfg) = out_cfg {
            if let Some((tw, th, Some(tr))) = cfg.mode {
                if selected_info.width == tw
                    && selected_info.height == th
                    && (selected_info.refresh_mhz - tr).abs() <= 1500
                {
                    debug!(
                        "Matched connector {} to DRM mode {}x{}@{:.2}Hz (requested {:.2}Hz)",
                        name,
                        selected_info.width,
                        selected_info.height,
                        selected_info.refresh_mhz as f64 / 1000.0,
                        tr as f64 / 1000.0
                    );
                } else {
                    warn!(
                        "Connector {} closest DRM mode is {}x{}@{:.2}Hz (requested {}x{}@{:.2}Hz); using DRM mode",
                        name,
                        selected_info.width,
                        selected_info.height,
                        selected_info.refresh_mhz as f64 / 1000.0,
                        tw,
                        th,
                        tr as f64 / 1000.0
                    );
                }
            }
        }

        let transform =
            out_cfg.as_ref().map(|c| c.transform.to_smithay()).unwrap_or(Transform::Normal);
        let scale = out_cfg.as_ref().map(|c| c.scale).unwrap_or(1.0);
        let explicit_primary = out_cfg.as_ref().is_some_and(|c| c.primary);
        let explicit_pos = out_cfg.as_ref().and_then(|c| c.pos).map(Point::from);
        let phys_mm = conn_info.size().map(|(w, h)| (w as i32, h as i32)).unwrap_or((320, 180));

        used_crtcs.insert(crtc_h);
        prepared.push(PreparedConnector {
            conn_h,
            crtc_h,
            name,
            drm_modes,
            avail_modes,
            selected_drm_mode,
            selected_info,
            transform,
            scale,
            explicit_primary,
            explicit_pos,
            phys_mm,
        });
    }

    let resolutions: Vec<(i32, i32)> =
        prepared.iter().map(|p| (p.selected_info.width, p.selected_info.height)).collect();
    let explicit_primary_idx = prepared.iter().position(|p| p.explicit_primary);
    let time_nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(time_nanos);
    let random_seed = hasher.finish();
    let chosen_primary_idx =
        choose_primary_output_index(&resolutions, explicit_primary_idx, random_seed);

    let mut positions: Vec<Option<Point<i32, smithay::utils::Logical>>> =
        prepared.iter().map(|p| p.explicit_pos).collect();
    if let Some(p_idx) = chosen_primary_idx {
        if positions[p_idx].is_none() {
            positions[p_idx] = Some(Point::from((0, 0)));
        }
        if let Some(p_pos) = positions[p_idx] {
            let p_sz = logical_output_size(
                prepared[p_idx].selected_info.width,
                prepared[p_idx].selected_info.height,
                prepared[p_idx].transform,
                prepared[p_idx].scale,
            );
            next_auto_x = next_auto_x.max(p_pos.x + p_sz.w);
        }
    }
    for (idx, p) in prepared.iter().enumerate() {
        let lsz = logical_output_size(
            p.selected_info.width,
            p.selected_info.height,
            p.transform,
            p.scale,
        );
        if let Some(pos) = positions[idx] {
            next_auto_x = next_auto_x.max(pos.x + lsz.w);
        }
    }
    for (idx, p) in prepared.iter().enumerate() {
        if positions[idx].is_none() {
            let lsz = logical_output_size(
                p.selected_info.width,
                p.selected_info.height,
                p.transform,
                p.scale,
            );
            positions[idx] = Some(Point::from((next_auto_x, 0)));
            next_auto_x += lsz.w;
        }
    }

    for (idx, p) in prepared.into_iter().enumerate() {
        let primary = chosen_primary_idx == Some(idx);
        let pos = positions[idx].unwrap_or_else(|| Point::from((0, 0)));
        let PreparedConnector {
            conn_h,
            crtc_h,
            name,
            drm_modes,
            avail_modes,
            selected_drm_mode,
            selected_info,
            transform,
            scale,
            phys_mm,
            ..
        } = p;

        let drm_surface = drm
            .create_surface(crtc_h, selected_drm_mode, &[conn_h])
            .with_context(|| format!("create_surface failed for {}", name))?;

        let allocator =
            GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let exporter = GbmFramebufferExporter::new(gbm.clone(), Some(node));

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
        let output_obj = out_state.output.clone();

        let output_index = state.outputs.len();
        state.outputs.push(out_state);

        let compositor = DrmCompositor::new(
            &output_obj,
            drm_surface,
            None,
            allocator,
            exporter,
            color_formats,
            renderer_formats.clone(),
            Size::from((64, 64)),
            Some(gbm.clone()),
        )
        .map_err(|e| anyhow::anyhow!("DrmCompositor::new failed for {}: {e:?}", name))?;

        let now = Instant::now();
        info!(
            "Configured output {}: {}x{}@{:.2}Hz pos=({},{}) transform={:?} scale={} primary={}",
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
                output: output_obj,
                _connector: conn_h,
                _crtc: crtc_h,
                compositor,
                pending_vblank: false,
                last_flip: now,
                next_frame_due: now,
                current_drm_mode: selected_drm_mode,
                drm_modes,
            },
        );
    }

    // Center initial cursor on primary output.
    if let Some(pi) = state.primary_output_index() {
        let g = state.outputs[pi].logical_geometry();
        state.cursor_pos = Point::from((
            g.loc.x as f64 + g.size.w as f64 * 0.5,
            g.loc.y as f64 + g.size.h as f64 * 0.5,
        ));
    }

    state.refresh_outputs_and_notify();

    Ok((
        GpuBackend {
            _node: node,
            drm,
            gbm,
            renderer,
            surfaces,
        },
        drm_notifier,
    ))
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
        if let Some(out_state) = data.state.outputs.iter_mut().find(|o| o.name == surf.output_name)
        {
            if let Some(new_mode_info) = out_state.pending_mode_change.take() {
                if let Some(target_drm_mode) = surf.drm_modes.iter().copied().find(|m| {
                    m.size().0 as i32 == new_mode_info.width
                        && m.size().1 as i32 == new_mode_info.height
                        && (mode_refresh_mhz(m) - new_mode_info.refresh_mhz).abs() <= 1500
                }) {
                    if target_drm_mode != surf.current_drm_mode {
                        match surf.compositor.use_mode(target_drm_mode) {
                            Ok(()) => {
                                info!(
                                    "Switched DRM mode on {} to {}x{}@{:.2}Hz",
                                    surf.output_name,
                                    target_drm_mode.size().0,
                                    target_drm_mode.size().1,
                                    mode_refresh_mhz(&target_drm_mode) as f64 / 1000.0
                                );
                                surf.current_drm_mode = target_drm_mode;
                            }
                            Err(err) => {
                                warn!("Failed to switch mode on {}: {err:?}", surf.output_name);
                            }
                        }
                    }
                }
            }
            surf.compositor.reset_buffers();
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
    if surf.pending_vblank {
        return;
    }

    let now = Instant::now();
    let out_state = match data.state.outputs.get(surf.output_index) {
        Some(o) if o.enabled && o.power_on => o,
        _ => return,
    };

    let interval = out_state.refresh_interval();
    if now < surf.next_frame_due {
        return;
    }

    let output = surf.output.clone();
    let out_idx = surf.output_index;
    let out_name = surf.output_name.clone();
    let bg = backdrop_color(out_idx);
    let clear = Color32F::new(bg[0], bg[1], bg[2], bg[3]);

    // Render with FrameFlags::empty() so cursor is software-composited (rotates cleanly on Transform::_90).
    let elements = collect_output_elements(&mut data.state, &mut gpu.renderer, &output, true);

    match surf.compositor.render_frame(&mut gpu.renderer, &elements, clear, FrameFlags::empty()) {
        Ok(res) => {
            if !res.is_empty {
                match surf.compositor.queue_frame(()) {
                    Ok(()) => {
                        surf.pending_vblank = true;
                        surf.last_flip = now;
                        surf.next_frame_due = now + interval;
                    }
                    Err(err) => {
                        debug!("queue_frame error on {}: {err:?}", out_name);
                        surf.next_frame_due = now + interval;
                    }
                }
            } else {
                surf.next_frame_due = now + interval;
            }
        }
        Err(err) => {
            warn!("render_frame error on {}: {err:?}", out_name);
            surf.next_frame_due = now + Duration::from_millis(50);
        }
    }

    // Handle any pending zwlr_screencopy_frame_v1 requests targeting this output.
    let pending_copies: Vec<_> = {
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
        take
    };

    if !pending_copies.is_empty() {
        let logical = data.state.outputs[out_idx].logical_geometry();
        let rw = logical.size.w.max(1);
        let rh = logical.size.h.max(1);
        let buf_size = smithay::utils::Size::<i32, smithay::utils::Buffer>::from((rw, rh));
        if let Ok(mut tex) =
            Offscreen::<smithay::backend::renderer::gles::GlesTexture>::create_buffer(
                &mut gpu.renderer,
                Fourcc::Xrgb8888,
                buf_size,
            )
        {
            let elements_sc =
                collect_output_elements(&mut data.state, &mut gpu.renderer, &output, true);
            let region_rect = Rectangle::from_size(buf_size);
            if let Ok(mut fb) = gpu.renderer.bind(&mut tex) {
                let mut rendered_ok = false;
                if let Ok(mut frame) =
                    gpu.renderer.render(&mut fb, (rw, rh).into(), Transform::Normal)
                {
                    let _ = frame.clear(clear, &[Rectangle::from_size((rw, rh).into())]);
                    for elem in elements_sc.iter().rev() {
                        let _ = elem.draw(
                            &mut frame,
                            elem.src(),
                            elem.geometry((1.0).into()),
                            &[Rectangle::from_size((rw, rh).into())],
                            &[],
                        );
                    }
                    rendered_ok = frame.finish().is_ok();
                }
                if rendered_ok {
                    if let Ok(mapping) =
                        gpu.renderer.copy_framebuffer(&fb, region_rect, Fourcc::Xrgb8888)
                    {
                        if let Ok(slice) = gpu.renderer.map_texture(&mapping) {
                            let dur =
                                SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                            for copy in pending_copies {
                                finish_screencopy(
                                    copy,
                                    slice,
                                    rw as u32,
                                    rh as u32,
                                    dur.as_secs(),
                                    dur.subsec_nanos(),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // Send frame callbacks to mapped windows and layer surfaces on this output.
    let elapsed = data.state.clock_start.elapsed();
    for v in &data.state.views {
        v.window.send_frame(&output, elapsed, Some(interval), |_, _| Some(output.clone()));
    }
    let layer_map = layer_map_for_output(&output);
    for ls in layer_map.layers() {
        ls.send_frame(&output, elapsed, Some(interval), |_, _| Some(output.clone()));
    }
}

pub fn run_udev(
    display: Display<GefachState>,
    mut state: GefachState,
    event_loop: &mut EventLoop<'static, UdevData>,
    on_ready: impl FnOnce(&mut GefachState),
) -> Result<()> {
    let (mut session, session_notifier) =
        LibSeatSession::new().context("Failed to initialize libseat session")?;
    let seat_name = session.seat();
    info!("Opened libseat session on seat '{}'", seat_name);

    let udev_backend = UdevBackend::new(&seat_name).context("Failed to initialize udev backend")?;

    let mut libinput_context =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput_context
        .udev_assign_seat(&seat_name)
        .map_err(|_| anyhow::anyhow!("Failed to assign seat '{}' to libinput", seat_name))?;
    let libinput_backend = LibinputInputBackend::new(libinput_context.clone());

    // Locate primary DRM GPU device (prefer /dev/dri/card0 or first enumerated GPU).
    let gpus = all_gpus(&seat_name).unwrap_or_default();
    let gpu_path = gpus
        .first()
        .cloned()
        .or_else(|| udev_backend.device_list().next().map(|(_, p)| p.to_path_buf()))
        .context("No DRM GPU device found")?;
    info!("Using DRM device {}", gpu_path.display());

    let (gpu, drm_notifier) = open_gpu(&gpu_path, &mut session, &mut state)?;
    let _ = &gpu.drm;
    let _ = &gpu.gbm;
    let _ = FormatSet::default();

    on_ready(&mut state);

    let mut data = UdevData {
        state,
        display,
        session,
        libinput: libinput_context,
        gpu: Some(gpu),
        active: true,
    };

    let handle = event_loop.handle();

    // Libinput events
    handle
        .insert_source(libinput_backend, move |event, _, d| {
            handle_input_event(&mut d.state, event);
        })
        .map_err(|e| anyhow::anyhow!("libinput source error: {e}"))?;

    // DRM vblank events
    handle
        .insert_source(drm_notifier, move |event, _meta, d| match event {
            DrmEvent::VBlank(crtc_h) => {
                if let Some(ref mut gpu) = d.gpu {
                    if let Some(surf) = gpu.surfaces.get_mut(&crtc_h) {
                        surf.pending_vblank = false;
                        if let Err(err) = surf.compositor.frame_submitted() {
                            debug!("frame_submitted error on {}: {err:?}", surf.output_name);
                        }
                    }
                }
            }
            DrmEvent::Error(err) => {
                error!("DRM error event: {err:?}");
            }
        })
        .map_err(|e| anyhow::anyhow!("drm notifier error: {e}"))?;

    // Session pause/resume (VT switching)
    handle
        .insert_source(session_notifier, move |event, _, d| match event {
            SessionEvent::PauseSession => {
                info!("Session paused (VT switch away)");
                d.active = false;
                d.libinput.suspend();
                if let Some(ref mut gpu) = d.gpu {
                    gpu.drm.pause();
                }
            }
            SessionEvent::ActivateSession => {
                info!("Session resumed (VT switch back)");
                d.active = true;
                let _ = d.libinput.resume();
                if let Some(ref mut gpu) = d.gpu {
                    let _ = gpu.drm.activate(false);
                    for surf in gpu.surfaces.values_mut() {
                        surf.pending_vblank = false;
                        let _ = surf.compositor.reset_state();
                        surf.compositor.reset_buffers();
                        surf.next_frame_due = Instant::now();
                    }
                }
            }
        })
        .map_err(|e| anyhow::anyhow!("session notifier error: {e}"))?;

    // Udev hotplug watcher (logged cleanly)
    handle
        .insert_source(udev_backend, move |event, _, _d| match event {
            UdevEvent::Added {
                device_id,
                path,
            } => {
                debug!("udev device added: {} ({})", path.display(), device_id);
            }
            UdevEvent::Changed {
                device_id,
            } => {
                debug!("udev device changed: {}", device_id);
            }
            UdevEvent::Removed {
                device_id,
            } => {
                debug!("udev device removed: {}", device_id);
            }
        })
        .map_err(|e| anyhow::anyhow!("udev source error: {e}"))?;

    info!("DRM/udev event loop running");

    while data.state.running {
        // Handle requested VT switch
        if let Some(vt) = data.state.pending_vt_switch.take() {
            if let Err(err) = data.session.change_vt(vt) {
                warn!("VT switch to {} failed: {}", vt, err);
            }
        }

        if data.state.pending_reconfigure {
            data.state.pending_reconfigure = false;
            data.state.reconfigure();
        }
        handle_pending_output_reconfig(&mut data);
        data.state.tick_timers();

        // Dispatch Wayland clients
        let _ = data.display.dispatch_clients(&mut data.state);

        // Render every enabled output whose paced frame deadline has arrived
        let crtcs: Vec<crtc::Handle> =
            data.gpu.as_ref().map(|g| g.surfaces.keys().copied().collect()).unwrap_or_default();
        for crtc_h in crtcs {
            render_output_surface(&mut data, crtc_h);
        }

        let _ = data.display.flush_clients();

        // Sleep until the earliest output frame deadline (capped at 16ms for responsiveness)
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
