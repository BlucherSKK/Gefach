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
use std::os::unix::fs::MetadataExt;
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
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Display, Resource};

use crate::config::rcxml::OutputConfig;
use crate::input::{AxisSource, ButtonState, InputEvent, KeyState, handle_input_event};
use crate::output::layout::select_best_mode_index;
use crate::output::{OutputModeInfo, OutputState};
use crate::protocols::image_copy_capture::finish_image_copy;
use crate::protocols::screencopy::finish_screencopy;
use crate::render::egl::{EGLSurface, EglDevice};
use crate::render::gles::GlesRenderer;
use crate::render::{RenderItem, backdrop_color, collect_output_render_items};
use crate::state::GefachState;
use crate::types::{Color32F, Logical, Point, Rectangle, Subpixel, Transform};
use crate::wayland::compositor::{SurfaceData, send_surface_frame_callbacks};
use crate::wayland::dmabuf::{DmabufData, DmabufState};
use crate::wayland::shm::BufferData;

/// Shared DRM device fd wrapper implementing `AsFd`, `drm::Device`, and `drm::control::Device`.
#[derive(Debug)]
struct Card {
    file: File,
}

impl Card {
    fn from_seat_device(dev: &SeatDevice) -> Result<Self> {
        let dup_fd = dup_cloexec(dev.as_fd().as_raw_fd());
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

fn dup_cloexec(fd: i32) -> i32 {
    unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) }
}

#[derive(Clone)]
struct SeatLibinputInterface {
    seat: Arc<Mutex<Seat>>,
    devices: Arc<Mutex<HashMap<i32, SeatDevice>>>,
}

impl LibinputInterface for SeatLibinputInterface {
    fn open_restricted(&mut self, path: &Path, _flags: i32) -> Result<OwnedFd, i32> {
        let dev = self.seat.lock().unwrap().open_device(&path).map_err(|e| e.0)?;
        let raw = dev.as_fd().as_raw_fd();
        let dup = dup_cloexec(raw);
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
    _bo: BufferObject<()>,
    _fb: framebuffer::Handle,
}

/// Keep a timed-out retired scanout buffer alive this long before dropping it.
const RETIRED_FRONT_GRACE: Duration = Duration::from_millis(250);
/// Warn when the main loop is delayed by CPU starvation or a slow operation.
const MAIN_LOOP_STALL: Duration = Duration::from_millis(50);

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
    fb_cache: HashMap<usize, framebuffer::Handle>,
    current_front: Option<FrontBuffer>,
    pending_front: Option<FrontBuffer>,
    /// Old scanout buffers kept until a confirmed flip or grace deadline.
    retired_fronts: Vec<(FrontBuffer, Instant)>,
    /// Last time a missing page-flip event was logged for this output.
    last_flip_timeout_log: Option<Instant>,
    pending_vblank: bool,
    /// When `pending_vblank` was set. A missing page-flip event must not park
    /// the output: Electron stops painting if the frame callback never arrives.
    vblank_since: Option<Instant>,
    needs_modeset: bool,
    next_frame_due: Instant,
    /// Connector property `VRR_ENABLED`, when the driver exposes it.
    vrr_prop: Option<drm::control::property::Handle>,
    /// Last value successfully written, or the value read at modeset.
    vrr_on: bool,
    /// This session has turned adaptive sync on. A leftover property that we
    /// only switch off at startup does not send a notification.
    vrr_session_on: bool,
}

fn page_flip_deadline(started: Instant, interval: Duration) -> Instant {
    started + interval * 3 + Duration::from_millis(40)
}

struct GpuBackend {
    path: PathBuf,
    surfaces: HashMap<crtc::Handle, CrtcSurface>,
    renderer: GlesRenderer,
    egl: EglDevice,
    gbm: GbmDevice<Arc<Card>>,
    card: Arc<Card>,
    _seat_dev: SeatDevice,
}

impl Drop for GpuBackend {
    fn drop(&mut self) {
        if let Some(egl_surf) = self.surfaces.values().next().map(|s| s.egl_surface) {
            if self.egl.make_current(egl_surf).is_ok() {
                self.renderer.cleanup(&self.egl);
            }
        }
        for surf in self.surfaces.values_mut() {
            let cur_fb = surf.current_front.take();
            let pend_fb = surf.pending_front.take();
            let retired = std::mem::take(&mut surf.retired_fronts);
            drop(retired);
            drop(pend_fb);
            drop(cur_fb);
            for (_, fb) in surf.fb_cache.drain() {
                let _ = self.card.destroy_framebuffer(fb);
            }
            self.egl.destroy_surface(surf.egl_surface);
        }
        // Drop every GbmSurface while self.gbm is still alive.
        self.surfaces.clear();
    }
}

