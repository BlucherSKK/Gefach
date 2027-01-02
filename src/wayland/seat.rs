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
//! Direct `wl_seat`, `wl_keyboard` (backed by pure-Rust `crates/xkbcommon`),
//! `wl_pointer`, `wl_touch`, `wp_cursor_shape_manager_v1`,
//! `zwp_relative_pointer_manager_v1`, and `zwp_pointer_constraints_v1`.

use std::io::{Seek, SeekFrom, Write};
use std::os::unix::io::{AsFd, OwnedFd};

use wayland_protocols::wp::cursor_shape::v1::server::{
    wp_cursor_shape_device_v1::{self, Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::{self, WpCursorShapeManagerV1},
};
use wayland_protocols::wp::pointer_constraints::zv1::server::{
    zwp_confined_pointer_v1::{self, ZwpConfinedPointerV1},
    zwp_locked_pointer_v1::{self, ZwpLockedPointerV1},
    zwp_pointer_constraints_v1::{self, ZwpPointerConstraintsV1},
};
use wayland_protocols::wp::relative_pointer::zv1::server::{
    zwp_relative_pointer_manager_v1::{self, ZwpRelativePointerManagerV1},
    zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_keyboard::{
    self, KeyState as WlKeyState, KeymapFormat, WlKeyboard,
};
use wayland_server::protocol::wl_pointer::{
    self, Axis as WlAxis, AxisSource as WlAxisSource, ButtonState as WlButtonState, WlPointer,
};
use wayland_server::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::protocol::wl_touch::{self, WlTouch};
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};
use xkbcommon::xkb;

use crate::config::keybind::{ModifiersState, modifier_bit_for_keysym};
use crate::state::GefachState;
use crate::types::{CursorIcon, Logical, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyHandleInfo {
    pub modified_sym: xkb::Keysym,
    pub base_sym: xkb::Keysym,
    pub latin_sym: xkb::Keysym,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFilterResult {
    Intercept,
    Forward,
}

pub struct KeyboardState {
    xkb_ctx: xkb::Context,
    keymap: xkb::Keymap,
    xkb_state: xkb::State,
    layout_str: String,
    keymap_fd: Option<(OwnedFd, u32)>,
    repeat_delay: i32,
    repeat_rate: i32,
    /// When an input-method grab is active, keys stay on the grab.
    pub forward_to_focus: bool,
    active_layout: usize,
    focus: Option<WlSurface>,
    /// `false` when `focus` was stored but `wl_keyboard.enter` was not sent.
    /// That happens inside `wl_client_destroy`: the target is alive, and the
    /// keyboard object cannot take an event until dispatch returns.
    focus_sent: bool,
    resources: Vec<WlKeyboard>,
}

fn create_keymap_fd(text: &str) -> Option<(OwnedFd, u32)> {
    let bytes = text.as_bytes();
    let total = bytes.len() + 1;
    let size_u32 = u32::try_from(total).ok()?;
    let fd: OwnedFd = rustix::fs::memfd_create(
        c"gefach-keymap",
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    )
    .ok()
    .or_else(|| tempfile::tempfile().ok().map(OwnedFd::from))?;
    let mut file = std::fs::File::from(fd);
    file.write_all(bytes).ok()?;
    file.write_all(&[0u8]).ok()?;
    file.flush().ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let owned = OwnedFd::from(file);
    let _ = rustix::fs::fcntl_add_seals(
        &owned,
        rustix::fs::SealFlags::SHRINK
            | rustix::fs::SealFlags::GROW
            | rustix::fs::SealFlags::WRITE
            | rustix::fs::SealFlags::SEAL,
    );
    Some((owned, size_u32))
}

impl KeyboardState {
    pub fn new(layout_str: &str, repeat_delay: i32, repeat_rate: i32) -> Self {
        let xkb_ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(
            &xkb_ctx,
            "",
            "",
            layout_str,
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap_or_else(|| {
            xkb::Keymap::new_from_names(
                &xkb_ctx,
                "",
                "",
                "us",
                "",
                None,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
            .expect("built-in US keymap")
        });
        let keymap_text = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        let keymap_fd = create_keymap_fd(&keymap_text);
        let xkb_state = xkb::State::new(&keymap);
        Self {
            xkb_ctx,
            keymap,
            xkb_state,
            layout_str: layout_str.to_string(),
            keymap_fd,
            repeat_delay: repeat_delay.max(50),
            repeat_rate: repeat_rate.max(1),
            forward_to_focus: true,
            active_layout: 0,
            focus: None,
            focus_sent: true,
            resources: Vec::new(),
        }
    }

    pub fn keymap_string(&self) -> String {
        self.keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
    }

    /// Layout names last passed to [`Self::reload_keymap`], such as `us,ru`.
    pub fn layout_name(&self) -> &str {
        &self.layout_str
    }

    /// Bits in `xkb_state.serialize_mods(STATE_MODS_DEPRESSED)`.
    pub fn depressed_mods(&self) -> u32 {
        self.xkb_state.serialize_mods(xkb::STATE_MODS_DEPRESSED)
    }

    pub fn repeat_pair(&self) -> (i32, i32) {
        (self.repeat_rate, self.repeat_delay)
    }

    pub fn set_repeat_info(&mut self, rate: i32, delay: i32) {
        self.repeat_rate = rate.max(1);
        self.repeat_delay = delay.max(50);
        self.resources.retain(Resource::is_alive);
        for kb in &self.resources {
            if kb.version() >= 4 {
                kb.repeat_info(self.repeat_rate, self.repeat_delay);
            }
        }
    }

    /// Install `layout_str` when it changed. Returns whether the XKB state was reset.
    /// An unchanged map is left alone so Reconfigure does not drop Super and Shift
    /// that are still physically held.
    pub fn reload_keymap(&mut self, layout_str: &str) -> bool {
        if self.layout_str == layout_str {
            return false;
        }
        let Some(km) = xkb::Keymap::new_from_names(
            &self.xkb_ctx,
            "",
            "",
            layout_str,
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        ) else {
            return false;
        };
        self.layout_str = layout_str.to_string();
        let keymap_text = km.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        self.keymap_fd = create_keymap_fd(&keymap_text);
        self.xkb_state = xkb::State::new(&km);
        self.keymap = km;
        self.active_layout =
            self.active_layout.min((self.keymap.num_layouts() as usize).saturating_sub(1));
        self.xkb_state.update_mask(0, 0, 0, 0, 0, self.active_layout as u32);

        self.resources.retain(Resource::is_alive);
        for kb in &self.resources {
            Self::send_keymap_to(self.keymap_fd.as_ref(), kb);
        }
        true
    }

    /// Press modifier keys that are still down after [`Self::reload_keymap`] cleared XKB.
    pub fn replay_held_modifiers(&mut self, keycodes: &std::collections::HashSet<u32>) {
        let mut codes: Vec<u32> = keycodes.iter().copied().collect();
        codes.sort_unstable();
        for code in codes {
            let xkb_code = xkb::Keycode::new(code.saturating_add(8));
            let sym = self
                .keymap
                .key_get_syms_by_level(xkb_code, 0, 0)
                .first()
                .copied()
                .unwrap_or(xkb::Keysym::new(0));
            if modifier_bit_for_keysym(sym).is_some() {
                self.xkb_state.update_key(xkb_code, xkb::KeyDirection::Down);
            }
        }
    }

    pub fn set_layout(&mut self, index: usize, serial: u32) {
        let count = self.keymap.num_layouts().max(1) as usize;
        let idx = index % count;
        self.active_layout = idx;
        let dep = self.xkb_state.serialize_mods(xkb::STATE_MODS_DEPRESSED);
        let lat = self.xkb_state.serialize_mods(xkb::STATE_MODS_LATCHED);
        let lck = self.xkb_state.serialize_mods(xkb::STATE_MODS_LOCKED);
        self.xkb_state.update_mask(dep, lat, lck, 0, 0, idx as u32);
        self.send_modifiers_all(serial);
    }

    pub fn modifier_state(&self) -> ModifiersState {
        ModifiersState {
            shift: self
                .xkb_state
                .mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE),
            ctrl: self.xkb_state.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE),
            alt: self.xkb_state.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE),
            logo: self.xkb_state.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE),
        }
    }

    pub fn caps_lock(&self) -> bool {
        self.xkb_state.mod_name_is_active(xkb::MOD_NAME_CAPS, xkb::STATE_MODS_EFFECTIVE)
    }

    pub fn num_lock(&self) -> bool {
        self.xkb_state.mod_name_is_active(xkb::MOD_NAME_NUM, xkb::STATE_MODS_EFFECTIVE)
    }

    pub fn focused_surface(&self) -> Option<&WlSurface> {
        self.focus.as_ref()
    }

    /// The seat does not yet show `desired` to the client.
    pub fn focus_needs_send(&self, desired: Option<&WlSurface>) -> bool {
        self.focus.as_ref() != desired || !self.focus_sent
    }

    pub fn set_focus(&mut self, next: Option<WlSurface>, serial: u32) {
        let same = self.focus == next;
        if same && (self.focus_sent || next.is_none()) {
            self.focus_sent = true;
            return;
        }
        self.resources.retain(Resource::is_alive);
        if !same {
            if let Some(prev) = self.focus.take() {
                if prev.is_alive() {
                    if let Some(prev_client) = prev.client() {
                        for kb in &self.resources {
                            if kb.client().as_ref() == Some(&prev_client) {
                                kb.leave(serial, &prev);
                            }
                        }
                    }
                }
            }
            self.focus_sent = false;
        }
        if let Some(ref target) = next {
            if target.is_alive() {
                if let Some(target_client) = target.client() {
                    for kb in &self.resources {
                        if kb.client().as_ref() == Some(&target_client) {
                            kb.enter(serial, target, Vec::new());
                            self.send_modifiers_to(kb, serial);
                            self.focus_sent = true;
                        }
                    }
                }
            }
        } else {
            self.focus_sent = true;
        }
        self.focus = next;
    }

    /// Update XKB state for an evdev keycode and forward to focused client unless intercepted.
    pub fn process_key(
        &mut self,
        evdev_keycode: u32,
        pressed: bool,
        serial: u32,
        time: u32,
        filter: impl FnOnce(ModifiersState, KeyHandleInfo) -> KeyFilterResult,
    ) -> KeyFilterResult {
        let xkb_code = xkb::Keycode::new(evdev_keycode.saturating_add(8));
        let prev_dep = self.xkb_state.serialize_mods(xkb::STATE_MODS_DEPRESSED);
        let prev_lat = self.xkb_state.serialize_mods(xkb::STATE_MODS_LATCHED);
        let prev_lck = self.xkb_state.serialize_mods(xkb::STATE_MODS_LOCKED);

        let modified_sym = self.xkb_state.key_get_one_sym(xkb_code);
        let base_sym = self
            .keymap
            .key_get_syms_by_level(xkb_code, self.active_layout as u32, 0)
            .first()
            .copied()
            .unwrap_or(modified_sym);
        let latin_sym = (0..self.keymap.num_layouts())
            .find_map(|layout| {
                self.keymap
                    .key_get_syms_by_level(xkb_code, layout, 0)
                    .first()
                    .copied()
                    .filter(|s| (0x20..=0x7e).contains(&s.raw()))
            })
            .or_else(|| self.keymap.key_get_syms_by_level(xkb_code, 0, 0).first().copied())
            .unwrap_or(base_sym);

        let dir = if pressed {
            xkb::KeyDirection::Down
        } else {
            xkb::KeyDirection::Up
        };
        self.xkb_state.update_key(xkb_code, dir);

        let mods = self.modifier_state();
        let res = filter(
            mods,
            KeyHandleInfo {
                modified_sym,
                base_sym,
                latin_sym,
            },
        );

        let new_dep = self.xkb_state.serialize_mods(xkb::STATE_MODS_DEPRESSED);
        let new_lat = self.xkb_state.serialize_mods(xkb::STATE_MODS_LATCHED);
        let new_lck = self.xkb_state.serialize_mods(xkb::STATE_MODS_LOCKED);
        let mods_changed = new_dep != prev_dep || new_lat != prev_lat || new_lck != prev_lck;

        if matches!(res, KeyFilterResult::Forward) && self.forward_to_focus {
            if let Some(ref target) = self.focus {
                if let Some(target_client) = target.client() {
                    let wl_state = if pressed {
                        WlKeyState::Pressed
                    } else {
                        WlKeyState::Released
                    };
                    self.resources.retain(Resource::is_alive);
                    for kb in &self.resources {
                        if kb.client().as_ref() == Some(&target_client) {
                            kb.key(serial, time, evdev_keycode, wl_state);
                        }
                    }
                }
            }
        }
        if mods_changed {
            self.send_modifiers_all(serial);
        }
        res
    }

    fn send_keymap_to(keymap_fd: Option<&(OwnedFd, u32)>, kb: &WlKeyboard) {
        if !kb.is_alive() {
            return;
        }
        if let Some((fd, size)) = keymap_fd {
            kb.keymap(KeymapFormat::XkbV1, fd.as_fd(), *size);
        }
    }

    fn send_modifiers_to(&self, kb: &WlKeyboard, serial: u32) {
        if !kb.is_alive() {
            return;
        }
        let dep = self.xkb_state.serialize_mods(xkb::STATE_MODS_DEPRESSED);
        let lat = self.xkb_state.serialize_mods(xkb::STATE_MODS_LATCHED);
        let lck = self.xkb_state.serialize_mods(xkb::STATE_MODS_LOCKED);
        kb.modifiers(serial, dep, lat, lck, self.active_layout as u32);
    }

    fn send_modifiers_all(&mut self, serial: u32) {
        let Some(ref target) = self.focus else {
            return;
        };
        let Some(target_client) = target.client() else {
            return;
        };
        let dep = self.xkb_state.serialize_mods(xkb::STATE_MODS_DEPRESSED);
        let lat = self.xkb_state.serialize_mods(xkb::STATE_MODS_LATCHED);
        let lck = self.xkb_state.serialize_mods(xkb::STATE_MODS_LOCKED);
        let group = self.active_layout as u32;
        self.resources.retain(Resource::is_alive);
        for kb in &self.resources {
            if kb.client().as_ref() == Some(&target_client) {
                kb.modifiers(serial, dep, lat, lck, group);
            }
        }
    }
}

/// Cursor the focused client asked for with `wl_pointer.set_cursor` or `wp_cursor_shape_v1`.
#[derive(Clone)]
pub enum ClientCursor {
    /// No request since the last enter. The theme default is used.
    Default,
    /// `set_cursor` with a null surface hides the pointer.
    Hidden,
    Icon(CursorIcon),
    Surface {
        surface: WlSurface,
        hotspot_x: i32,
        hotspot_y: i32,
    },
}

pub struct PointerState {
    focus: Option<WlSurface>,
    resources: Vec<WlPointer>,
    relative_resources: Vec<ZwpRelativePointerV1>,
    /// Buttons currently held. A drag-and-drop grab ends when this returns to zero.
    pub buttons_down: u32,
    /// Serial of the `wl_pointer.button` press that began the current implicit grab.
    pub grab_serial: Option<u32>,
    /// Serial of the last `wl_pointer.enter`. Cursor requests must name this or a button serial.
    pub enter_serial: u32,
    button_serial: u32,
    pub client_cursor: ClientCursor,
}

impl PointerState {
    pub fn new() -> Self {
        Self {
            focus: None,
            resources: Vec::new(),
            relative_resources: Vec::new(),
            buttons_down: 0,
            grab_serial: None,
            enter_serial: 0,
            button_serial: 0,
            client_cursor: ClientCursor::Default,
        }
    }

    /// `set_cursor` / `set_shape` are ignored unless `serial` is the current enter or a button.
    pub fn cursor_serial_is_current(&self, serial: u32) -> bool {
        serial != 0
            && (serial == self.enter_serial
                || serial == self.button_serial
                || self.grab_serial == Some(serial))
    }

    pub fn focused_surface(&self) -> Option<&WlSurface> {
        self.focus.as_ref()
    }

    pub fn motion(
        &mut self,
        target: Option<(WlSurface, Point<f64, Logical>)>,
        serial: u32,
        time: u32,
    ) {
        self.resources.retain(Resource::is_alive);
        let next_surface = target.as_ref().map(|(s, _)| s);
        if self.focus.as_ref() != next_surface {
            self.enter_serial = serial;
            self.client_cursor = ClientCursor::Default;
            let next_client = target.as_ref().and_then(|(s, _)| s.client());
            if let Some(prev) = self.focus.take() {
                if prev.is_alive() {
                    if let Some(prev_client) = prev.client() {
                        let same_client = next_client.as_ref() == Some(&prev_client);
                        for p in &self.resources {
                            if p.client().as_ref() == Some(&prev_client) {
                                p.leave(serial, &prev);
                                if !same_client && p.version() >= 5 {
                                    p.frame();
                                }
                            }
                        }
                    }
                }
            }
            if let Some((surf, local)) = target {
                if let Some(c) = surf.client() {
                    for p in &self.resources {
                        if p.client().as_ref() == Some(&c) {
                            p.enter(serial, &surf, local.x, local.y);
                        }
                    }
                }
                self.focus = Some(surf);
            }
        } else if let Some((surf, local)) = target {
            if let Some(c) = surf.client() {
                for p in &self.resources {
                    if p.client().as_ref() == Some(&c) {
                        p.motion(time, local.x, local.y);
                    }
                }
            }
        }
    }

    pub fn relative_motion(&mut self, dx: f64, dy: f64, time_usec: u64) {
        let Some(ref target) = self.focus else {
            return;
        };
        let Some(c) = target.client() else {
            return;
        };
        let hi = (time_usec >> 32) as u32;
        let lo = (time_usec & 0xffff_ffff) as u32;
        self.relative_resources.retain(Resource::is_alive);
        for rp in &self.relative_resources {
            if rp.client().as_ref() == Some(&c) {
                rp.relative_motion(hi, lo, dx, dy, dx, dy);
            }
        }
    }

    pub fn button(&mut self, button: u32, pressed: bool, serial: u32, time: u32) {
        self.button_serial = serial;
        if pressed {
            if self.buttons_down == 0 {
                self.grab_serial = Some(serial);
            }
            self.buttons_down = self.buttons_down.saturating_add(1);
        } else {
            self.buttons_down = self.buttons_down.saturating_sub(1);
            if self.buttons_down == 0 {
                self.grab_serial = None;
            }
        }
        let Some(ref target) = self.focus else {
            return;
        };
        let Some(c) = target.client() else {
            return;
        };
        let state = if pressed {
            WlButtonState::Pressed
        } else {
            WlButtonState::Released
        };
        self.resources.retain(Resource::is_alive);
        for p in &self.resources {
            if p.client().as_ref() == Some(&c) {
                p.button(serial, time, button, state);
            }
        }
    }

    pub fn axis(
        &mut self,
        time: u32,
        horizontal: f64,
        vertical: f64,
        horiz_v120: Option<i32>,
        vert_v120: Option<i32>,
        source: WlAxisSource,
    ) {
        let Some(ref target) = self.focus else {
            return;
        };
        let Some(c) = target.client() else {
            return;
        };
        self.resources.retain(Resource::is_alive);
        for p in &self.resources {
            if p.client().as_ref() != Some(&c) {
                continue;
            }
            if p.version() >= 5 {
                p.axis_source(source);
            }
            if horizontal != 0.0 {
                if let Some(d) = horiz_v120 {
                    if p.version() >= 8 {
                        p.axis_value120(WlAxis::HorizontalScroll, d);
                    }
                }
                p.axis(time, WlAxis::HorizontalScroll, horizontal);
            }
            if vertical != 0.0 {
                if let Some(d) = vert_v120 {
                    if p.version() >= 8 {
                        p.axis_value120(WlAxis::VerticalScroll, d);
                    }
                }
                p.axis(time, WlAxis::VerticalScroll, vertical);
            }
        }
    }

    pub fn frame(&mut self) {
        let Some(ref target) = self.focus else {
            return;
        };
        let Some(c) = target.client() else {
            return;
        };
        self.resources.retain(Resource::is_alive);
        for p in &self.resources {
            if p.client().as_ref() == Some(&c) && p.version() >= 5 {
                p.frame();
            }
        }
    }
}

pub struct SeatState {
    _seat_global: GlobalId,
    _cursor_shape_global: GlobalId,
    _rel_ptr_global: GlobalId,
    _ptr_constraints_global: GlobalId,
    pub name: String,
    pub keyboard: KeyboardState,
    pub pointer: PointerState,
    pub seats: Vec<WlSeat>,
    pub touches: Vec<WlTouch>,
    touch_announced: bool,
}

impl SeatState {
    pub fn new(
        display: &DisplayHandle,
        name: &str,
        layout_str: &str,
        repeat_delay: i32,
        repeat_rate: i32,
    ) -> Self {
        Self {
            _seat_global: display.create_global::<GefachState, WlSeat, ()>(8, ()),
            _cursor_shape_global: display
                .create_global::<GefachState, WpCursorShapeManagerV1, ()>(1, ()),
            _rel_ptr_global: display
                .create_global::<GefachState, ZwpRelativePointerManagerV1, ()>(1, ()),
            _ptr_constraints_global: display
                .create_global::<GefachState, ZwpPointerConstraintsV1, ()>(1, ()),
            name: name.to_string(),
            keyboard: KeyboardState::new(layout_str, repeat_delay, repeat_rate),
            pointer: PointerState::new(),
            seats: Vec::new(),
            touches: Vec::new(),
            touch_announced: false,
        }
    }

    /// A touchscreen appeared. Seat capabilities grow to include `wl_touch`.
    pub fn announce_touch(&mut self) {
        if self.touch_announced {
            return;
        }
        self.touch_announced = true;
        self.seats.retain(Resource::is_alive);
        for seat in &self.seats {
            seat.capabilities(Capability::Keyboard | Capability::Pointer | Capability::Touch);
        }
    }

    pub fn touch_down(
        &mut self,
        serial: u32,
        time: u32,
        surface: &WlSurface,
        id: i32,
        x: f64,
        y: f64,
    ) {
        let Some(client) = surface.client() else {
            return;
        };
        self.touches.retain(Resource::is_alive);
        for touch in &self.touches {
            if touch.client().as_ref() == Some(&client) {
                touch.down(serial, time, surface, id, x, y);
            }
        }
    }

    pub fn touch_up(&mut self, serial: u32, time: u32, id: i32) {
        self.touches.retain(Resource::is_alive);
        for touch in &self.touches {
            touch.up(serial, time, id);
        }
    }

    pub fn touch_motion(&mut self, time: u32, id: i32, x: f64, y: f64) {
        self.touches.retain(Resource::is_alive);
        for touch in &self.touches {
            touch.motion(time, id, x, y);
        }
    }

    pub fn touch_frame(&mut self) {
        self.touches.retain(Resource::is_alive);
        for touch in &self.touches {
            touch.frame();
        }
    }

    pub fn touch_cancel(&mut self) {
        self.touches.retain(Resource::is_alive);
        for touch in &self.touches {
            touch.cancel();
        }
    }
}

fn shape_to_cursor_icon(shape: Shape) -> CursorIcon {
    match shape {
        Shape::Pointer => CursorIcon::Pointer,
        Shape::Text | Shape::VerticalText => CursorIcon::Text,
        Shape::Grab => CursorIcon::Grab,
        Shape::Grabbing => CursorIcon::Grabbing,
        Shape::Move => CursorIcon::Move,
        Shape::AllScroll => CursorIcon::AllScroll,
        Shape::EResize => CursorIcon::EResize,
        Shape::WResize => CursorIcon::WResize,
        Shape::EwResize | Shape::ColResize => CursorIcon::EwResize,
        Shape::NResize => CursorIcon::NResize,
        Shape::SResize => CursorIcon::SResize,
        Shape::NsResize | Shape::RowResize => CursorIcon::NsResize,
        Shape::NwResize => CursorIcon::NwResize,
        Shape::SeResize => CursorIcon::SeResize,
        Shape::NwseResize => CursorIcon::NwseResize,
        Shape::NeResize => CursorIcon::NeResize,
        Shape::SwResize => CursorIcon::SwResize,
        Shape::NeswResize => CursorIcon::NeswResize,
        _ => CursorIcon::Default,
    }
}

impl GlobalDispatch<WlSeat, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlSeat>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let seat = data_init.init(resource, ());
        let caps = if state.seat.touch_announced {
            Capability::Keyboard | Capability::Pointer | Capability::Touch
        } else {
            Capability::Keyboard | Capability::Pointer
        };
        seat.capabilities(caps);
        state.seat.seats.retain(Resource::is_alive);
        state.seat.seats.push(seat.clone());
        if seat.version() >= 2 {
            seat.name(state.seat.name.clone());
        }
    }
}

