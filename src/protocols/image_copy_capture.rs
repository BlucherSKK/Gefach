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
//! `ext-image-copy-capture-v1` and `ext-image-capture-source-v1`.
//!
//! xdg-desktop-portal-wlr 0.8 prefers these protocols when the copy-capture
//! global exists. Output capture also needs the output source manager, and
//! window capture needs the foreign-toplevel source manager. Only shared-memory
//! XRGB8888 and ARGB8888 are advertised, so the portal uses `WL_SHM` rather than
//! a DMA-BUF path this compositor does not fill.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::debug;
use wayland_protocols::ext::image_capture_source::v1::server::{
    ext_foreign_toplevel_image_capture_source_manager_v1::{
        self, ExtForeignToplevelImageCaptureSourceManagerV1,
    },
    ext_image_capture_source_v1::{self, ExtImageCaptureSourceV1},
    ext_output_image_capture_source_manager_v1::{self, ExtOutputImageCaptureSourceManagerV1},
};
use wayland_protocols::ext::image_copy_capture::v1::server::{
    ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1},
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
    ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_output::Transform;
use wayland_server::protocol::wl_shm::Format;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, Resource, WEnum};

use crate::state::GefachState;
use crate::types::{Logical, Point, Rectangle, Size};
use crate::wayland::output::OutputHandle;
use crate::wayland::shm::with_shm_buffer_contents_mut;

const PAINT_CURSORS: u32 = 1;

#[derive(Debug, Clone)]
pub enum CaptureSource {
    Output(String),
    View(u64),
    Cursor,
}

pub struct ImageCopyCaptureState {
    _copy_global: GlobalId,
    _output_source_global: GlobalId,
    _toplevel_source_global: GlobalId,
    pub pending: Vec<PendingImageCopy>,
}

pub struct PendingImageCopy {
    pub frame: ExtImageCopyCaptureFrameV1,
    pub output_name: String,
    pub region: Rectangle<i32, Logical>,
    pub dest: Point<i32, Logical>,
    pub buffer: WlBuffer,
    pub cursor: bool,
}

struct SessionData {
    source: CaptureSource,
    width: i32,
    height: i32,
    has_frame: AtomicBool,
}

struct FrameData {
    source: CaptureSource,
    width: i32,
    height: i32,
    buffer: Mutex<Option<WlBuffer>>,
    captured: AtomicBool,
    session: ExtImageCopyCaptureSessionV1,
}

struct CursorSessionData {
    got_session: AtomicBool,
}

impl ImageCopyCaptureState {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            _copy_global: display
                .create_global::<GefachState, ExtImageCopyCaptureManagerV1, ()>(1, ()),
            _output_source_global: display
                .create_global::<GefachState, ExtOutputImageCaptureSourceManagerV1, ()>(1, ()),
            _toplevel_source_global: display
                .create_global::<GefachState, ExtForeignToplevelImageCaptureSourceManagerV1, ()>(
                    1,
                    (),
                ),
            pending: Vec::new(),
        }
    }
}

