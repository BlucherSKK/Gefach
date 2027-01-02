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
//! Text input, input method, virtual pointer and keyboard, tablet, and security context.

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;

use calloop::channel::{Channel, Sender};
use wayland_protocols::wp::security_context::v1::server::{
    wp_security_context_manager_v1::{self, WpSecurityContextManagerV1},
    wp_security_context_v1::{self, WpSecurityContextV1},
};
use wayland_protocols::wp::tablet::zv2::server::{
    zwp_tablet_manager_v2::{self, ZwpTabletManagerV2},
    zwp_tablet_pad_group_v2::ZwpTabletPadGroupV2,
    zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
    zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
    zwp_tablet_pad_v2::{self, ButtonState as PadButtonState, ZwpTabletPadV2},
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, Type as ToolType, ZwpTabletToolV2},
    zwp_tablet_v2::{self, ZwpTabletV2},
};
use wayland_protocols::wp::text_input::zv3::server::{
    zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3},
    zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
};
use wayland_protocols_misc::zwp_input_method_v2::server::{
    zwp_input_method_keyboard_grab_v2::{self, ZwpInputMethodKeyboardGrabV2},
    zwp_input_method_manager_v2::{self, ZwpInputMethodManagerV2},
    zwp_input_method_v2::{self, ZwpInputMethodV2},
    zwp_input_popup_surface_v2::{self, ZwpInputPopupSurfaceV2},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::server::{
    zwp_virtual_keyboard_manager_v1::{self, ZwpVirtualKeyboardManagerV1},
    zwp_virtual_keyboard_v1::{self, ZwpVirtualKeyboardV1},
};
use wayland_protocols_wlr::virtual_pointer::v1::server::{
    zwlr_virtual_pointer_manager_v1::{self, ZwlrVirtualPointerManagerV1},
    zwlr_virtual_pointer_v1::{self, ZwlrVirtualPointerV1},
};
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_keyboard::{KeyState as WlKeyState, KeymapFormat};
use wayland_server::protocol::wl_pointer::{Axis, ButtonState as WlButtonState};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::input::{AxisSource, ButtonState, InputEvent, KeyState, handle_input_event};
use crate::state::{GefachState, SandboxMeta, client_is_sandboxed};
use crate::types::next_serial;

struct TextInput {
    resource: ZwpTextInputV3,
    surface: Option<WlSurface>,
    enabled: bool,
    surrounding: Option<(String, i32, i32)>,
    cursor: Option<(i32, i32, i32, i32)>,
    serial: u32,
}

pub struct PendingText {
    enable: Option<bool>,
    surrounding: Option<(String, i32, i32)>,
    pub cursor: Option<(i32, i32, i32, i32)>,
    content_hint: ContentHint,
    content_purpose: ContentPurpose,
}

struct ImPending {
    commit: Option<String>,
    preedit: Option<(String, i32, i32)>,
    delete: Option<(u32, u32)>,
}

struct SecPending {
    listen: Option<OwnedFd>,
    close: Option<OwnedFd>,
    engine: Option<String>,
    app_id: Option<String>,
    instance: Option<String>,
    engine_set: bool,
    app_set: bool,
    instance_set: bool,
    committed: bool,
}

struct TabletBinding {
    seat: ZwpTabletSeatV2,
    tablet: Option<ZwpTabletV2>,
    tools: HashMap<u64, ZwpTabletToolV2>,
    pad: Option<PadBinding>,
}

struct PadBinding {
    pad: ZwpTabletPadV2,
    /// Kept so the pad group object stays alive after `done`.
    #[allow(dead_code)]
    group: ZwpTabletPadGroupV2,
    rings: Vec<ZwpTabletPadRingV2>,
    /// Kept so strip objects stay alive after `done`.
    #[allow(dead_code)]
    strips: Vec<ZwpTabletPadStripV2>,
}

pub struct InputExtState {
    text_inputs: Vec<TextInput>,
    pub pending: HashMap<ObjectId, PendingText>,
    im: Option<ZwpInputMethodV2>,
    im_grab: Option<ZwpInputMethodKeyboardGrabV2>,
    im_pending: ImPending,
    im_serial: u32,
    popups: Vec<ZwpInputPopupSurfaceV2>,
    focused_text: Option<ObjectId>,
    sandbox_tx: Sender<(UnixStream, SandboxMeta)>,
    sandbox_rx: Option<Channel<(UnixStream, SandboxMeta)>>,
    tablets: Vec<TabletBinding>,
}

impl InputExtState {
    pub fn new(
        display: &DisplayHandle,
        sandbox_tx: Sender<(UnixStream, SandboxMeta)>,
        sandbox_rx: Channel<(UnixStream, SandboxMeta)>,
    ) -> Self {
        let _ = display.create_global::<GefachState, ZwpTextInputManagerV3, ()>(1, ());
        let _ = display.create_global::<GefachState, ZwpInputMethodManagerV2, ()>(1, ());
        let _ = display.create_global::<GefachState, ZwlrVirtualPointerManagerV1, ()>(2, ());
        let _ = display.create_global::<GefachState, ZwpVirtualKeyboardManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ZwpTabletManagerV2, ()>(1, ());
        let _ = display.create_global::<GefachState, WpSecurityContextManagerV1, ()>(1, ());
        Self {
            text_inputs: Vec::new(),
            pending: HashMap::new(),
            im: None,
            im_grab: None,
            im_pending: ImPending {
                commit: None,
                preedit: None,
                delete: None,
            },
            im_serial: 0,
            popups: Vec::new(),
            focused_text: None,
            sandbox_tx,
            sandbox_rx: Some(sandbox_rx),
            tablets: Vec::new(),
        }
    }

    pub fn take_sandbox_rx(&mut self) -> Option<Channel<(UnixStream, SandboxMeta)>> {
        self.sandbox_rx.take()
    }
}

fn pending_of(state: &mut GefachState, id: ObjectId) -> &mut PendingText {
    state.labwc.input.pending.entry(id).or_insert_with(|| PendingText {
        enable: None,
        surrounding: None,
        cursor: None,
        content_hint: ContentHint::empty(),
        content_purpose: ContentPurpose::Normal,
    })
}

/// Keyboard focus moved. Text inputs on the new surface receive `enter`.
pub fn ime_surface_focus(state: &mut GefachState, surface: Option<WlSurface>) {
    let prev = state.labwc.input.focused_text.clone();
    for text in &mut state.labwc.input.text_inputs {
        if let Some(old) = text.surface.clone() {
            if text.resource.is_alive() && Some(text.resource.id()) == prev.as_ref().cloned() {
                text.resource.leave(&old);
                text.enabled = false;
            }
        }
    }
    state.labwc.input.focused_text = None;
    if let Some(im) = state.labwc.input.im.clone() {
        if im.is_alive() {
            im.deactivate();
            state.labwc.input.im_serial = state.labwc.input.im_serial.wrapping_add(1);
            im.done();
        }
    }
    let Some(surface) = surface else {
        return;
    };
    let Some(client) = surface.client() else {
        return;
    };
    let entered = state.labwc.input.text_inputs.iter().find_map(|text| {
        if text.resource.is_alive() && text.resource.client().as_ref() == Some(&client) {
            text.resource.enter(&surface);
            Some(text.resource.id())
        } else {
            None
        }
    });
    if let Some(id) = entered {
        state.labwc.input.focused_text = Some(id.clone());
        if let Some(slot) = state.labwc.input.text_inputs.iter_mut().find(|t| t.resource.id() == id)
        {
            slot.surface = Some(surface);
        }
    }
}

pub fn ime_grabbed(state: &GefachState) -> bool {
    state.labwc.input.im_grab.as_ref().is_some_and(Resource::is_alive)
}

pub fn forward_grab_key(
    state: &mut GefachState,
    keycode: u32,
    pressed: bool,
    serial: u32,
    time: u32,
) {
    let Some(grab) = state.labwc.input.im_grab.clone() else {
        return;
    };
    if !grab.is_alive() {
        return;
    }
    let st = if pressed {
        WlKeyState::Pressed
    } else {
        WlKeyState::Released
    };
    grab.key(serial, time, keycode, st);
}

pub fn tablet_proximity(
    state: &mut GefachState,
    serial: u64,
    tool_kind: u32,
    name: &str,
    path: &str,
    entering: bool,
    x: f64,
    y: f64,
    pressure: f64,
) {
    let Some(surface) = state
        .seat
        .pointer
        .focused_surface()
        .cloned()
        .or_else(|| state.surface_under(state.cursor_pos).map(|(s, _)| s))
    else {
        if !entering {
            for binding in &state.labwc.input.tablets {
                if let Some(tool) = binding.tools.get(&serial) {
                    if tool.is_alive() {
                        tool.proximity_out();
                        tool.frame(state.now_msec());
                    }
                }
            }
        }
        return;
    };
    let Some(client) = surface.client() else {
        return;
    };
    let time = state.now_msec();
    let dh = state.display_handle.clone();
    for binding in &mut state.labwc.input.tablets {
        if binding.seat.client().as_ref() != Some(&client) {
            continue;
        }
        if binding.tablet.is_none() {
            if let Ok(tablet) = client.create_resource::<ZwpTabletV2, (), GefachState>(&dh, 1, ()) {
                binding.seat.tablet_added(&tablet);
                tablet.name(name.to_string());
                tablet.path(path.to_string());
                tablet.done();
                binding.tablet = Some(tablet);
            }
        }
        if !binding.tools.contains_key(&serial) {
            if let Ok(tool) =
                client.create_resource::<ZwpTabletToolV2, u64, GefachState>(&dh, 1, serial)
            {
                binding.seat.tool_added(&tool);
                let kind = match tool_kind {
                    1 => ToolType::Eraser,
                    2 => ToolType::Brush,
                    3 => ToolType::Pencil,
                    4 => ToolType::Airbrush,
                    5 => ToolType::Mouse,
                    6 => ToolType::Lens,
                    _ => ToolType::Pen,
                };
                tool._type(kind);
                tool.hardware_serial((serial >> 32) as u32, serial as u32);
                tool.done();
                binding.tools.insert(serial, tool);
            }
        }
        let Some(tablet) = binding.tablet.clone() else {
            continue;
        };
        let Some(tool) = binding.tools.get(&serial).cloned() else {
            continue;
        };
        if entering {
            let wl_serial = next_serial();
            tool.proximity_in(wl_serial, &tablet, &surface);
            tool.motion(x, y);
            tool.pressure((pressure.clamp(0.0, 1.0) * 65535.0) as u32);
            tool.frame(time);
        } else {
            tool.proximity_out();
            tool.frame(time);
        }
    }
}

pub fn tablet_motion(state: &mut GefachState, serial: u64, x: f64, y: f64, pressure: f64) {
    let time = state.now_msec();
    for binding in &state.labwc.input.tablets {
        if let Some(tool) = binding.tools.get(&serial) {
            if tool.is_alive() {
                tool.motion(x, y);
                tool.pressure((pressure.clamp(0.0, 1.0) * 65535.0) as u32);
                tool.frame(time);
            }
        }
    }
}

pub fn tablet_tip(state: &mut GefachState, serial: u64, down: bool) {
    let time = state.now_msec();
    let wl_serial = next_serial();
    if down {
        state.note_user_serial(wl_serial);
    }
    for binding in &state.labwc.input.tablets {
        if let Some(tool) = binding.tools.get(&serial) {
            if tool.is_alive() {
                if down {
                    tool.down(wl_serial);
                } else {
                    tool.up();
                }
                tool.frame(time);
            }
        }
    }
}

pub fn tablet_pad_button(
    state: &mut GefachState,
    path: &str,
    button: u32,
    pressed: bool,
    time: u32,
) {
    ensure_pads(state, path, button + 1, 0, 0);
    let st = if pressed {
        PadButtonState::Pressed
    } else {
        PadButtonState::Released
    };
    for binding in &state.labwc.input.tablets {
        if let Some(pad) = &binding.pad {
            if pad.pad.is_alive() {
                pad.pad.button(time, button, st);
            }
        }
    }
}

fn ensure_pads(state: &mut GefachState, path: &str, buttons: u32, rings: u32, strips: u32) {
    let dh = state.display_handle.clone();
    for binding in &mut state.labwc.input.tablets {
        if binding.pad.is_some() {
            continue;
        }
        let Some(client) = binding.seat.client() else {
            continue;
        };
        let Ok(pad) = client.create_resource::<ZwpTabletPadV2, (), GefachState>(&dh, 1, ()) else {
            continue;
        };
        let Ok(group) = client.create_resource::<ZwpTabletPadGroupV2, (), GefachState>(&dh, 1, ())
        else {
            continue;
        };
        binding.seat.pad_added(&pad);
        pad.path(path.to_string());
        pad.buttons(buttons.max(1));
        pad.group(&group);
        let mut ring_objs = Vec::new();
        for _ in 0..rings {
            if let Ok(ring) =
                client.create_resource::<ZwpTabletPadRingV2, (), GefachState>(&dh, 1, ())
            {
                group.ring(&ring);
                ring_objs.push(ring);
            }
        }
        let mut strip_objs = Vec::new();
        for _ in 0..strips {
            if let Ok(strip) =
                client.create_resource::<ZwpTabletPadStripV2, (), GefachState>(&dh, 1, ())
            {
                group.strip(&strip);
                strip_objs.push(strip);
            }
        }
        group.modes(1);
        group.done();
        pad.done();
        binding.pad = Some(PadBinding {
            pad,
            group,
            rings: ring_objs,
            strips: strip_objs,
        });
    }
}

pub fn tablet_pad_ring(
    state: &mut GefachState,
    path: &str,
    number: u32,
    degrees: Option<f64>,
    time: u32,
) {
    ensure_pads(state, path, 1, number + 1, 0);
    for binding in &state.labwc.input.tablets {
        if let Some(pad) = &binding.pad {
            if let Some(ring) = pad.rings.get(number as usize) {
                if let Some(angle) = degrees {
                    ring.angle(angle);
                } else {
                    ring.stop();
                }
                ring.frame(time);
            }
        }
    }
}

fn spawn_listener(
    listen: OwnedFd,
    close: OwnedFd,
    tx: Sender<(UnixStream, SandboxMeta)>,
    meta: SandboxMeta,
) {
    let listener = UnixListener::from(listen);
    let _ = listener.set_nonblocking(true);
    std::thread::spawn(move || {
        let close_fd = close.as_raw_fd();
        let listen_fd = listener.as_raw_fd();
        loop {
            let mut fds = [
                libc::pollfd {
                    fd: listen_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: close_fd,
                    events: libc::POLLIN | libc::POLLHUP,
                    revents: 0,
                },
            ];
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if fds[1].revents != 0 {
                break;
            }
            if fds[0].revents & libc::POLLIN != 0 {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = tx.send((stream, meta.clone()));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
            }
        }
    });
}

impl GlobalDispatch<ZwpTextInputManagerV3, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpTextInputManagerV3>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpTextInputManagerV3, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput {
            id,
            ..
        } = request
        {
            let resource = data_init.init(id, ());
            state.labwc.input.text_inputs.push(TextInput {
                resource,
                surface: None,
                enabled: false,
                surrounding: None,
                cursor: None,
                serial: 0,
            });
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let id = resource.id();
        match request {
            zwp_text_input_v3::Request::Destroy => {
                state.labwc.input.text_inputs.retain(|t| t.resource != *resource);
                state.labwc.input.pending.remove(&id);
            }
            zwp_text_input_v3::Request::Enable => pending_of(state, id).enable = Some(true),
            zwp_text_input_v3::Request::Disable => pending_of(state, id).enable = Some(false),
            zwp_text_input_v3::Request::SetSurroundingText {
                text,
                cursor,
                anchor,
            } => {
                pending_of(state, id).surrounding = Some((text, cursor, anchor));
            }
            zwp_text_input_v3::Request::SetCursorRectangle {
                x,
                y,
                width,
                height,
            } => {
                pending_of(state, id).cursor = Some((x, y, width, height));
            }
            zwp_text_input_v3::Request::SetContentType {
                hint,
                purpose,
            } => {
                let slot = pending_of(state, id);
                slot.content_hint = match hint {
                    WEnum::Value(v) => v,
                    WEnum::Unknown(bits) => ContentHint::from_bits_truncate(bits),
                };
                slot.content_purpose = match purpose {
                    WEnum::Value(v) => v,
                    WEnum::Unknown(_) => ContentPurpose::Normal,
                };
            }
            zwp_text_input_v3::Request::Commit => {
                let pending = state.labwc.input.pending.remove(&id).unwrap_or(PendingText {
                    enable: None,
                    surrounding: None,
                    cursor: None,
                    content_hint: ContentHint::empty(),
                    content_purpose: ContentPurpose::Normal,
                });
                if let Some(text) =
                    state.labwc.input.text_inputs.iter_mut().find(|t| t.resource.id() == id)
                {
                    if let Some(enabled) = pending.enable {
                        text.enabled = enabled;
                    }
                    if let Some(s) = pending.surrounding.clone() {
                        text.surrounding = Some(s);
                    }
                    if let Some(c) = pending.cursor {
                        text.cursor = Some(c);
                    }
                }
                let enabled = state
                    .labwc
                    .input
                    .text_inputs
                    .iter()
                    .find(|t| t.resource.id() == id)
                    .is_some_and(|t| t.enabled);
                let im = state.labwc.input.im.clone();
                if let Some(im) = im.filter(|im| im.is_alive()) {
                    if enabled {
                        im.activate();
                        if let Some((text, cursor, anchor)) = pending.surrounding {
                            im.surrounding_text(text, cursor as u32, anchor as u32);
                        }
                        im.content_type(pending.content_hint, pending.content_purpose);
                        if let Some((x, y, w, h)) = pending.cursor {
                            state.labwc.input.popups.retain(|popup| popup.is_alive());
                            for popup in &state.labwc.input.popups {
                                popup.text_input_rectangle(x, y, w, h);
                            }
                        }
                    } else if pending.enable == Some(false) {
                        im.deactivate();
                    }
                    state.labwc.input.im_serial = state.labwc.input.im_serial.wrapping_add(1);
                    im.done();
                }
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &ZwpTextInputV3,
        _: &(),
    ) {
        // `kill -9` does not send `destroy`. Drop the pending commit and the
        // object or the next client that reuses this id inherits them.
        state.labwc.input.text_inputs.retain(|t| t.resource.id() != resource.id());
        state.labwc.input.pending.remove(&resource.id());
        if state.labwc.input.focused_text.as_ref() == Some(&resource.id()) {
            state.labwc.input.focused_text = None;
        }
    }
}

impl GlobalDispatch<ZwpInputMethodManagerV2, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpInputMethodManagerV2>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwpInputMethodManagerV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpInputMethodManagerV2,
        request: zwp_input_method_manager_v2::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_input_method_manager_v2::Request::Destroy => {}
            zwp_input_method_manager_v2::Request::GetInputMethod {
                input_method,
                ..
            } => {
                let im = data_init.init(input_method, ());
                if state.labwc.input.im.as_ref().is_some_and(Resource::is_alive) {
                    im.unavailable();
                } else {
                    state.labwc.input.im = Some(im);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpInputMethodV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpInputMethodV2,
        request: zwp_input_method_v2::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_input_method_v2::Request::Destroy => {
                if state.labwc.input.im.as_ref() == Some(resource) {
                    state.labwc.input.im = None;
                    state.labwc.input.im_grab = None;
                }
            }
            zwp_input_method_v2::Request::CommitString {
                text,
            } => {
                state.labwc.input.im_pending.commit = Some(text);
            }
            zwp_input_method_v2::Request::SetPreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                state.labwc.input.im_pending.preedit = Some((text, cursor_begin, cursor_end));
            }
            zwp_input_method_v2::Request::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                state.labwc.input.im_pending.delete = Some((before_length, after_length));
            }
            zwp_input_method_v2::Request::Commit {
                ..
            } => {
                let pending = std::mem::replace(
                    &mut state.labwc.input.im_pending,
                    ImPending {
                        commit: None,
                        preedit: None,
                        delete: None,
                    },
                );
                let focused = state.labwc.input.focused_text.clone();
                if let Some(text) = state.labwc.input.text_inputs.iter_mut().find(|t| {
                    t.enabled && t.resource.is_alive() && Some(t.resource.id()) == focused
                }) {
                    if let Some((pre, begin, end)) = pending.preedit {
                        text.resource.preedit_string(Some(pre), begin, end);
                    }
                    if let Some(commit) = pending.commit {
                        text.resource.commit_string(Some(commit));
                    }
                    if let Some((before, after)) = pending.delete {
                        text.resource.delete_surrounding_text(before, after);
                    }
                    text.serial = text.serial.wrapping_add(1);
                    let serial = text.serial;
                    text.resource.done(serial);
                }
            }
            zwp_input_method_v2::Request::GetInputPopupSurface {
                id,
                ..
            } => {
                let popup = data_init.init(id, ());
                state.labwc.input.popups.push(popup);
            }
            zwp_input_method_v2::Request::GrabKeyboard {
                keyboard,
            } => {
                let grab = data_init.init(keyboard, ());
                state.seat.keyboard.forward_to_focus = false;
                state.labwc.input.im_grab = Some(grab.clone());
                if let Ok(mut file) = tempfile::tempfile() {
                    use std::io::{Seek, SeekFrom, Write};
                    let text = state.seat.keyboard.keymap_string();
                    let _ = file.write_all(text.as_bytes());
                    let _ = file.write_all(&[0]);
                    let _ = file.seek(SeekFrom::Start(0));
                    grab.keymap(KeymapFormat::XkbV1, file.as_fd(), (text.len() + 1) as u32);
                }
                let (rate, delay) = state.seat.keyboard.repeat_pair();
                grab.repeat_info(rate, delay);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpInputPopupSurfaceV2, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpInputPopupSurfaceV2,
        _: zwp_input_popup_surface_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpInputMethodKeyboardGrabV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpInputMethodKeyboardGrabV2,
        request: zwp_input_method_keyboard_grab_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_input_method_keyboard_grab_v2::Request::Release = request {
            if state.labwc.input.im_grab.as_ref() == Some(resource) {
                state.labwc.input.im_grab = None;
                state.seat.keyboard.forward_to_focus = true;
            }
        }
    }
}

impl GlobalDispatch<ZwlrVirtualPointerManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrVirtualPointerManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwlrVirtualPointerManagerV1,
        request: zwlr_virtual_pointer_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointer {
                id,
                ..
            }
            | zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointerWithOutput {
                id,
                ..
            } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrVirtualPointerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrVirtualPointerV1,
        request: zwlr_virtual_pointer_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let now = state.now_msec();
        match request {
            zwlr_virtual_pointer_v1::Request::Motion {
                dx,
                dy,
                ..
            } => {
                let (dx, dy) = (f64::from(dx), f64::from(dy));
                handle_input_event(
                    state,
                    InputEvent::PointerMotion {
                        dx,
                        dy,
                        time_msec: now,
                    },
                );
            }
            zwlr_virtual_pointer_v1::Request::MotionAbsolute {
                x,
                y,
                x_extent,
                y_extent,
                ..
            } => {
                let nx = if x_extent == 0 {
                    0.0
                } else {
                    f64::from(x) / f64::from(x_extent)
                };
                let ny = if y_extent == 0 {
                    0.0
                } else {
                    f64::from(y) / f64::from(y_extent)
                };
                handle_input_event(
                    state,
                    InputEvent::PointerMotionAbsolute {
                        norm_x: nx,
                        norm_y: ny,
                        time_msec: now,
                    },
                );
            }
            zwlr_virtual_pointer_v1::Request::Button {
                button,
                state: st,
                ..
            } => {
                let pressed = matches!(st, WEnum::Value(WlButtonState::Pressed));
                handle_input_event(
                    state,
                    InputEvent::PointerButton {
                        button_code: button,
                        state: if pressed {
                            ButtonState::Pressed
                        } else {
                            ButtonState::Released
                        },
                        time_msec: now,
                    },
                );
            }
            zwlr_virtual_pointer_v1::Request::Axis {
                axis,
                value,
                ..
            } => {
                let amount = f64::from(value);
                let vertical = if matches!(axis, WEnum::Value(Axis::VerticalScroll)) {
                    amount
                } else {
                    0.0
                };
                let horizontal = if matches!(axis, WEnum::Value(Axis::HorizontalScroll)) {
                    amount
                } else {
                    0.0
                };
                handle_input_event(
                    state,
                    InputEvent::PointerAxis {
                        horizontal,
                        vertical,
                        horizontal_v120: None,
                        vertical_v120: None,
                        source: AxisSource::Wheel,
                        time_msec: now,
                    },
                );
            }
            zwlr_virtual_pointer_v1::Request::Frame => state.seat.pointer.frame(),
            _ => {}
        }
    }
}