impl Dispatch<WlSeat, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &WlSeat,
        request: wl_seat::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_seat::Request::GetKeyboard {
                id,
            } => {
                let kb = data_init.init(id, ());
                KeyboardState::send_keymap_to(state.seat.keyboard.keymap_fd.as_ref(), &kb);
                if kb.version() >= 4 {
                    kb.repeat_info(
                        state.seat.keyboard.repeat_rate,
                        state.seat.keyboard.repeat_delay,
                    );
                }
                if let Some(focused) = state.seat.keyboard.focused_surface().cloned() {
                    if focused.is_alive() && focused.client().as_ref() == Some(_client) {
                        let serial = crate::types::next_serial();
                        kb.enter(serial, &focused, Vec::new());
                        state.seat.keyboard.send_modifiers_to(&kb, serial);
                        state.seat.keyboard.focus_sent = true;
                    }
                }
                state.seat.keyboard.resources.retain(Resource::is_alive);
                state.seat.keyboard.resources.push(kb);
            }
            wl_seat::Request::GetPointer {
                id,
            } => {
                let ptr = data_init.init(id, ());
                state.seat.pointer.resources.retain(Resource::is_alive);
                state.seat.pointer.resources.push(ptr);
            }
            wl_seat::Request::GetTouch {
                id,
            } => {
                let touch = data_init.init(id, ());
                state.seat.touches.retain(Resource::is_alive);
                state.seat.touches.push(touch);
            }
            wl_seat::Request::Release => {}
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &WlKeyboard,
        request: wl_keyboard::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_keyboard::Request::Release = request {
            state.seat.keyboard.resources.retain(|r| r != resource && r.is_alive());
        }
    }
}