impl GlobalDispatch<ExtImageCopyCaptureManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: wayland_server::New<ExtImageCopyCaptureManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: wayland_server::New<ExtOutputImageCaptureSourceManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: wayland_server::New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ExtImageCaptureSourceV1, CaptureSource> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtImageCaptureSourceV1,
        _request: ext_image_capture_source_v1::Request,
        _data: &CaptureSource,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ExtOutputImageCaptureSourceManagerV1,
        request: ext_output_image_capture_source_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_output_image_capture_source_manager_v1::Request::CreateSource {
                source,
                output,
            } => {
                let name = OutputHandle::from_resource(&output)
                    .map(|o| o.name())
                    .filter(|name| state.outputs.iter().any(|o| o.name == *name))
                    .unwrap_or_default();
                debug!("ext image capture source for output {name}");
                data_init.init(source, CaptureSource::Output(name));
            }
            ext_output_image_capture_source_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: ext_foreign_toplevel_image_capture_source_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                source,
                toplevel_handle,
            } => {
                let view_id = toplevel_handle.data::<u64>().copied().unwrap_or(0);
                debug!("ext image capture source for toplevel view {view_id}");
                data_init.init(source, CaptureSource::View(view_id));
            }
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtImageCopyCaptureManagerV1,
        request: ext_image_copy_capture_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_manager_v1::Request::CreateSession {
                session,
                source,
                options,
            } => {
                let bits = option_bits(options);
                if bits & !PAINT_CURSORS != 0 {
                    resource.post_error(
                        ext_image_copy_capture_manager_v1::Error::InvalidOption,
                        "invalid image copy capture option",
                    );
                }
                let source_kind =
                    source.data::<CaptureSource>().cloned().unwrap_or(CaptureSource::Cursor);
                let (width, height) = source_size(state, &source_kind);
                let session = data_init.init(
                    session,
                    SessionData {
                        source: source_kind,
                        width,
                        height,
                        has_frame: AtomicBool::new(false),
                    },
                );
                if width <= 0 || height <= 0 {
                    session.stopped();
                } else {
                    send_constraints(&session, width, height);
                }
            }
            ext_image_copy_capture_manager_v1::Request::CreatePointerCursorSession {
                session,
                source,
                pointer: _,
            } => {
                let source_kind =
                    source.data::<CaptureSource>().cloned().unwrap_or(CaptureSource::Cursor);
                let cursor = data_init.init(
                    session,
                    CursorSessionData {
                        got_session: AtomicBool::new(false),
                    },
                );
                send_cursor_metadata(state, &cursor, &source_kind);
            }
            ext_image_copy_capture_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, CursorSessionData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtImageCopyCaptureCursorSessionV1,
        request: ext_image_copy_capture_cursor_session_v1::Request,
        data: &CursorSessionData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_cursor_session_v1::Request::GetCaptureSession {
                session,
            } => {
                if data.got_session.swap(true, Ordering::SeqCst) {
                    resource.post_error(
                        ext_image_copy_capture_cursor_session_v1::Error::DuplicateSession,
                        "get_capture_session already sent",
                    );
                }
                let (width, height) = cursor_buffer_size(state);
                let created = data_init.init(
                    session,
                    SessionData {
                        source: CaptureSource::Cursor,
                        width,
                        height,
                        has_frame: AtomicBool::new(false),
                    },
                );
                if width <= 0 || height <= 0 {
                    created.stopped();
                } else {
                    send_constraints(&created, width, height);
                }
            }
            ext_image_copy_capture_cursor_session_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, SessionData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtImageCopyCaptureSessionV1,
        request: ext_image_copy_capture_session_v1::Request,
        data: &SessionData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_session_v1::Request::CreateFrame {
                frame,
            } => {
                if data.has_frame.swap(true, Ordering::SeqCst) {
                    resource.post_error(
                        ext_image_copy_capture_session_v1::Error::DuplicateFrame,
                        "create_frame before the previous frame was destroyed",
                    );
                }
                data_init.init(
                    frame,
                    FrameData {
                        source: data.source.clone(),
                        width: data.width,
                        height: data.height,
                        buffer: Mutex::new(None),
                        captured: AtomicBool::new(false),
                        session: resource.clone(),
                    },
                );
            }
            ext_image_copy_capture_session_v1::Request::Destroy => {
                let _ = state;
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, FrameData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ExtImageCopyCaptureFrameV1,
        request: ext_image_copy_capture_frame_v1::Request,
        data: &FrameData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                buffer,
            } => {
                if data.captured.load(Ordering::SeqCst) {
                    resource.post_error(
                        ext_image_copy_capture_frame_v1::Error::AlreadyCaptured,
                        "attach_buffer after capture",
                    );
                    return;
                }
                *data.buffer.lock().unwrap() = Some(buffer);
            }
            ext_image_copy_capture_frame_v1::Request::DamageBuffer {
                x,
                y,
                width,
                height,
            } => {
                if data.captured.load(Ordering::SeqCst) {
                    resource.post_error(
                        ext_image_copy_capture_frame_v1::Error::AlreadyCaptured,
                        "damage_buffer after capture",
                    );
                    return;
                }
                if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    resource.post_error(
                        ext_image_copy_capture_frame_v1::Error::InvalidBufferDamage,
                        "invalid buffer damage",
                    );
                }
            }
            ext_image_copy_capture_frame_v1::Request::Capture => {
                if data.captured.swap(true, Ordering::SeqCst) {
                    resource.post_error(
                        ext_image_copy_capture_frame_v1::Error::AlreadyCaptured,
                        "capture already requested",
                    );
                    return;
                }
                let Some(buffer) = data.buffer.lock().unwrap().clone() else {
                    resource.post_error(
                        ext_image_copy_capture_frame_v1::Error::NoBuffer,
                        "capture without buffer",
                    );
                    data.captured.store(false, Ordering::SeqCst);
                    return;
                };
                match plan_copy(state, &data.source, data.width, data.height) {
                    Ok(plan) => {
                        state.mark_output_named_dirty(&plan.output_name);
                        state.image_copy.pending.push(PendingImageCopy {
                            frame: resource.clone(),
                            output_name: plan.output_name,
                            region: plan.region,
                            dest: plan.dest,
                            buffer,
                            cursor: plan.cursor,
                        });
                    }
                    Err(reason) => {
                        resource.failed(reason);
                    }
                }
            }
            ext_image_copy_capture_frame_v1::Request::Destroy => {
                state.image_copy.pending.retain(|p| p.frame != *resource);
                if let Some(session) = data.session.data::<SessionData>() {
                    session.has_frame.store(false, Ordering::SeqCst);
                }
            }
            _ => {}
        }
    }
}