pub struct UdevData {
    pub state: GefachState,
    pub display: Display<GefachState>,
    seat: Arc<Mutex<Seat>>,
    libinput: Libinput,
    /// Live devices so a Reconfigure can apply `<libinput>` again.
    input_devices: Vec<input::Device>,
    gpus: Vec<GpuBackend>,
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

fn parse_drm_device_list(raw: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for part in raw.split(':') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = PathBuf::from(trimmed);
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

fn card_numeric_index(path: &Path) -> Option<u32> {
    let fname = path.file_name()?.to_str()?;
    let num = fname.strip_prefix("card")?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    num.parse::<u32>().ok()
}

fn is_boot_vga_sysfs(path: &Path) -> bool {
    let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let sysfs = PathBuf::from("/sys/class/drm").join(fname).join("device/boot_vga");
    std::fs::read_to_string(sysfs).is_ok_and(|s| s.trim() == "1")
}

fn sort_drm_cards_with<F>(cards: &mut [PathBuf], mut is_boot_vga: F)
where
    F: FnMut(&Path) -> bool,
{
    let mut boot_map: HashMap<PathBuf, bool> = HashMap::with_capacity(cards.len());
    for card in cards.iter() {
        boot_map.insert(card.clone(), is_boot_vga(card));
    }
    cards.sort_by(|a, b| {
        let a_boot = boot_map.get(a).copied().unwrap_or(false);
        let b_boot = boot_map.get(b).copied().unwrap_or(false);
        (!a_boot, card_numeric_index(a).unwrap_or(u32::MAX), a.as_os_str()).cmp(&(
            !b_boot,
            card_numeric_index(b).unwrap_or(u32::MAX),
            b.as_os_str(),
        ))
    });
}

fn discover_drm_cards() -> Vec<PathBuf> {
    for var in ["GEFACH_DRM_DEVICE", "WLR_DRM_DEVICES"] {
        if let Ok(raw) = std::env::var(var) {
            let parsed = parse_drm_device_list(&raw);
            if !parsed.is_empty() {
                let joined =
                    parsed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
                info!("Using DRM device list from {var}: {joined}");
                return parsed;
            }
        }
    }

    let mut cards = Vec::new();
    if let Ok(mut enumerator) = udev::Enumerator::new() {
        let _ = enumerator.match_subsystem("drm");
        if let Ok(devices) = enumerator.scan_devices() {
            for dev in devices {
                if let Some(node) = dev.devnode() {
                    if card_numeric_index(node).is_some() {
                        let path = node.to_path_buf();
                        if !cards.contains(&path) {
                            cards.push(path);
                        }
                    }
                }
            }
        }
    }
    if cards.is_empty() {
        if let Ok(entries) = std::fs::read_dir("/dev/dri") {
            for entry in entries.flatten() {
                let path = entry.path();
                if card_numeric_index(&path).is_some() && !cards.contains(&path) {
                    cards.push(path);
                }
            }
        }
    }
    sort_drm_cards_with(&mut cards, is_boot_vga_sysfs);
    cards
}

fn unique_output_name(base_name: &str, card_path: &Path, existing: &[&str]) -> String {
    if !existing.iter().any(|&n| n == base_name) {
        return base_name.to_string();
    }
    let card_tag = card_path.file_name().and_then(|s| s.to_str()).unwrap_or("gpu");
    let candidate = format!("{card_tag}-{base_name}");
    if !existing.iter().any(|&n| n == candidate) {
        return candidate;
    }
    let mut suffix = 2u32;
    loop {
        let numbered = format!("{candidate}-{suffix}");
        if !existing.iter().any(|&n| n == numbered) {
            return numbered;
        }
        suffix += 1;
    }
}

struct StagedOutput {
    conn_h: connector::Handle,
    crtc_h: crtc::Handle,
    name: String,
    drm_modes: Vec<Mode>,
    avail_modes: Vec<OutputModeInfo>,
    selected_drm_mode: Mode,
    selected_info: OutputModeInfo,
    out_cfg: Option<OutputConfig>,
    transform: Transform,
    scale: f64,
    phys_mm: (i32, i32),
    gbm_surface: GbmSurface<()>,
    egl_surface: EGLSurface,
}

fn close_seat_device(seat: &Arc<Mutex<Seat>>, seat_dev: SeatDevice) {
    let raw = seat_dev.as_fd().as_raw_fd();
    if let Err(err) = seat.lock().unwrap().close_device(seat_dev) {
        warn!("libseat close_device failed ({err}); closing leftover DRM fd {raw}");
        unsafe {
            libc::close(raw);
        }
    }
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

fn open_gpu(
    path: &Path,
    seat: &Arc<Mutex<Seat>>,
    state: &mut GefachState,
    next_auto_x: &mut i32,
) -> Result<Option<GpuBackend>> {
    let seat_dev = seat
        .lock()
        .unwrap()
        .open_device(&path)
        .map_err(|e| anyhow::anyhow!("libseat open_device({}) failed: {e}", path.display()))?;
    let card = match Card::from_seat_device(&seat_dev) {
        Ok(c) => Arc::new(c),
        Err(err) => {
            close_seat_device(seat, seat_dev);
            return Err(err);
        }
    };

    let res_handles = match card.resource_handles().context("Failed to fetch DRM resource handles")
    {
        Ok(r) => r,
        Err(err) => {
            drop(card);
            close_seat_device(seat, seat_dev);
            return Err(err);
        }
    };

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

    if connected.is_empty() {
        info!("Skipping DRM device {}: no connected outputs", path.display());
        drop(card);
        close_seat_device(seat, seat_dev);
        return Ok(None);
    }

    let gbm = match GbmDevice::new(card.clone()).context("GbmDevice::new failed") {
        Ok(g) => g,
        Err(err) => {
            drop(card);
            close_seat_device(seat, seat_dev);
            return Err(err);
        }
    };
    let egl = match EglDevice::from_gbm(gbm.as_raw_mut().cast()) {
        Ok(e) => e,
        Err(err) => {
            drop(gbm);
            drop(card);
            close_seat_device(seat, seat_dev);
            return Err(err);
        }
    };

    let mut used_crtcs: HashSet<crtc::Handle> = HashSet::new();
    let mut staged: Vec<StagedOutput> = Vec::new();

    for (conn_h, conn_info, base_name) in connected {
        let name = {
            let mut existing: Vec<&str> = state.outputs.iter().map(|o| o.name.as_str()).collect();
            for st in &staged {
                existing.push(st.name.as_str());
            }
            unique_output_name(&base_name, path, &existing)
        };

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
            warn!("No free CRTC for connector {} on {}", name, path.display());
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
        let phys_mm = conn_info.size().map(|(w, h)| (w as i32, h as i32)).unwrap_or((320, 180));

        let (gbm_surface, egl_surface) = match create_gbm_and_egl_surface(
            &gbm,
            &egl,
            selected_info.width as u32,
            selected_info.height as u32,
        ) {
            Ok(pair) => pair,
            Err(err) => {
                warn!(
                    "Failed to create GBM/EGL surface for {} on {}: {err:#}",
                    name,
                    path.display()
                );
                continue;
            }
        };

        used_crtcs.insert(crtc_h);
        staged.push(StagedOutput {
            conn_h,
            crtc_h,
            name,
            drm_modes,
            avail_modes,
            selected_drm_mode,
            selected_info,
            out_cfg,
            transform,
            scale,
            phys_mm,
            gbm_surface,
            egl_surface,
        });
    }

    if staged.is_empty() {
        warn!(
            "Skipping DRM device {}: no usable CRTC/surface for connected outputs",
            path.display()
        );
        drop(egl);
        drop(gbm);
        drop(card);
        close_seat_device(seat, seat_dev);
        return Ok(None);
    }

    let renderer = match egl.make_current(staged[0].egl_surface).and_then(|()| GlesRenderer::new())
    {
        Ok(r) => r,
        Err(err) => {
            for st in &staged {
                egl.destroy_surface(st.egl_surface);
            }
            drop(staged);
            drop(egl);
            drop(gbm);
            drop(card);
            close_seat_device(seat, seat_dev);
            return Err(err);
        }
    };

    // Infallible commit phase: register DMA-BUF global once (from the primary/first working GPU).
    if state.dmabuf_state.is_none() && egl.can_import_dmabuf() {
        let fmts = egl.query_dmabuf_formats();
        if !fmts.is_empty() {
            let main_device = resolve_drm_main_device(path);
            info!(
                "Registered zwp_linux_dmabuf_v1 (v{}, main_device=0x{:x}, {} format/modifier pairs)",
                if main_device != 0 {
                    4
                } else {
                    3
                },
                main_device,
                fmts.len()
            );
            state.dmabuf_state = Some(DmabufState::new(&state.display_handle, fmts, main_device));
        }
    }

    let mut surfaces: HashMap<crtc::Handle, CrtcSurface> = HashMap::new();
    for st in staged {
        let primary = st.out_cfg.as_ref().map(|c| c.primary).unwrap_or(state.outputs.is_empty());
        let pos = st
            .out_cfg
            .as_ref()
            .and_then(|c| c.pos)
            .map(Point::from)
            .unwrap_or_else(|| Point::from((*next_auto_x, 0)));

        let gamma_size = card.get_crtc(st.crtc_h).map(|info| info.gamma_length()).unwrap_or(0);
        let mut out_state = OutputState::new(
            &state.display_handle,
            st.name.clone(),
            format!("DRM {}", st.name),
            st.phys_mm,
            Subpixel::Unknown,
            st.avail_modes,
            st.selected_info,
            pos,
            st.transform,
            st.scale,
            primary,
        );
        out_state.gamma_size = gamma_size;
        let logical_size = out_state.logical_geometry().size;
        *next_auto_x = (*next_auto_x).max(pos.x + logical_size.w);
        let output_index = state.outputs.len();
        state.outputs.push(out_state);

        info!(
            "Configured DRM output {} on {}: {}x{}@{:.2}Hz pos=({},{}) transform={} scale={} primary={}",
            st.name,
            path.display(),
            st.selected_info.width,
            st.selected_info.height,
            st.selected_info.refresh_mhz as f64 / 1000.0,
            pos.x,
            pos.y,
            st.transform,
            st.scale,
            primary
        );

        let (vrr_prop, vrr_on) = connector_vrr_enabled(&card, st.conn_h)
            .map(|(prop, on)| (Some(prop), on))
            .unwrap_or((None, false));
        if vrr_prop.is_some() {
            debug!("Output {} has VRR_ENABLED={}", st.name, u8::from(vrr_on));
        }

        surfaces.insert(
            st.crtc_h,
            CrtcSurface {
                output_name: st.name,
                output_index,
                connector: st.conn_h,
                crtc: st.crtc_h,
                gbm_surface: st.gbm_surface,
                egl_surface: st.egl_surface,
                current_mode: st.selected_drm_mode,
                drm_modes: st.drm_modes,
                width: st.selected_info.width,
                height: st.selected_info.height,
                transform: st.transform,
                fb_cache: HashMap::new(),
                current_front: None,
                pending_front: None,
                retired_fronts: Vec::new(),
                last_flip_timeout_log: None,
                pending_vblank: false,
                vblank_since: None,
                needs_modeset: true,
                next_frame_due: Instant::now(),
                vrr_prop,
                vrr_on,
                vrr_session_on: false,
            },
        );
    }

    let drm_dup = dup_cloexec(card.as_fd().as_raw_fd());
    if drm_dup >= 0 {
        crate::protocols::drm_ext::attach_drm(state, path.to_path_buf(), unsafe {
            OwnedFd::from_raw_fd(drm_dup)
        });
    }

    Ok(Some(GpuBackend {
        path: path.to_path_buf(),
        surfaces,
        renderer,
        egl,
        gbm,
        card,
        _seat_dev: seat_dev,
    }))
}

fn handle_pending_output_reconfig(data: &mut UdevData) {
    if !data.state.pending_output_reconfig {
        return;
    }
    data.state.pending_output_reconfig = false;
    for gpu in &mut data.gpus {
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
                        drop(surf.pending_front.take());
                        drop(surf.current_front.take());
                        surf.retired_fronts.clear();
                        for (_, fb) in surf.fb_cache.drain() {
                            let _ = gpu.card.destroy_framebuffer(fb);
                        }
                        gpu.egl.destroy_surface(surf.egl_surface);
                        surf.gbm_surface = new_gbm;
                        surf.egl_surface = new_egl;
                        surf.current_mode = drm_mode;
                        surf.width = w;
                        surf.height = h;
                        surf.pending_vblank = false;
                        surf.vblank_since = None;
                        surf.needs_modeset = true;
                    }
                }
                surf.next_frame_due = Instant::now();
            }
        }
    }
}