impl Dispatch<WlPointer, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &WlPointer,
        request: wl_pointer::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_pointer::Request::SetCursor {
                serial,
                surface,
                hotspot_x,
                hotspot_y,
            } => {
                if state.seat.pointer.cursor_serial_is_current(serial) {
                    state.seat.pointer.client_cursor = match surface {
                        None => ClientCursor::Hidden,
                        Some(surface) => ClientCursor::Surface {
                            surface,
                            hotspot_x,
                            hotspot_y,
                        },
                    };
                    state.note_client_cursor();
                }
            }
            wl_pointer::Request::Release => {
                state.seat.pointer.resources.retain(|r| r != resource && r.is_alive());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WlTouch,
        _request: wl_touch::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<WpCursorShapeManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpCursorShapeManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpCursorShapeManagerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WpCursorShapeManagerV1,
        request: wp_cursor_shape_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_cursor_shape_manager_v1::Request::GetPointer {
                cursor_shape_device,
                ..
            }
            | wp_cursor_shape_manager_v1::Request::GetTabletToolV2 {
                cursor_shape_device,
                ..
            } => {
                data_init.init(cursor_shape_device, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WpCursorShapeDeviceV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &WpCursorShapeDeviceV1,
        request: wp_cursor_shape_device_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_cursor_shape_device_v1::Request::SetShape {
            serial,
            shape,
        } = request
        {
            if state.seat.pointer.cursor_serial_is_current(serial) {
                if let WEnum::Value(s) = shape {
                    state.seat.pointer.client_cursor = ClientCursor::Icon(shape_to_cursor_icon(s));
                    state.note_client_cursor();
                }
            }
        }
    }
}

impl GlobalDispatch<ZwpRelativePointerManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpRelativePointerManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpRelativePointerManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwpRelativePointerManagerV1,
        request: zwp_relative_pointer_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_relative_pointer_manager_v1::Request::GetRelativePointer {
            id,
            ..
        } = request
        {
            let rp = data_init.init(id, ());
            state.seat.pointer.relative_resources.retain(Resource::is_alive);
            state.seat.pointer.relative_resources.push(rp);
        }
    }
}

impl Dispatch<ZwpRelativePointerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwpRelativePointerV1,
        request: zwp_relative_pointer_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_relative_pointer_v1::Request::Destroy = request {
            state.seat.pointer.relative_resources.retain(|r| r != resource && r.is_alive());
        }
    }
}

impl GlobalDispatch<ZwpPointerConstraintsV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpPointerConstraintsV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpPointerConstraintsV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwpPointerConstraintsV1,
        request: zwp_pointer_constraints_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_pointer_constraints_v1::Request::LockPointer {
                id,
                ..
            } => {
                data_init.init(id, ());
            }
            zwp_pointer_constraints_v1::Request::ConfinePointer {
                id,
                ..
            } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpLockedPointerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwpLockedPointerV1,
        _request: zwp_locked_pointer_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpConfinedPointerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZwpConfinedPointerV1,
        _request: zwp_confined_pointer_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}