struct CopyPlan {
    output_name: String,
    region: Rectangle<i32, Logical>,
    dest: Point<i32, Logical>,
    cursor: bool,
}

fn plan_copy(
    state: &mut GefachState,
    source: &CaptureSource,
    width: i32,
    height: i32,
) -> Result<CopyPlan, FailureReason> {
    if width <= 0 || height <= 0 {
        return Err(FailureReason::Stopped);
    }
    match source {
        CaptureSource::Cursor => {
            let (cw, ch) = cursor_buffer_size(state);
            if cw != width || ch != height {
                return Err(FailureReason::BufferConstraints);
            }
            let output_name = state
                .output_index_at_point(state.cursor_pos)
                .or_else(|| state.primary_output_index())
                .and_then(|i| state.outputs.get(i))
                .map(|o| o.name.clone())
                .unwrap_or_default();
            if output_name.is_empty() {
                return Err(FailureReason::Stopped);
            }
            Ok(CopyPlan {
                output_name,
                region: Rectangle::new(Point::from((0, 0)), Size::from((cw, ch))),
                dest: Point::from((0, 0)),
                cursor: true,
            })
        }
        CaptureSource::Output(name) => {
            let Some(out) = state.outputs.iter().find(|o| o.enabled && o.name == *name) else {
                return Err(FailureReason::Stopped);
            };
            let logical = out.logical_geometry();
            if logical.size.w != width || logical.size.h != height {
                return Err(FailureReason::BufferConstraints);
            }
            Ok(CopyPlan {
                output_name: name.clone(),
                region: Rectangle::new(Point::from((0, 0)), logical.size),
                dest: Point::from((0, 0)),
                cursor: false,
            })
        }
        CaptureSource::View(id) => {
            let Some(view) = state.views.iter().find(|v| v.id == *id && v.is_alive()) else {
                return Err(FailureReason::Stopped);
            };
            let outer = view.outer_geometry(&state.theme, &state.rc);
            if outer.size.w != width || outer.size.h != height {
                return Err(FailureReason::BufferConstraints);
            }
            let Some(out_idx) = best_output_for_rect(state, outer) else {
                return Err(FailureReason::Stopped);
            };
            let out = &state.outputs[out_idx];
            let out_geo = out.logical_geometry();
            let hit = outer.intersection(out_geo).unwrap_or(outer);
            Ok(CopyPlan {
                output_name: out.name.clone(),
                region: Rectangle::new(
                    Point::new(hit.loc.x - out_geo.loc.x, hit.loc.y - out_geo.loc.y),
                    hit.size,
                ),
                dest: Point::new(hit.loc.x - outer.loc.x, hit.loc.y - outer.loc.y),
                cursor: false,
            })
        }
    }
}