/// Ensure DMA-BUF surfaces used by a secondary GPU are cached either via direct import or
/// via primary-GPU FBO readback. Always restores `secondary_egl_surf` as current after
/// switching to the primary GPU; returns `false` if restoring fails.
fn prepare_secondary_gpu_dmabufs(
    gpus: &mut [GpuBackend],
    gpu_idx: usize,
    secondary_egl_surf: EGLSurface,
    items: &[RenderItem],
) -> bool {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut need_primary: Vec<(WlSurface, u64, Arc<DmabufData>)> = Vec::new();

    {
        let secondary = &mut gpus[gpu_idx];
        fn visit_item(
            secondary: &mut GpuBackend,
            item: &RenderItem,
            seen: &mut HashSet<ObjectId>,
            need_primary: &mut Vec<(WlSurface, u64, Arc<DmabufData>)>,
        ) {
            match item {
                RenderItem::Surface {
                    surface,
                    ..
                } => {
                    let sid = surface.id();
                    if !seen.insert(sid.clone()) {
                        return;
                    }
                    let Some(sd) = SurfaceData::of(surface) else {
                        return;
                    };
                    let (maybe_buf, serial) = {
                        let st = sd.inner.lock().unwrap();
                        (st.buffer.clone(), st.commit_serial)
                    };
                    let Some(buf) = maybe_buf else {
                        return;
                    };
                    if secondary.renderer.has_cached_surface(&sid, serial) {
                        return;
                    }
                    if let Some(BufferData::Dmabuf(dmabuf)) = buf.data::<BufferData>() {
                        if !secondary.renderer.try_import_dmabuf_surface(
                            &secondary.egl,
                            surface,
                            serial,
                            dmabuf,
                        ) {
                            need_primary.push((surface.clone(), serial, dmabuf.clone()));
                        }
                    }
                }
                RenderItem::BurnWindow {
                    live_items,
                    ..
                } => {
                    for sub in live_items {
                        visit_item(secondary, sub, seen, need_primary);
                    }
                }
                _ => {}
            }
        }
        for item in items {
            visit_item(secondary, item, &mut seen, &mut need_primary);
        }
    }

    if need_primary.is_empty() {
        return true;
    }

    let (first, rest) = gpus.split_at_mut(1);
    let primary = &mut first[0];
    let secondary = &mut rest[gpu_idx - 1];

    let mut copied: Vec<(WlSurface, u64, Vec<u8>, i32, i32, bool)> = Vec::new();
    if let Some(p_surf) = primary.surfaces.values().next().map(|s| s.egl_surface) {
        if primary.egl.make_current(p_surf).is_ok() {
            for (surface, serial, dmabuf) in need_primary {
                if let Some((rgba, w, h, force_opaque)) =
                    primary.renderer.read_dmabuf_rgba(&primary.egl, &dmabuf)
                {
                    copied.push((surface, serial, rgba, w, h, force_opaque));
                }
            }
        }
    }

    if let Err(err) = secondary.egl.make_current(secondary_egl_surf) {
        warn!(
            "Failed to restore EGL context on secondary GPU {}: {err:?}",
            secondary.path.display()
        );
        return false;
    }

    for (surface, serial, rgba, w, h, force_opaque) in copied {
        secondary.renderer.cache_rgba_surface(
            &secondary.egl,
            &surface,
            serial,
            &rgba,
            w,
            h,
            force_opaque,
        );
    }
    true
}

fn connector_vrr_enabled(
    card: &Card,
    conn: connector::Handle,
) -> Option<(drm::control::property::Handle, bool)> {
    let props = card.get_properties(conn).ok()?;
    let (ids, vals) = props.as_props_and_values();
    for (&id, &val) in ids.iter().zip(vals.iter()) {
        let Ok(info) = card.get_property(id) else {
            continue;
        };
        if info.name().to_bytes() == b"VRR_ENABLED" && info.mutable() {
            return Some((info.handle(), val != 0));
        }
    }
    None
}

/// `yes` applies only while a visible fullscreen window covers this output.
pub fn output_wants_adaptive_sync(state: &GefachState, output_name: &str) -> bool {
    if !state.rc.adaptive_sync {
        return false;
    }
    let Some(out) = state.outputs.iter().find(|o| o.name == output_name) else {
        return false;
    };
    let geo = out.logical_geometry();
    let ws = state.workspaces.current;
    state.views.iter().any(|view| {
        fullscreen_covers_output(
            geo,
            view.client_geometry(),
            view.fullscreen,
            view.is_visible_on_workspace(ws) && !view.shaded,
        )
    })
}

pub(crate) fn fullscreen_covers_output(
    output: Rectangle<i32, Logical>,
    window: Rectangle<i32, Logical>,
    fullscreen: bool,
    visible: bool,
) -> bool {
    if !fullscreen || !visible {
        return false;
    }
    window.loc.x <= output.loc.x
        && window.loc.y <= output.loc.y
        && window.loc.x.saturating_add(window.size.w) >= output.loc.x.saturating_add(output.size.w)
        && window.loc.y.saturating_add(window.size.h) >= output.loc.y.saturating_add(output.size.h)
}

