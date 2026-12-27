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
//! Minimal `zwlr_screencopy_manager_v1` implementation enabling `grim` output capture.

use crate::types::{Logical, Rectangle, Size};
use crate::wayland::output::OutputHandle;
use crate::wayland::shm::with_shm_buffer_contents_mut;
use wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_shm::Format;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, Resource};

use crate::state::GefachState;

pub struct ScreencopyState {
    _global: GlobalId,
    pub pending: Vec<PendingScreencopy>,
}

pub struct PendingScreencopy {
    pub frame: ZwlrScreencopyFrameV1,
    pub output_name: String,
    pub region: Rectangle<i32, Logical>,
    pub overlay_cursor: bool,
    pub buffer: WlBuffer,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub with_damage: bool,
}

#[derive(Debug, Clone)]
pub struct ScreencopyFrameData {
    pub output_name: String,
    pub region: Rectangle<i32, Logical>,
    pub overlay_cursor: bool,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl ScreencopyState {
    pub fn new(display: &DisplayHandle) -> Self {
        let global = display.create_global::<GefachState, ZwlrScreencopyManagerV1, ()>(3, ());
        Self {
            _global: global,
            pending: Vec::new(),
        }
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: wayland_server::New<ZwlrScreencopyManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !crate::state::client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame_id, overlay_cursor, wl_output, sub_region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor != 0, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (
                frame,
                overlay_cursor != 0,
                output,
                Some(Rectangle::new((x, y).into(), Size::from((width, height)))),
            ),
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };

        let Some(out_obj) = OutputHandle::from_resource(&wl_output) else {
            let frame = data_init.init(
                frame_id,
                ScreencopyFrameData {
                    output_name: String::new(),
                    region: Rectangle::default(),
                    overlay_cursor,
                    width: 0,
                    height: 0,
                    stride: 0,
                },
            );
            frame.failed();
            return;
        };

        let output_name = out_obj.name();
        let Some(out_state) = state.outputs.iter().find(|o| o.name == output_name) else {
            let frame = data_init.init(
                frame_id,
                ScreencopyFrameData {
                    output_name,
                    region: Rectangle::default(),
                    overlay_cursor,
                    width: 0,
                    height: 0,
                    stride: 0,
                },
            );
            frame.failed();
            return;
        };

        let logical = out_state.logical_geometry();
        let region = sub_region.unwrap_or_else(|| Rectangle::new((0, 0).into(), logical.size));
        let width = region.size.w.max(1) as u32;
        let height = region.size.h.max(1) as u32;
        let stride = width * 4;

        let frame = data_init.init(
            frame_id,
            ScreencopyFrameData {
                output_name,
                region,
                overlay_cursor,
                width,
                height,
                stride,
            },
        );
        frame.buffer(Format::Xrgb8888, width, height, stride);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ScreencopyFrameData> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &ScreencopyFrameData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_screencopy_frame_v1::Request::Copy {
                buffer,
            } => {
                state.screencopy.pending.push(PendingScreencopy {
                    frame: resource.clone(),
                    output_name: data.output_name.clone(),
                    region: data.region,
                    overlay_cursor: data.overlay_cursor,
                    buffer,
                    width: data.width,
                    height: data.height,
                    stride: data.stride,
                    with_damage: false,
                });
                state.mark_output_named_dirty(&data.output_name);
            }
            zwlr_screencopy_frame_v1::Request::CopyWithDamage {
                buffer,
            } => {
                state.screencopy.pending.push(PendingScreencopy {
                    frame: resource.clone(),
                    output_name: data.output_name.clone(),
                    region: data.region,
                    overlay_cursor: data.overlay_cursor,
                    buffer,
                    width: data.width,
                    height: data.height,
                    stride: data.stride,
                    with_damage: true,
                });
                state.mark_output_named_dirty(&data.output_name);
            }
            zwlr_screencopy_frame_v1::Request::Destroy => {
                state.screencopy.pending.retain(|p| p.frame != *resource);
            }
            _ => {}
        }
    }
}

/// Complete a screencopy frame from an XRGB/ARGB pixel slice of the rendered output.
pub fn finish_screencopy(
    copy: PendingScreencopy,
    pixels: &[u8],
    src_w: u32,
    src_h: u32,
    tv_sec: u64,
    tv_nsec: u32,
) {
    if !copy.frame.is_alive() {
        return;
    }

    let copied = with_shm_buffer_contents_mut(&copy.buffer, |dst, buf_data| {
        let dst_stride = buf_data.stride as usize;
        let row_bytes = (copy.width as usize) * 4;
        if buf_data.height <= 0
            || buf_data.width <= 0
            || dst.len() < dst_stride * copy.height as usize
        {
            return false;
        }
        let ox = copy.region.loc.x.max(0) as u32;
        let oy = copy.region.loc.y.max(0) as u32;
        for y in 0..copy.height {
            let sy = (oy + y).min(src_h.saturating_sub(1)) as usize;
            let sx = ox.min(src_w.saturating_sub(1)) as usize;
            let src_start = (sy * src_w as usize + sx) * 4;
            let src_end = (src_start + row_bytes).min(pixels.len());
            let dst_start = y as usize * dst_stride;
            let n = src_end.saturating_sub(src_start).min(dst_stride);
            if n > 0 {
                dst[dst_start..dst_start + n].copy_from_slice(&pixels[src_start..src_start + n]);
            }
        }
        true
    })
    .unwrap_or(false);

    if copied {
        copy.frame.flags(Flags::empty());
        if copy.with_damage {
            copy.frame.damage(0, 0, copy.width, copy.height);
        }
        let sec_hi = (tv_sec >> 32) as u32;
        let sec_lo = (tv_sec & 0xffff_ffff) as u32;
        copy.frame.ready(sec_hi, sec_lo, tv_nsec);
    } else {
        copy.frame.failed();
    }
}