fn best_output_for_rect(state: &GefachState, rect: Rectangle<i32, Logical>) -> Option<usize> {
    let mut best: Option<(usize, i32)> = None;
    for (i, out) in state.outputs.iter().enumerate() {
        if !out.enabled {
            continue;
        }
        let Some(hit) = rect.intersection(out.logical_geometry()) else {
            continue;
        };
        let area = hit.size.w.saturating_mul(hit.size.h);
        if best.is_none_or(|(_, prev)| area > prev) {
            best = Some((i, area));
        }
    }
    best.map(|(i, _)| i).or_else(|| state.primary_output_index())
}

fn source_size(state: &mut GefachState, source: &CaptureSource) -> (i32, i32) {
    match source {
        CaptureSource::Output(name) => state
            .outputs
            .iter()
            .find(|o| o.enabled && o.name == *name)
            .map(|o| {
                let s = o.logical_geometry().size;
                (s.w.max(1), s.h.max(1))
            })
            .unwrap_or((0, 0)),
        CaptureSource::View(id) => state
            .views
            .iter()
            .find(|v| v.id == *id && v.is_alive())
            .map(|v| {
                let s = v.outer_geometry(&state.theme, &state.rc).size;
                (s.w.max(1), s.h.max(1))
            })
            .unwrap_or((0, 0)),
        CaptureSource::Cursor => cursor_buffer_size(state),
    }
}

fn cursor_buffer_size(state: &mut GefachState) -> (i32, i32) {
    let icon = state.cursor_icon;
    let img = state.cursor_manager.get(icon);
    (img.buffer.width.max(1), img.buffer.height.max(1))
}

fn send_constraints(session: &ExtImageCopyCaptureSessionV1, width: i32, height: i32) {
    session.shm_format(Format::Xrgb8888);
    session.shm_format(Format::Argb8888);
    session.buffer_size(width.max(1) as u32, height.max(1) as u32);
    session.done();
}

fn send_cursor_metadata(
    state: &mut GefachState,
    cursor: &ExtImageCopyCaptureCursorSessionV1,
    source: &CaptureSource,
) {
    let icon = state.cursor_icon;
    let pos = state.cursor_pos;
    let (x, y, on_source) = match source {
        CaptureSource::Output(name) => {
            let origin = state
                .outputs
                .iter()
                .find(|o| &o.name == name)
                .map(|o| o.logical_geometry().loc)
                .unwrap_or_default();
            let on = state
                .output_index_at_point(pos)
                .and_then(|i| state.outputs.get(i))
                .is_some_and(|o| &o.name == name);
            (pos.x.round() as i32 - origin.x, pos.y.round() as i32 - origin.y, on)
        }
        CaptureSource::View(id) => {
            let view = state.views.iter().find(|v| v.id == *id);
            let loc =
                view.map(|v| v.outer_geometry(&state.theme, &state.rc).loc).unwrap_or_default();
            let on =
                view.is_some_and(|v| v.outer_geometry(&state.theme, &state.rc).contains_f64(pos));
            (pos.x.round() as i32 - loc.x, pos.y.round() as i32 - loc.y, on)
        }
        CaptureSource::Cursor => (0, 0, true),
    };
    let img = state.cursor_manager.get(icon);
    if on_source {
        cursor.enter();
        cursor.position(x, y);
        cursor.hotspot(img.hotspot.x, img.hotspot.y);
    } else {
        cursor.leave();
    }
}