fn sync_output_adaptive_sync(data: &mut UdevData, gpu_idx: usize, crtc_h: crtc::Handle) {
    let (name, current, prop, session_on, connector) = {
        let Some(gpu) = data.gpus.get(gpu_idx) else {
            return;
        };
        let Some(surf) = gpu.surfaces.get(&crtc_h) else {
            return;
        };
        let Some(prop) = surf.vrr_prop else {
            return;
        };
        (surf.output_name.clone(), surf.vrr_on, prop, surf.vrr_session_on, surf.connector)
    };
    let want = output_wants_adaptive_sync(&data.state, &name);
    if current == want {
        return;
    }
    let notify = data.state.rc.adaptive_sync_notify && (want || session_on);
    let Some(gpu) = data.gpus.get_mut(gpu_idx) else {
        return;
    };
    match gpu.card.set_property(connector, prop, u64::from(want)) {
        Ok(()) => {
            if let Some(surf) = gpu.surfaces.get_mut(&crtc_h) {
                surf.vrr_on = want;
                if want {
                    surf.vrr_session_on = true;
                }
            }
            if notify {
                let summary = if want {
                    format!("Adaptive sync on {name}")
                } else {
                    format!("Adaptive sync off {name}")
                };
                crate::config::session::notify_session(&summary);
            }
        }
        Err(err) => {
            debug!("adaptive sync {want} failed on {name}: {err}");
        }
    }
}

fn drain_drm_events(gpu: &mut GpuBackend) {
    let mut pfd = libc::pollfd {
        fd: gpu.card.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
    if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
        return;
    }
    match gpu.card.receive_events() {
        Ok(events) => {
            for ev in events {
                if let DrmControlEvent::PageFlip(pf) = ev {
                    if let Some(surf) = gpu.surfaces.get_mut(&pf.crtc) {
                        surf.pending_vblank = false;
                        surf.vblank_since = None;
                        if let Some(new_front) = surf.pending_front.take() {
                            let _old = surf.current_front.replace(new_front);
                            drop(_old);
                            // A confirmed flip retires every older scanout buffer too.
                            surf.retired_fronts.clear();
                        }
                    }
                }
            }
        }
        Err(err) => error!("DRM receive_events error on {}: {err:?}", gpu.path.display()),
    }
}

fn render_output_surface(data: &mut UdevData, gpu_idx: usize, crtc_h: crtc::Handle) {
    if !data.active {
        return;
    }
    sync_output_adaptive_sync(data, gpu_idx, crtc_h);
    let now = Instant::now();
    let (out_idx, out_name, egl_surface, width, height, transform) = {
        let Some(gpu) = data.gpus.get_mut(gpu_idx) else {
            return;
        };
        // Process completed page-flips before evaluating the timeout so a slow
        // frame on another monitor cannot falsely reuse a live scanout buffer.
        drain_drm_events(gpu);
        let Some(surf) = gpu.surfaces.get_mut(&crtc_h) else {
            return;
        };
        surf.retired_fronts.retain(|(_, retired_at)| {
            now.saturating_duration_since(*retired_at) < RETIRED_FRONT_GRACE
        });
        let has_capture =
            data.state.screencopy.pending.iter().any(|p| p.output_name == surf.output_name)
                || data.state.image_copy.pending.iter().any(|p| p.output_name == surf.output_name)
                || crate::protocols::drm_ext::export_pending(&data.state, &surf.output_name);
        let gamma_dirty = data.state.outputs.get(surf.output_index).is_some_and(|o| o.gamma_dirty);
        let interval = data
            .state
            .outputs
            .get(surf.output_index)
            .map(|o| o.refresh_interval())
            .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 60.0));
        if surf.pending_vblank
            && now >= page_flip_deadline(surf.vblank_since.unwrap_or(now), interval)
        {
            let elapsed_ms = surf
                .vblank_since
                .map(|started| now.saturating_duration_since(started).as_millis())
                .unwrap_or(0);
            if surf
                .last_flip_timeout_log
                .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(1))
            {
                warn!(
                    "page-flip event missing on {} after {} ms, painting again",
                    surf.output_name, elapsed_ms
                );
                surf.last_flip_timeout_log = Some(now);
            }
            if let Some(front) = surf.pending_front.take() {
                if let Some(old) = surf.current_front.replace(front) {
                    surf.retired_fronts.push((old, now));
                    while surf.retired_fronts.len() > 2 {
                        surf.retired_fronts.remove(0);
                    }
                }
            }
            surf.pending_vblank = false;
            surf.vblank_since = None;
            surf.next_frame_due = now;
        }
        let dirty = data.state.output_needs_redraw(surf.output_index)
            || surf.needs_modeset
            || has_capture
            || gamma_dirty;
        let tear = crate::protocols::feedback::output_wants_tearing(&data.state, &surf.output_name);
        if !dirty || surf.pending_vblank || (!tear && now < surf.next_frame_due) {
            return;
        }
        (
            surf.output_index,
            surf.output_name.clone(),
            surf.egl_surface,
            surf.width,
            surf.height,
            surf.transform,
        )
    };
    data.state.clear_output_redraw(out_idx);

    let interval = data
        .state
        .outputs
        .get(out_idx)
        .map(|o| o.refresh_interval())
        .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 60.0));

    let bg = backdrop_color(out_idx);
    let clear = Color32F::new(bg[0], bg[1], bg[2], bg[3]);

    if let Err(err) = data.gpus[gpu_idx].egl.make_current(egl_surface) {
        warn!("DRM eglMakeCurrent failed for {}: {err:?}", out_name);
        if let Some(surf) = data.gpus[gpu_idx].surfaces.get_mut(&crtc_h) {
            surf.next_frame_due = now + Duration::from_millis(50);
        }
        data.state.mark_output_dirty(out_idx);
        return;
    }

    if !data.state.burn_animations.is_empty() {
        let gpu_rects: Vec<Rectangle<i32, Logical>> = data.gpus[gpu_idx]
            .surfaces
            .values()
            .filter_map(|s| data.state.outputs.get(s.output_index).map(|o| o.logical_geometry()))
            .collect();
        let relevant: Vec<crate::render::burn::BurnAnimation> = data
            .state
            .burn_animations
            .iter()
            .filter(|anim| {
                let pr = anim.padded_rect();
                gpu_rects.iter().any(|r| r.intersection(pr).is_some())
            })
            .cloned()
            .collect();
        if !relevant.is_empty() {
            let gpu = &mut data.gpus[gpu_idx];
            gpu.renderer.bake_pending_burns(&gpu.egl, &relevant);
        }
    }

    let cursor_snapshot =
        if data.state.image_copy.pending.iter().any(|pending| pending.output_name == out_name) {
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
    let items = collect_output_render_items(&mut data.state, &out_name, true);
    if gpu_idx > 0 && !prepare_secondary_gpu_dmabufs(&mut data.gpus, gpu_idx, egl_surface, &items) {
        if let Some(surf) = data.gpus[gpu_idx].surfaces.get_mut(&crtc_h) {
            surf.next_frame_due = now + Duration::from_millis(50);
        }
        data.state.mark_output_dirty(out_idx);
        return;
    }

    let ramp = data.state.outputs.get(out_idx).and_then(|out| {
        if out.gamma_dirty {
            out.gamma_ramp.clone()
        } else {
            None
        }
    });
    if let Some((red, green, blue)) = ramp {
        let applied = data
            .gpus
            .get(gpu_idx)
            .and_then(|gpu| gpu.card.set_gamma(crtc_h, &red, &green, &blue).ok())
            .is_some();
        if applied {
            if let Some(out) = data.state.outputs.get_mut(out_idx) {
                out.gamma_dirty = false;
            }
        }
    }

    let gpu = &mut data.gpus[gpu_idx];
    let Some(surf) = gpu.surfaces.get_mut(&crtc_h) else {
        data.state.mark_output_dirty(out_idx);
        return;
    };

    gpu.renderer.render_items(&gpu.egl, width, height, transform, clear, &items);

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
        let (pixels, out_w, out_h) = gpu.renderer.read_pixels_xrgb(width, height, transform);
        let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        for copy in take {
            finish_screencopy(copy, pixels, out_w, out_h, dur.as_secs(), dur.subsec_nanos());
        }
    }

    let mut ic_keep = Vec::new();
    let mut ic_take = Vec::new();
    for p in data.state.image_copy.pending.drain(..) {
        if p.output_name == out_name {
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
            Some(gpu.renderer.read_pixels_xrgb(width, height, transform))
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
        .get(out_idx)
        .map(|o| u32::try_from(o.refresh_interval().as_nanos()).unwrap_or(u32::MAX))
        .unwrap_or(16_666_667);
    let shown = crate::render::presented_surfaces(&items);
    crate::protocols::feedback::present_frame(&mut data.state, &shown, refresh_ns, &out_name);

    if let Err(err) = gpu.egl.swap_buffers(egl_surface) {
        warn!("DRM eglSwapBuffers failed for {}: {err:?}", out_name);
        surf.next_frame_due = now + Duration::from_millis(50);
        data.state.mark_output_dirty(out_idx);
        return;
    }

    let bo = match unsafe { surf.gbm_surface.lock_front_buffer() } {
        Ok(b) => b,
        Err(err) => {
            debug!("lock_front_buffer failed on {}: {err:?}", out_name);
            surf.next_frame_due = now + interval;
            data.state.mark_output_dirty(out_idx);
            return;
        }
    };

    let bo_key = bo.as_raw() as usize;
    let fb = if let Some(&cached_fb) = surf.fb_cache.get(&bo_key) {
        cached_fb
    } else {
        let depth = if gpu.egl.gbm_format == GbmFormat::Argb8888 {
            32
        } else {
            24
        };
        match gpu.card.add_framebuffer(&bo, depth, 32).or_else(|e| {
            if depth == 32 {
                gpu.card.add_framebuffer(&bo, 24, 32)
            } else {
                Err(e)
            }
        }) {
            Ok(h) => {
                surf.fb_cache.insert(bo_key, h);
                h
            }
            Err(err) => {
                warn!("add_framebuffer failed on {}: {err:?}", out_name);
                drop(bo);
                surf.next_frame_due = now + Duration::from_millis(50);
                data.state.mark_output_dirty(out_idx);
                return;
            }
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
                surf.current_front = Some(FrontBuffer {
                    _bo: bo,
                    _fb: fb,
                });
                surf.needs_modeset = false;
                surf.next_frame_due = now + interval;
                if crate::protocols::drm_ext::export_pending(&data.state, &out_name) {
                    if let Some(front) = surf.current_front.as_ref() {
                        crate::protocols::drm_ext::finish_exports_from_gbm(
                            &mut data.state,
                            &out_name,
                            &front._bo,
                        );
                    }
                }
            }
            Err(err) => {
                warn!("set_crtc failed on {}: {err:?}", out_name);
                drop(bo);
                surf.next_frame_due = now + Duration::from_millis(100);
            }
        }
    } else {
        let flip_flags = page_flip_flags(&data.state, &out_name);
        match gpu.card.page_flip(surf.crtc, fb, flip_flags, None) {
            Ok(()) => {
                surf.pending_front = Some(FrontBuffer {
                    _bo: bo,
                    _fb: fb,
                });
                surf.pending_vblank = true;
                surf.vblank_since = Some(now);
                surf.next_frame_due = now + interval;
                if crate::protocols::drm_ext::export_pending(&data.state, &out_name) {
                    if let Some(front) = surf.pending_front.as_ref() {
                        crate::protocols::drm_ext::finish_exports_from_gbm(
                            &mut data.state,
                            &out_name,
                            &front._bo,
                        );
                    }
                }
            }
            Err(err) => {
                debug!("page_flip failed on {}: {err:?}", out_name);
                drop(bo);
                surf.next_frame_due = now + interval;
                data.state.mark_output_dirty(out_idx);
            }
        }
    }

    let now_msec = data.state.now_msec();
    let mut sent_ids: HashSet<ObjectId> = HashSet::with_capacity(shown.len());
    for s in &shown {
        if sent_ids.insert(s.id()) {
            send_surface_frame_callbacks(s, now_msec);
        }
    }
    if let Some(icon) = data.state.data_device_state.drag_icon() {
        if sent_ids.insert(icon.id()) {
            send_surface_frame_callbacks(&icon, now_msec);
        }
    }
    data.state.send_layer_frame_callbacks(out_idx, now_msec);
    data.state.send_queued_frame_callbacks(now_msec);
}