impl GlobalDispatch<ZwpVirtualKeyboardManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpVirtualKeyboardManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpVirtualKeyboardManagerV1,
        request: zwp_virtual_keyboard_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_virtual_keyboard_manager_v1::Request::CreateVirtualKeyboard {
            id,
            ..
        } = request
        {
            data_init.init(id, ());
        }
    }
}

impl Dispatch<ZwpVirtualKeyboardV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpVirtualKeyboardV1,
        request: zwp_virtual_keyboard_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_virtual_keyboard_v1::Request::Keymap {
                fd,
                ..
            } => drop(fd),
            zwp_virtual_keyboard_v1::Request::Key {
                time,
                key,
                state: st,
            } => {
                let pressed = st != 0;
                handle_input_event(
                    state,
                    InputEvent::Keyboard {
                        keycode: key,
                        state: if pressed {
                            KeyState::Pressed
                        } else {
                            KeyState::Released
                        },
                        time_msec: time,
                    },
                );
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<ZwpTabletManagerV2, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpTabletManagerV2>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpTabletManagerV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpTabletManagerV2,
        request: zwp_tablet_manager_v2::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_tablet_manager_v2::Request::GetTabletSeat {
            tablet_seat,
            ..
        } = request
        {
            let seat = data_init.init(tablet_seat, ());
            state.labwc.input.tablets.push(TabletBinding {
                seat,
                tablet: None,
                tools: HashMap::new(),
                pad: None,
            });
        }
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpTabletSeatV2,
        request: zwp_tablet_seat_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_tablet_seat_v2::Request::Destroy = request {
            state.labwc.input.tablets.retain(|t| t.seat != *resource);
        }
    }
}