fn option_bits(options: WEnum<Options>) -> u32 {
    match options {
        WEnum::Value(v) => v.bits(),
        WEnum::Unknown(v) => v,
    }
}

/// Copy a planned frame into its shm buffer and send `ready`.
pub fn finish_image_copy(
    copy: PendingImageCopy,
    fb: &[u8],
    fb_w: u32,
    fb_h: u32,
    cursor: &[u8],
    cursor_w: u32,
    cursor_h: u32,
    tv_sec: u64,
    tv_nsec: u32,
) {
    if !copy.frame.is_alive() {
        return;
    }
    let (src, src_w, src_h) = if copy.cursor {
        (cursor, cursor_w, cursor_h)
    } else {
        (fb, fb_w, fb_h)
    };
    let copied = with_shm_buffer_contents_mut(&copy.buffer, |dst, spec| {
        if spec.format != Format::Xrgb8888 && spec.format != Format::Argb8888 {
            return false;
        }
        if spec.width <= 0 || spec.height <= 0 {
            return false;
        }
        let dst_stride = spec.stride as usize;
        if dst_stride < spec.width as usize * 4 || dst.len() < dst_stride * spec.height as usize {
            return false;
        }
        let covers = copy.dest.x <= 0
            && copy.dest.y <= 0
            && copy.region.loc.x <= 0
            && copy.region.loc.y <= 0
            && copy.region.size.w >= spec.width
            && copy.region.size.h >= spec.height
            && src_w as i32 >= spec.width
            && src_h as i32 >= spec.height;
        if !covers {
            for px in dst.iter_mut() {
                *px = 0;
            }
        }
        blit(
            dst,
            dst_stride,
            spec.width,
            spec.height,
            copy.dest.x,
            copy.dest.y,
            src,
            src_w,
            src_h,
            copy.region,
        )
    })
    .unwrap_or(false);

    if copied {
        copy.frame.transform(Transform::Normal);
        let bw = copy.region.size.w.max(0);
        let bh = copy.region.size.h.max(0);
        copy.frame.damage(copy.dest.x, copy.dest.y, bw, bh);
        let sec_hi = (tv_sec >> 32) as u32;
        let sec_lo = (tv_sec & 0xffff_ffff) as u32;
        copy.frame.presentation_time(sec_hi, sec_lo, tv_nsec);
        copy.frame.ready();
    } else {
        copy.frame.failed(FailureReason::BufferConstraints);
    }
}

fn blit(
    dst: &mut [u8],
    dst_stride: usize,
    dst_w: i32,
    dst_h: i32,
    dest_x: i32,
    dest_y: i32,
    src: &[u8],
    src_w: u32,
    src_h: u32,
    region: Rectangle<i32, Logical>,
) -> bool {
    if src_w == 0 || src_h == 0 || region.size.w <= 0 || region.size.h <= 0 {
        return true;
    }
    let src_stride = src_w as usize * 4;
    for row in 0..region.size.h {
        let sy = region.loc.y + row;
        let dy = dest_y + row;
        if sy < 0 || dy < 0 || sy as u32 >= src_h || dy >= dst_h {
            continue;
        }
        let mut sx = region.loc.x;
        let mut dx = dest_x;
        let mut len = region.size.w;
        if sx < 0 {
            len += sx;
            dx -= sx;
            sx = 0;
        }
        if dx < 0 {
            len += dx;
            sx -= dx;
            dx = 0;
        }
        if sx as u32 >= src_w || dx >= dst_w || len <= 0 {
            continue;
        }
        len = len.min(src_w as i32 - sx).min(dst_w - dx);
        if len <= 0 {
            continue;
        }
        let src_off = sy as usize * src_stride + sx as usize * 4;
        let dst_off = dy as usize * dst_stride + dx as usize * 4;
        let nbytes = len as usize * 4;
        if src_off + nbytes <= src.len() && dst_off + nbytes <= dst.len() {
            dst[dst_off..dst_off + nbytes].copy_from_slice(&src[src_off..src_off + nbytes]);
        }
    }
    true
}