pub fn page_flip_flags(state: &GefachState, output_name: &str) -> PageFlipFlags {
    use crate::config::rcxml::TearingMode;
    use crate::protocols::feedback::output_wants_tearing;
    let mut flags = PageFlipFlags::EVENT;
    let tear = match state.rc.allow_tearing {
        TearingMode::Disabled => false,
        TearingMode::FullscreenForced => {
            output_wants_tearing(state, output_name) || output_has_fullscreen(state, output_name)
        }
        TearingMode::Enabled | TearingMode::Fullscreen => output_wants_tearing(state, output_name),
    };
    if tear {
        flags |= PageFlipFlags::ASYNC;
    }
    flags
}

fn output_has_fullscreen(state: &GefachState, output_name: &str) -> bool {
    let Some(out) = state.outputs.iter().find(|o| o.name == output_name) else {
        return false;
    };
    let geo = out.logical_geometry();
    state.views.iter().any(|v| {
        if !v.fullscreen || v.minimized {
            return false;
        }
        let rect = v.client_geometry();
        rect.loc.x < geo.loc.x + geo.size.w
            && rect.loc.x + rect.size.w > geo.loc.x
            && rect.loc.y < geo.loc.y + geo.size.h
            && rect.loc.y + rect.size.h > geo.loc.y
    })
}

fn apply_libinput_config(state: &GefachState, dev: &mut input::Device) {
    use input::{AccelProfile, ScrollMethod};
    let name = dev.name();
    let cat = state
        .rc
        .libinput_categories
        .iter()
        .find(|c| c.name == name)
        .or_else(|| state.rc.libinput_categories.iter().find(|c| c.name == "default"));
    let Some(cat) = cat else {
        return;
    };
    if let Some(enabled) = cat.tap {
        let _ = dev.config_tap_set_enabled(enabled);
    }
    if let Some(enabled) = cat.natural_scroll {
        let _ = dev.config_scroll_set_natural_scroll_enabled(enabled);
    }
    if let Some(speed) = cat.accel_speed {
        let _ = dev.config_accel_set_speed(f64::from(speed) / 1000.0);
    }
    if let Some(enabled) = cat.left_handed {
        let _ = dev.config_left_handed_set(enabled);
    }
    if let Some(enabled) = cat.middle_emulation {
        let _ = dev.config_middle_emulation_set_enabled(enabled);
    }
    if let Some(method) = cat.scroll_method.as_deref() {
        let parsed = match method.trim().to_ascii_lowercase().as_str() {
            "none" | "noscroll" | "no-scroll" => Some(ScrollMethod::NoScroll),
            "twofinger" | "two-finger" | "two_finger" => Some(ScrollMethod::TwoFinger),
            "edge" => Some(ScrollMethod::Edge),
            "onbutton" | "on-button" | "on_button" | "button" => Some(ScrollMethod::OnButtonDown),
            _ => None,
        };
        if let Some(parsed) = parsed {
            let _ = dev.config_scroll_set_method(parsed);
        }
    }
    if let Some(profile) = cat.accel_profile.as_deref() {
        let parsed = match profile.trim().to_ascii_lowercase().as_str() {
            "flat" => Some(AccelProfile::Flat),
            "adaptive" => Some(AccelProfile::Adaptive),
            _ => None,
        };
        if let Some(parsed) = parsed {
            let _ = dev.config_accel_set_profile(parsed);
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
            other => dispatch_extra_input(data, other),
        }
    }
}