impl Dispatch<ZwpTabletV2, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletV2,
        _: zwp_tablet_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletToolV2, u64> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpTabletToolV2,
        request: zwp_tablet_tool_v2::Request,
        serial: &u64,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_tablet_tool_v2::Request::Destroy = request {
            for binding in &mut state.labwc.input.tablets {
                binding.tools.retain(|k, v| *k != *serial && v != resource);
            }
        }
    }
}

impl Dispatch<ZwpTabletPadV2, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletPadV2,
        _: zwp_tablet_pad_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletPadGroupV2,
        _: wayland_protocols::wp::tablet::zv2::server::zwp_tablet_pad_group_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletPadRingV2, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletPadRingV2,
        _: wayland_protocols::wp::tablet::zv2::server::zwp_tablet_pad_ring_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletPadStripV2, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletPadStripV2,
        _: wayland_protocols::wp::tablet::zv2::server::zwp_tablet_pad_strip_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<WpSecurityContextManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpSecurityContextManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<WpSecurityContextManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &WpSecurityContextManagerV1,
        request: wp_security_context_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_security_context_manager_v1::Request::Destroy => {}
            wp_security_context_manager_v1::Request::CreateListener {
                id,
                listen_fd,
                close_fd,
            } => {
                if client_is_sandboxed(client) {
                    resource.post_error(
                        wp_security_context_manager_v1::Error::Nested,
                        "nested security contexts are forbidden",
                    );
                    return;
                }
                data_init.init(
                    id,
                    Arc::new(std::sync::Mutex::new(SecPending {
                        listen: Some(listen_fd),
                        close: Some(close_fd),
                        engine: None,
                        app_id: None,
                        instance: None,
                        engine_set: false,
                        app_set: false,
                        instance_set: false,
                        committed: false,
                    })),
                );
                let _ = state;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpSecurityContextV1, Arc<std::sync::Mutex<SecPending>>> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &WpSecurityContextV1,
        request: wp_security_context_v1::Request,
        data: &Arc<std::sync::Mutex<SecPending>>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let mut pending = data.lock().unwrap();
        if pending.committed && !matches!(request, wp_security_context_v1::Request::Destroy) {
            resource.post_error(
                wp_security_context_v1::Error::AlreadyUsed,
                "security context committed",
            );
            return;
        }
        match request {
            wp_security_context_v1::Request::Destroy => {}
            wp_security_context_v1::Request::SetSandboxEngine {
                name,
            } => {
                if pending.engine_set {
                    resource.post_error(
                        wp_security_context_v1::Error::AlreadySet,
                        "engine already set",
                    );
                    return;
                }
                pending.engine_set = true;
                pending.engine = Some(name);
            }
            wp_security_context_v1::Request::SetAppId {
                app_id,
            } => {
                if pending.app_set {
                    resource.post_error(
                        wp_security_context_v1::Error::AlreadySet,
                        "app_id already set",
                    );
                    return;
                }
                pending.app_set = true;
                pending.app_id = Some(app_id);
            }
            wp_security_context_v1::Request::SetInstanceId {
                instance_id,
            } => {
                if pending.instance_set {
                    resource.post_error(
                        wp_security_context_v1::Error::AlreadySet,
                        "instance already set",
                    );
                    return;
                }
                pending.instance_set = true;
                pending.instance = Some(instance_id);
            }
            wp_security_context_v1::Request::Commit => {
                pending.committed = true;
                let listen = pending.listen.take();
                let close = pending.close.take();
                let meta = SandboxMeta {
                    engine: pending.engine.clone(),
                    app_id: pending.app_id.clone(),
                    instance: pending.instance.clone(),
                };
                if let (Some(listen), Some(close)) = (listen, close) {
                    spawn_listener(listen, close, state.labwc.input.sandbox_tx.clone(), meta);
                }
            }
            _ => {}
        }
    }
}