fn layout_span(state: &GefachState) -> (u32, u32) {
    let bounds = state.total_layout_bounds();
    (bounds.size.w.max(1) as u32, bounds.size.h.max(1) as u32)
}

fn place_absolute(state: &mut GefachState, x: f64, y: f64) -> Point<f64, Logical> {
    let bounds = state.total_layout_bounds();
    let pos = Point::from((bounds.loc.x as f64 + x, bounds.loc.y as f64 + y));
    state.cursor_pos = pos;
    pos
}

fn dispatch_extra_input(data: &mut UdevData, ev: LiEvent) {
    use input::event::EventTrait;
    use input::event::gesture::{
        GestureEndEvent, GestureEvent, GestureEventCoordinates, GestureEventTrait,
        GestureHoldEvent, GesturePinchEvent, GesturePinchEventTrait, GestureSwipeEvent,
    };
    use input::event::tablet_pad::{TabletPadEvent, TabletPadEventTrait};
    use input::event::tablet_tool::{
        ProximityState, TabletToolEvent, TabletToolEventTrait, TabletToolType, TipState,
    };
    use input::event::touch::{TouchEvent, TouchEventPosition, TouchEventSlot, TouchEventTrait};

    use crate::protocols::feedback::{
        GesturePhase, gesture_hold, gesture_pinch, gesture_swipe, note_activity,
    };
    use crate::protocols::input_ext::{
        tablet_motion, tablet_pad_button, tablet_pad_ring, tablet_proximity, tablet_tip,
    };
    use crate::types::next_serial;

    note_activity(&mut data.state);
    match ev {
        LiEvent::Touch(TouchEvent::Down(ev)) => {
            data.state.seat.announce_touch();
            let (w, h) = layout_span(&data.state);
            let pos = place_absolute(&mut data.state, ev.x_transformed(w), ev.y_transformed(h));
            if let Some((surface, local)) = data.state.surface_under(pos) {
                let id = ev.seat_slot() as i32;
                let serial = next_serial();
                data.state.note_user_serial(serial);
                data.state.seat.touch_down(serial, ev.time(), &surface, id, local.x, local.y);
            }
        }
        LiEvent::Touch(TouchEvent::Motion(ev)) => {
            let (w, h) = layout_span(&data.state);
            let pos = place_absolute(&mut data.state, ev.x_transformed(w), ev.y_transformed(h));
            if let Some((_, local)) = data.state.surface_under(pos) {
                data.state.seat.touch_motion(ev.time(), ev.seat_slot() as i32, local.x, local.y);
            }
        }
        LiEvent::Touch(TouchEvent::Up(ev)) => {
            let serial = next_serial();
            data.state.note_user_serial(serial);
            data.state.seat.touch_up(serial, ev.time(), ev.seat_slot() as i32);
        }
        LiEvent::Touch(TouchEvent::Cancel(_)) => data.state.seat.touch_cancel(),
        LiEvent::Touch(TouchEvent::Frame(_)) => data.state.seat.touch_frame(),
        LiEvent::Gesture(GestureEvent::Swipe(sw)) => {
            let fingers = sw.finger_count().max(0) as u32;
            let time = sw.time();
            let (phase, dx, dy) = match &sw {
                GestureSwipeEvent::Begin(_) => (GesturePhase::Begin, 0.0, 0.0),
                GestureSwipeEvent::Update(update) => {
                    (GesturePhase::Update, update.dx(), update.dy())
                }
                GestureSwipeEvent::End(end) => (
                    GesturePhase::End {
                        cancelled: end.cancelled(),
                    },
                    0.0,
                    0.0,
                ),
                _ => return,
            };
            gesture_swipe(&mut data.state, phase, fingers, time, dx, dy);
        }
        LiEvent::Gesture(GestureEvent::Pinch(pin)) => {
            let fingers = pin.finger_count().max(0) as u32;
            let time = pin.time();
            let scale = pin.scale();
            let (phase, dx, dy, rotation) = match &pin {
                GesturePinchEvent::Begin(_) => (GesturePhase::Begin, 0.0, 0.0, 0.0),
                GesturePinchEvent::Update(update) => {
                    (GesturePhase::Update, update.dx(), update.dy(), update.angle_delta())
                }
                GesturePinchEvent::End(end) => (
                    GesturePhase::End {
                        cancelled: end.cancelled(),
                    },
                    0.0,
                    0.0,
                    0.0,
                ),
                _ => return,
            };
            gesture_pinch(&mut data.state, phase, fingers, time, dx, dy, scale, rotation);
        }
        LiEvent::Gesture(GestureEvent::Hold(hold)) => {
            let fingers = hold.finger_count().max(0) as u32;
            let time = hold.time();
            match hold {
                GestureHoldEvent::Begin(_) => {
                    gesture_hold(&mut data.state, true, fingers, time, false)
                }
                GestureHoldEvent::End(end) => {
                    gesture_hold(&mut data.state, false, fingers, time, end.cancelled())
                }
                _ => {}
            }
        }
        LiEvent::Tablet(TabletToolEvent::Proximity(ev)) => {
            let tool = ev.tool();
            let serial = {
                let reported = tool.serial();
                if reported == 0 {
                    tool.tool_id()
                } else {
                    reported
                }
            };
            let kind = match tool.tool_type() {
                Some(TabletToolType::Eraser) => 1,
                Some(TabletToolType::Brush) => 2,
                Some(TabletToolType::Pencil) => 3,
                Some(TabletToolType::Airbrush) => 4,
                Some(TabletToolType::Mouse) => 5,
                Some(TabletToolType::Lens) => 6,
                _ => 0,
            };
            let (w, h) = layout_span(&data.state);
            let x = ev.x_transformed(w);
            let y = ev.y_transformed(h);
            let pos = place_absolute(&mut data.state, x, y);
            let (lx, ly) = data
                .state
                .surface_under(pos)
                .map(|(_, local)| (local.x, local.y))
                .unwrap_or((x, y));
            let dev = ev.device();
            tablet_proximity(
                &mut data.state,
                serial,
                kind,
                dev.name(),
                dev.sysname(),
                ev.proximity_state() == ProximityState::In,
                lx,
                ly,
                ev.pressure(),
            );
        }
        LiEvent::Tablet(TabletToolEvent::Axis(ev)) => {
            let tool = ev.tool();
            let serial = {
                let reported = tool.serial();
                if reported == 0 {
                    tool.tool_id()
                } else {
                    reported
                }
            };
            let (w, h) = layout_span(&data.state);
            let pos = place_absolute(&mut data.state, ev.x_transformed(w), ev.y_transformed(h));
            let (lx, ly) = data
                .state
                .surface_under(pos)
                .map(|(_, local)| (local.x, local.y))
                .unwrap_or((0.0, 0.0));
            tablet_motion(&mut data.state, serial, lx, ly, ev.pressure());
        }
        LiEvent::Tablet(TabletToolEvent::Tip(ev)) => {
            let tool = ev.tool();
            let serial = {
                let reported = tool.serial();
                if reported == 0 {
                    tool.tool_id()
                } else {
                    reported
                }
            };
            tablet_tip(&mut data.state, serial, ev.tip_state() == TipState::Down);
        }
        LiEvent::TabletPad(TabletPadEvent::Button(ev)) => {
            let dev = ev.device();
            tablet_pad_button(
                &mut data.state,
                dev.sysname(),
                ev.button_number(),
                ev.button_state() == LiButtonState::Pressed,
                ev.time(),
            );
        }
        LiEvent::Device(input::event::device::DeviceEvent::Added(ev)) => {
            let mut dev = input::event::EventTrait::device(&ev);
            apply_libinput_config(&data.state, &mut dev);
            data.input_devices.push(dev);
        }
        LiEvent::Device(input::event::device::DeviceEvent::Removed(ev)) => {
            let gone = input::event::EventTrait::device(&ev);
            let sysname = gone.sysname().to_string();
            data.input_devices.retain(|dev| dev.sysname() != sysname);
        }
        LiEvent::TabletPad(TabletPadEvent::Ring(ev)) => {
            let dev = ev.device();
            let pos = ev.position();
            let degrees = if pos < 0.0 {
                None
            } else {
                Some(pos)
            };
            tablet_pad_ring(&mut data.state, dev.sysname(), ev.number(), degrees, ev.time());
        }
        _ => {}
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
    if cards.is_empty() {
        anyhow::bail!("No DRM GPU device found in /dev/dri");
    }

    let mut gpus: Vec<GpuBackend> = Vec::new();
    let mut next_auto_x = 0i32;
    let mut card_errors: Vec<String> = Vec::new();
    for gpu_path in &cards {
        match open_gpu(gpu_path, &seat, &mut state, &mut next_auto_x) {
            Ok(Some(gpu)) => {
                info!(
                    "Using DRM device {} ({} output(s), custom GBM/EGL/GLES2 stack)",
                    gpu.path.display(),
                    gpu.surfaces.len()
                );
                gpus.push(gpu);
            }
            Ok(None) => {}
            Err(err) => {
                warn!("Failed to open DRM device {}: {err:#}", gpu_path.display());
                card_errors.push(format!("{}: {err:#}", gpu_path.display()));
            }
        }
    }

    if gpus.len() == 1 {
        gpus[0].renderer.enable_cpu_release();
    }

    if gpus.is_empty() {
        let tried = cards.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
        if card_errors.is_empty() {
            anyhow::bail!("No connected DRM outputs found on any GPU ({tried})");
        }
        anyhow::bail!(
            "No connected DRM outputs found on any GPU ({tried}); errors: {}",
            card_errors.join("; ")
        );
    }

    if let Some(pi) = state.primary_output_index() {
        let g = state.outputs[pi].logical_geometry();
        state.cursor_pos = Point::new(
            g.loc.x as f64 + g.size.w as f64 * 0.5,
            g.loc.y as f64 + g.size.h as f64 * 0.5,
        );
    }
    state.refresh_outputs_and_notify();
    on_ready(&mut state);

    let mut drm_poll_files: Vec<(usize, File)> = Vec::with_capacity(gpus.len());
    for (gpu_idx, gpu) in gpus.iter().enumerate() {
        let drm_dup = dup_cloexec(gpu.card.as_fd().as_raw_fd());
        if drm_dup < 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("dup DRM event fd for {}", gpu.path.display()));
        }
        drm_poll_files.push((gpu_idx, unsafe { File::from_raw_fd(drm_dup) }));
    }

    let li_dup = dup_cloexec(libinput.as_raw_fd());
    if li_dup < 0 {
        return Err(std::io::Error::last_os_error()).context("dup libinput fd");
    }
    let li_poll_file = unsafe { File::from_raw_fd(li_dup) };

    let mut data = UdevData {
        state,
        display,
        seat,
        libinput,
        input_devices: Vec::new(),
        gpus,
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

    for (gpu_idx, drm_poll_file) in drm_poll_files {
        handle
            .insert_source(
                Generic::new(drm_poll_file, Interest::READ, PollMode::Level),
                move |_, _, d: &mut UdevData| {
                    if let Some(gpu) = d.gpus.get_mut(gpu_idx) {
                        drain_drm_events(gpu);
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("drm event source error: {e}"))?;
    }

    info!("DRM/KMS event loop running ({} active GPU(s))", data.gpus.len());
    let mut last_stall_warn: Option<Instant> = None;

    while data.state.running {
        let loop_start = Instant::now();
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
                data.state.mod_chord_peak = crate::config::keybind::Modifiers::empty();
                data.state.mod_chord_dirty = false;
                let _ = data.libinput.resume();
                for gpu in &mut data.gpus {
                    for surf in gpu.surfaces.values_mut() {
                        surf.pending_vblank = false;
                        surf.vblank_since = None;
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
            crate::config::session::export_activation_environment(&data.state.rc.environment);
            for dev in &mut data.input_devices {
                apply_libinput_config(&data.state, dev);
            }
        }
        handle_pending_output_reconfig(&mut data);
        data.state.tick_timers();

        // Wayland clients are dispatched by the calloop source. A second
        // dispatch here read the same socket again and doubled the work.
        data.state.after_dispatch();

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

        let targets: Vec<(usize, crtc::Handle)> = data
            .gpus
            .iter()
            .enumerate()
            .flat_map(|(gpu_idx, g)| {
                g.surfaces.keys().copied().map(move |crtc_h| (gpu_idx, crtc_h))
            })
            .collect();
        for (gpu_idx, crtc_h) in targets {
            render_output_surface(&mut data, gpu_idx, crtc_h);
        }
        if data.state.boot_splash {
            data.state.mark_all_outputs_dirty();
        }
        if let Some(rect) = data.state.snap_preview_animating_rect() {
            data.state.mark_rect_dirty(rect);
        }
        data.state.mark_active_burn_animations_dirty();

        let _ = data.display.flush_clients();

        let work_elapsed = loop_start.elapsed();
        if work_elapsed >= MAIN_LOOP_STALL
            && last_stall_warn.is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
        {
            warn!("Gefach main loop work took {} ms", work_elapsed.as_millis());
            last_stall_warn = Some(Instant::now());
        }

        let now = Instant::now();
        let redraw_wait = data
            .gpus
            .iter()
            .flat_map(|g| g.surfaces.values())
            .filter(|s| {
                !s.pending_vblank
                    && (data.state.output_needs_redraw(s.output_index) || s.needs_modeset)
            })
            .map(|s| s.next_frame_due.saturating_duration_since(now))
            .min()
            .map(|d| d.clamp(Duration::from_millis(1), Duration::from_millis(16)));
        let vblank_wait = data
            .gpus
            .iter()
            .flat_map(|g| g.surfaces.values())
            .filter(|s| s.pending_vblank)
            .map(|s| {
                let interval = data
                    .state
                    .outputs
                    .get(s.output_index)
                    .map(|o| o.refresh_interval())
                    .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 60.0));
                page_flip_deadline(s.vblank_since.unwrap_or(now), interval)
                    .saturating_duration_since(now)
            })
            .min();
        let timer_wait = data.state.next_timer_wait();
        let next_wait = [redraw_wait, vblank_wait, timer_wait].into_iter().flatten().min();

        let dispatch_start = Instant::now();
        event_loop.dispatch(next_wait, &mut data)?;
        if let Some(requested_wait) = next_wait {
            let overshoot = dispatch_start.elapsed().saturating_sub(requested_wait);
            if overshoot >= MAIN_LOOP_STALL
                && last_stall_warn.is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
            {
                warn!("Gefach main loop wake-up delayed by {} ms", overshoot.as_millis());
                last_stall_warn = Some(Instant::now());
            }
        }
    }

    Ok(())
}

/// Resolve the DRM render node `dev_t` (falling back to the card node) for `zwp_linux_dmabuf_feedback_v1`.
pub(crate) fn resolve_drm_main_device(card_path: &Path) -> u64 {
    if let Some(card_name) = card_path.file_name().and_then(|n| n.to_str()) {
        let sys_drm_dir = Path::new("/sys/class/drm").join(card_name).join("device/drm");
        if let Ok(entries) = std::fs::read_dir(&sys_drm_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                if name_str.starts_with("renderD") {
                    let render_path = Path::new("/dev/dri").join(name_str);
                    if let Ok(meta) = std::fs::metadata(&render_path) {
                        return meta.rdev();
                    }
                }
            }
        }
    }
    std::fs::metadata(card_path).map(|m| m.rdev()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_drm_main_device_nonexistent_returns_zero() {
        assert_eq!(resolve_drm_main_device(Path::new("/nonexistent/card99")), 0);
    }

    #[test]
    fn page_flip_deadline_waits_three_refreshes() {
        let start = Instant::now();
        let interval = Duration::from_millis(16);
        let deadline = page_flip_deadline(start, interval);
        assert_eq!(deadline.duration_since(start), interval * 3 + Duration::from_millis(40));
    }

    #[test]
    fn parse_drm_device_list_splits_trims_and_deduplicates() {
        let parsed = parse_drm_device_list(" /dev/dri/card1 : : /dev/dri/card0:/dev/dri/card1 ");
        assert_eq!(parsed, vec![PathBuf::from("/dev/dri/card1"), PathBuf::from("/dev/dri/card0")]);
        assert!(parse_drm_device_list("  :  : ").is_empty());
    }

    #[test]
    fn card_numeric_index_parses_only_drm_card_nodes() {
        assert_eq!(card_numeric_index(Path::new("/dev/dri/card0")), Some(0));
        assert_eq!(card_numeric_index(Path::new("/dev/dri/card12")), Some(12));
        assert_eq!(card_numeric_index(Path::new("/dev/dri/card0-HDMI-A-1")), None);
        assert_eq!(card_numeric_index(Path::new("/dev/dri/renderD128")), None);
        assert_eq!(card_numeric_index(Path::new("/dev/dri/card")), None);
    }

    #[test]
    fn sort_drm_cards_prioritizes_boot_vga_then_numeric_index() {
        let mut cards = vec![
            PathBuf::from("/dev/dri/card10"),
            PathBuf::from("/dev/dri/card2"),
            PathBuf::from("/dev/dri/card0"),
            PathBuf::from("/dev/dri/card1"),
        ];
        sort_drm_cards_with(&mut cards, |p| p == Path::new("/dev/dri/card1"));
        assert_eq!(
            cards,
            vec![
                PathBuf::from("/dev/dri/card1"),
                PathBuf::from("/dev/dri/card0"),
                PathBuf::from("/dev/dri/card2"),
                PathBuf::from("/dev/dri/card10"),
            ]
        );
    }

    #[test]
    fn fullscreen_cover_is_only_the_output_the_window_fills() {
        use crate::types::Size;
        let left = Rectangle::new(Point::new(0, 0), Size::new(1920, 1080));
        let right = Rectangle::new(Point::new(1920, 0), Size::new(1920, 1080));
        let filled = Rectangle::new(Point::new(0, 0), Size::new(1920, 1080));
        let small = Rectangle::new(Point::new(0, 0), Size::new(800, 600));
        assert!(fullscreen_covers_output(left, filled, true, true));
        assert!(!fullscreen_covers_output(right, filled, true, true));
        assert!(!fullscreen_covers_output(left, small, true, true));
        assert!(!fullscreen_covers_output(left, filled, false, true));
        assert!(!fullscreen_covers_output(left, filled, true, false));
    }

    #[test]
    fn adaptive_sync_follows_yes_and_the_covered_output_only() {
        use crate::output::{OutputModeInfo, OutputState};
        use crate::types::{Size, Subpixel};
        use crate::wayland::xdg_shell::ToplevelHandle;
        use wayland_server::Display;

        let tmp = tempfile::tempdir().unwrap();
        let display: Display<GefachState> = Display::new().unwrap();
        let mut state = GefachState::new(
            display.handle(),
            "vrr".into(),
            None,
            Some(tmp.path().to_path_buf()),
            false,
        );
        let mode = OutputModeInfo {
            width: 800,
            height: 600,
            refresh_mhz: 144_000,
            preferred: true,
        };
        for (name, x) in [("DP-1", 0), ("DP-2", 800)] {
            state.outputs.push(OutputState::new(
                &display.handle(),
                name.into(),
                name.into(),
                (300, 200),
                Subpixel::Unknown,
                vec![mode],
                mode,
                Point::new(x, 0),
                Transform::Normal,
                1.0,
                state.outputs.is_empty(),
            ));
        }
        let tl = ToplevelHandle::default();
        tl.inner.lock().unwrap().geometry =
            Some(Rectangle::new(Point::new(0, 0), Size::new(800, 600)));
        let id = state.register_new_view(tl, false);
        let idx = state.view_index_by_id(id).unwrap();
        state.views[idx].location = Point::new(0, 0);
        state.views[idx].fullscreen = true;

        state.rc.adaptive_sync = false;
        assert!(!output_wants_adaptive_sync(&state, "DP-1"));
        assert!(!output_wants_adaptive_sync(&state, "DP-2"));

        state.rc.adaptive_sync = true;
        assert!(output_wants_adaptive_sync(&state, "DP-1"));
        assert!(!output_wants_adaptive_sync(&state, "DP-2"));

        state.views[idx].shaded = true;
        assert!(!output_wants_adaptive_sync(&state, "DP-1"));
        state.views[idx].shaded = false;
        state.views[idx].minimized = true;
        assert!(!output_wants_adaptive_sync(&state, "DP-1"));
        state.views[idx].minimized = false;

        state.views[idx].workspace = 1;
        assert!(!output_wants_adaptive_sync(&state, "DP-1"));
        state.views[idx].workspace = 0;

        state.views[idx].location = Point::new(800, 0);
        assert!(!output_wants_adaptive_sync(&state, "DP-1"));
        assert!(output_wants_adaptive_sync(&state, "DP-2"));
    }

    #[test]
    fn unique_output_name_preserves_unique_and_disambiguates_collisions() {
        let card1 = Path::new("/dev/dri/card1");
        assert_eq!(unique_output_name("DP-1", card1, &["HDMI-A-1"]), "DP-1");
        assert_eq!(unique_output_name("HDMI-A-1", card1, &["HDMI-A-1"]), "card1-HDMI-A-1");
        assert_eq!(
            unique_output_name("HDMI-A-1", card1, &["HDMI-A-1", "card1-HDMI-A-1"]),
            "card1-HDMI-A-1-2"
        );
    }
}
