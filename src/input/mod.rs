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
//! Unified keyboard and pointer input handling for Gefach's custom stack.

pub mod cursor;

use std::time::Instant;

use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::Layer;
use wayland_server::protocol::wl_pointer::AxisSource as WlAxisSource;
use xkbcommon::xkb::{Keysym, keysyms};

use crate::config::keybind::{KeybindTrigger, Modifiers, modifier_bit_for_keysym};
use crate::config::mousebind::{MouseAction, MouseButton, MouseContext};
use crate::menu::MenuItem;
use crate::state::{GefachState, PendingButtonPress};
use crate::types::{CursorIcon, Logical, Point, next_serial};
use crate::view::ssd::{ResizeEdge, SsdPart};
use crate::wayland::seat::KeyFilterResult;

/// Keyboard key state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Pressed,
    Released,
}

/// Pointer button state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonState {
    Released,
    Pressed,
}

/// Axis source for pointer scroll events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisSource {
    Wheel,
    Finger,
    Continuous,
    WheelTilt,
}

impl AxisSource {
    pub fn to_wl(self) -> WlAxisSource {
        match self {
            Self::Wheel => WlAxisSource::Wheel,
            Self::Finger => WlAxisSource::Finger,
            Self::Continuous => WlAxisSource::Continuous,
            Self::WheelTilt => WlAxisSource::WheelTilt,
        }
    }
}

/// Unified backend-agnostic input event.
#[derive(Debug, Clone, Copy)]
pub enum InputEvent {
    Keyboard {
        keycode: u32,
        state: KeyState,
        time_msec: u32,
    },
    PointerMotion {
        dx: f64,
        dy: f64,
        time_msec: u32,
    },
    PointerMotionAbsolute {
        /// Normalized [0.0..=1.0] coordinates inside the total layout bounds.
        norm_x: f64,
        norm_y: f64,
        time_msec: u32,
    },
    PointerButton {
        button_code: u32,
        state: ButtonState,
        time_msec: u32,
    },
    PointerAxis {
        horizontal: f64,
        vertical: f64,
        horizontal_v120: Option<i32>,
        vertical_v120: Option<i32>,
        source: AxisSource,
        time_msec: u32,
    },
}

pub fn handle_input_event(state: &mut GefachState, event: InputEvent) {
    crate::protocols::feedback::note_activity(state);
    match event {
        InputEvent::Keyboard {
            keycode,
            state: key_state,
            time_msec,
        } => handle_keyboard(state, keycode, key_state, time_msec),
        InputEvent::PointerMotion {
            dx,
            dy,
            time_msec,
        } => {
            let proposed = Point::new(state.cursor_pos.x + dx, state.cursor_pos.y + dy);
            let pos = state.clamp_cursor(proposed);
            state.seat.pointer.relative_motion(dx, dy, time_msec as u64 * 1000);
            handle_pointer_motion(state, pos, time_msec);
        }
        InputEvent::PointerMotionAbsolute {
            norm_x,
            norm_y,
            time_msec,
        } => {
            let bounds = state.total_layout_bounds();
            let proposed = Point::new(
                bounds.loc.x as f64 + norm_x.clamp(0.0, 1.0) * bounds.size.w as f64,
                bounds.loc.y as f64 + norm_y.clamp(0.0, 1.0) * bounds.size.h as f64,
            );
            let pos = state.clamp_cursor(proposed);
            handle_pointer_motion(state, pos, time_msec);
        }
        InputEvent::PointerButton {
            button_code,
            state: btn_state,
            time_msec,
        } => handle_pointer_button(state, button_code, btn_state, time_msec),
        InputEvent::PointerAxis {
            horizontal,
            vertical,
            horizontal_v120,
            vertical_v120,
            source,
            time_msec,
        } => handle_pointer_axis(
            state,
            horizontal,
            vertical,
            horizontal_v120,
            vertical_v120,
            source,
            time_msec,
        ),
    }
}

/// Tracks pure modifier-chord keybind state (e.g. `Alt+Shift` or `Super`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModifierChordState {
    pub peak: Modifiers,
    pub dirty: bool,
}

impl ModifierChordState {
    pub fn on_key_press(&mut self, mod_bit: Option<Modifiers>, norm_mods: Modifiers) {
        if let Some(bit) = mod_bit {
            if self.peak.is_empty() {
                self.dirty = false;
            }
            self.peak |= norm_mods | bit;
        } else if !norm_mods.is_empty() || !self.peak.is_empty() {
            self.dirty = true;
        }
    }

    pub fn on_pointer_activity(&mut self) {
        if !self.peak.is_empty() {
            self.dirty = true;
        }
    }

    /// Evaluate a modifier key release; returns `Some(chord_peak)` if a clean chord should fire.
    pub fn candidate_on_modifier_release(
        &self,
        cycle_active: bool,
        menu_active: bool,
    ) -> Option<Modifiers> {
        if !self.dirty && !self.peak.is_empty() && !cycle_active && !menu_active {
            Some(self.peak)
        } else {
            None
        }
    }

    pub fn finish_modifier_release(&mut self, fired: bool, norm_mods: Modifiers) {
        if fired {
            self.dirty = true;
        }
        if norm_mods.is_empty() {
            self.peak = Modifiers::empty();
            self.dirty = false;
        }
    }
}

fn evdev_modifier_bit(keycode: u32) -> Option<Modifiers> {
    match keycode {
        42 | 54 => Some(Modifiers::SHIFT),
        29 | 97 => Some(Modifiers::CTRL),
        56 | 100 => Some(Modifiers::ALT),
        125 | 126 => Some(Modifiers::SUPER),
        _ => None,
    }
}

fn handle_keyboard(state: &mut GefachState, keycode: u32, key_state: KeyState, time: u32) {
    let serial = next_serial();
    let is_release = key_state == KeyState::Released;
    if is_release {
        if !state.keys_down.remove(&keycode) {
            return;
        }
    } else if !state.keys_down.insert(keycode) {
        return;
    }
    state.note_user_serial(serial);
    let cycle_active = state.cycle.is_some();
    let cycle_open_mods = state.cycle.as_ref().map(|c| c.held_mods).unwrap_or_default();
    let menu_active = state.open_menu.is_some();
    let session_locked = state.session_locked;
    let keybinds_inhibited = state.keybinds_inhibited;

    let mut matched_bind_idx: Option<usize> = None;
    let mut matched_chord_idx: Option<usize> = None;
    let mut vt_switch = None;
    let mut cancel_cycle = false;
    let mut commit_cycle = false;
    let mut step_cycle: Option<bool> = None;
    let mut menu_nav: Option<MenuNav> = None;
    let mut cancel_drag = false;
    let drag_grabbing = state.data_device_state.drag_grabbing();

    let mut chord = ModifierChordState {
        peak: state.mod_chord_peak,
        dirty: state.mod_chord_dirty,
    };
    let swallow_release = is_release && state.consumed_keys.remove(&keycode);

    let key_result = {
        let keybinds = &state.rc.keybinds;
        state.seat.keyboard.process_key(keycode, !is_release, serial, time, |mods, info| {
            if swallow_release {
                return KeyFilterResult::Intercept;
            }
            let raw_sym = info.modified_sym;
            let base_sym = info.base_sym;
            let latin_sym = info.latin_sym;
            let lab_mods = Modifiers::from_state(&mods);
            let norm_mods = lab_mods.normalized();
            let mod_bit = modifier_bit_for_keysym(base_sym).or_else(|| evdev_modifier_bit(keycode));

            if !is_release {
                chord.on_key_press(mod_bit, norm_mods);
            }

            if drag_grabbing && !is_release && raw_sym.raw() == keysyms::KEY_Escape {
                cancel_drag = true;
                return KeyFilterResult::Intercept;
            }

            // Ctrl+Alt+F1..F12 VT switch
            if !is_release && lab_mods.contains(Modifiers::CTRL | Modifiers::ALT) {
                if let Some(vt) = vt_from_keysym(base_sym) {
                    vt_switch = Some(vt);
                    return KeyFilterResult::Intercept;
                }
            }

            // Commit when the modifier that opened the cycle (Alt or Super) is released.
            if cycle_active {
                if is_release {
                    let still = Modifiers::from_state(&mods).normalized();
                    if !cycle_open_mods.is_empty() && (still & cycle_open_mods).is_empty() {
                        chord.finish_modifier_release(true, norm_mods);
                        commit_cycle = true;
                        return KeyFilterResult::Intercept;
                    }
                }
                if !is_release {
                    match raw_sym.raw() {
                        keysyms::KEY_Escape => {
                            cancel_cycle = true;
                        }
                        keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                            commit_cycle = true;
                        }
                        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab => {
                            step_cycle = Some(!mods.shift);
                        }
                        keysyms::KEY_Down | keysyms::KEY_Right => {
                            step_cycle = Some(true);
                        }
                        keysyms::KEY_Up | keysyms::KEY_Left => {
                            step_cycle = Some(false);
                        }
                        _ => {}
                    }
                }
                if is_release {
                    chord.finish_modifier_release(false, norm_mods);
                }
                return KeyFilterResult::Intercept;
            }

            if menu_active && !is_release {
                match raw_sym.raw() {
                    keysyms::KEY_Escape => {
                        menu_nav = Some(MenuNav::Close);
                        return KeyFilterResult::Intercept;
                    }
                    keysyms::KEY_Up => {
                        menu_nav = Some(MenuNav::Move(-1));
                        return KeyFilterResult::Intercept;
                    }
                    keysyms::KEY_Down => {
                        menu_nav = Some(MenuNav::Move(1));
                        return KeyFilterResult::Intercept;
                    }
                    keysyms::KEY_Return => {
                        menu_nav = Some(MenuNav::Activate);
                        return KeyFilterResult::Intercept;
                    }
                    _ => {}
                }
            }

            // Fire pure modifier chord binds (e.g. Alt+Shift) cleanly on release.
            if is_release && mod_bit.is_some() {
                if let Some(peak) = chord.candidate_on_modifier_release(cycle_active, menu_active) {
                    for (idx, kb) in keybinds.iter().enumerate() {
                        if !matches!(kb.trigger, KeybindTrigger::ModifierChord(_)) {
                            continue;
                        }
                        if session_locked && !kb.allow_when_locked {
                            continue;
                        }
                        if keybinds_inhibited
                            && !kb
                                .actions
                                .iter()
                                .any(|a| matches!(a, crate::actions::Action::ToggleKeybinds))
                        {
                            continue;
                        }
                        if kb.matches_modifier_chord(peak) {
                            matched_chord_idx = Some(idx);
                            chord.finish_modifier_release(true, norm_mods);
                            return KeyFilterResult::Forward;
                        }
                    }
                }
                chord.finish_modifier_release(false, norm_mods);
            }

            let mods_for_match = if is_release {
                lab_mods | mod_bit.unwrap_or_default()
            } else {
                lab_mods
            };
            for (idx, kb) in keybinds.iter().enumerate() {
                if matches!(kb.trigger, KeybindTrigger::ModifierChord(_)) {
                    continue;
                }
                if kb.on_release != is_release {
                    continue;
                }
                if session_locked && !kb.allow_when_locked {
                    continue;
                }
                if keybinds_inhibited
                    && !kb
                        .actions
                        .iter()
                        .any(|a| matches!(a, crate::actions::Action::ToggleKeybinds))
                {
                    continue;
                }
                if kb.matches_key(mods_for_match, raw_sym, base_sym, latin_sym) {
                    matched_bind_idx = Some(idx);
                    return KeyFilterResult::Intercept;
                }
            }

            KeyFilterResult::Forward
        })
    };
    if !is_release && matches!(key_result, KeyFilterResult::Intercept) {
        state.consumed_keys.insert(keycode);
    }

    let pending_actions = matched_bind_idx
        .or(matched_chord_idx)
        .map(|idx| state.rc.keybinds[idx].actions.clone())
        .unwrap_or_default();

    if matches!(key_result, KeyFilterResult::Forward)
        && crate::protocols::input_ext::ime_grabbed(state)
    {
        crate::protocols::input_ext::forward_grab_key(state, keycode, !is_release, serial, time);
    }

    state.mod_chord_peak = chord.peak;
    state.mod_chord_dirty = chord.dirty;

    if cancel_drag {
        let dh = state.display_handle.clone();
        state.data_device_state.cancel_drag(&dh);
        state.settle_toplevel_drag(false);
        state.mark_all_outputs_dirty();
        return;
    }
    if state.data_device_state.drag_grabbing() {
        let mods = state.seat.keyboard.modifier_state();
        state.data_device_state.refresh_action(mods.ctrl, mods.shift);
    }

    if let Some(vt) = vt_switch {
        state.pending_vt_switch = Some(vt);
        return;
    }
    if cancel_cycle {
        state.dismiss_switcher(true);
        state.mark_all_outputs_dirty();
        return;
    }
    if commit_cycle {
        state.commit_switcher();
        state.mark_all_outputs_dirty();
        return;
    }
    if let Some(fwd) = step_cycle {
        let font_sz = state.rc.switcher_osd_font_px();
        let theme = state.theme.clone();
        let font = state.font.clone();
        if let Some(ref mut c) = state.cycle {
            c.step(fwd, &theme, &font, font_sz);
        }
        state.sync_switcher_visuals();
        state.mark_all_outputs_dirty();
        return;
    }
    if let Some(nav) = menu_nav {
        handle_menu_nav(state, nav);
        state.mark_all_outputs_dirty();
        return;
    }
    let active = state.active_view_id;
    for act in pending_actions {
        state.execute_action(&act, active);
    }
}

enum MenuNav {
    Close,
    Move(i32),
    Activate,
}

fn handle_menu_nav(state: &mut GefachState, nav: MenuNav) {
    match nav {
        MenuNav::Close => state.open_menu = None,
        MenuNav::Move(delta) => {
            let font_sz = state.rc.font_menu_item.size + 2.0;
            if let Some(ref mut menu) = state.open_menu {
                menu.move_selection(delta, &state.theme, &state.font, font_sz);
            }
        }
        MenuNav::Activate => {
            let picked = state.open_menu.as_ref().and_then(|m| {
                let item = m.selected_item()?.clone();
                Some((item, m.target_view_id))
            });
            if let Some((item, target_vid)) = picked {
                match item {
                    MenuItem::Action {
                        actions,
                        target_view_id: item_target,
                        ..
                    } => {
                        state.open_menu = None;
                        let effective_target = item_target.or(target_vid);
                        for act in actions {
                            state.execute_action(&act, effective_target);
                        }
                    }
                    MenuItem::Submenu {
                        id,
                        ..
                    } => {
                        state.open_menu_by_id(&id, true, target_vid);
                    }
                    MenuItem::Separator {
                        ..
                    } => {}
                }
            }
        }
    }
}

fn vt_from_keysym(sym: Keysym) -> Option<i32> {
    let raw = sym.raw();
    if (keysyms::KEY_F1..=keysyms::KEY_F12).contains(&raw) {
        Some((raw - keysyms::KEY_F1 + 1) as i32)
    } else if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&raw) {
        Some((raw - keysyms::KEY_XF86Switch_VT_1 + 1) as i32)
    } else {
        None
    }
}

fn handle_pointer_motion(state: &mut GefachState, pos: Point<f64, Logical>, time_msec: u32) {
    let old = state.cursor_pos;
    state.cursor_pos = pos;
    state.cursor_last_activity = Instant::now();
    state.cursor_hidden = false;
    state.mark_cursor_dirty_at(old);
    state.mark_cursor_dirty_at(pos);

    if state.data_device_state.drag_grabbing() {
        state.sync_toplevel_drag_window();
        if state.interactive_move.is_some() || state.interactive_resize.is_some() {
            state.update_interactive_grab(pos);
        }
        let under = state.surface_under(pos);
        let mods = state.seat.keyboard.modifier_state();
        let dh = state.display_handle.clone();
        state.data_device_state.drag_motion(&dh, under, time_msec, mods.ctrl, mods.shift);
        if !state.data_device_state.drag_grabbing() {
            state.settle_toplevel_drag(false);
        }
        return;
    }

    if state.interactive_move.is_some() || state.interactive_resize.is_some() {
        state.update_interactive_grab(pos);
        return;
    }

    if let Some(ref mut menu) = state.open_menu {
        let font_sz = state.rc.font_menu_item.size + 2.0;
        menu.update_hover(pos, &state.theme, &state.font, font_sz);
        state.cursor_from_client = false;
        state.cursor_icon = CursorIcon::Default;
        return;
    }

    if let Some(ref mut press) = state.pending_press {
        if !press.drag_started {
            let dx = pos.x - press.press_pos.x;
            let dy = pos.y - press.press_pos.y;
            if dx * dx + dy * dy >= 16.0 {
                press.drag_started = true;
                let (btn, mods, ctx, vid, press_pos) =
                    (press.button, press.modifiers, press.context, press.view_id, press.press_pos);
                if let Some(mb) = find_matching_mousebinds(state, ctx, btn, mods, MouseAction::Drag)
                {
                    let actions = mb.actions.clone();
                    state.pending_press = None;
                    for act in actions {
                        state.execute_action(&act, vid);
                    }
                    if let Some(ref mut mv) = state.interactive_move {
                        mv.start_cursor = press_pos;
                    }
                    if let Some(ref mut rz) = state.interactive_resize {
                        rz.start_cursor = press_pos;
                    }
                    if state.interactive_move.is_some() || state.interactive_resize.is_some() {
                        state.update_interactive_grab(pos);
                    }
                    return;
                }
            }
        }
    }

    let view_hit = state.view_under(pos);
    state.update_hover_feedback_with_hit(pos, view_hit);

    let under = state.surface_under_with_hit(pos, view_hit);
    let serial = next_serial();
    state.seat.pointer.motion(under, serial, time_msec);
    state.seat.pointer.frame();
}

fn handle_pointer_button(
    state: &mut GefachState,
    button_code: u32,
    btn_state: ButtonState,
    time: u32,
) {
    let serial = next_serial();
    state.note_user_serial(serial);
    let pos = state.cursor_pos;
    state.cursor_last_activity = Instant::now();
    state.cursor_hidden = false;

    let Some(mouse_btn) = MouseButton::from_evdev(button_code) else {
        if btn_state == ButtonState::Pressed {
            let mut chord = ModifierChordState {
                peak: state.mod_chord_peak,
                dirty: state.mod_chord_dirty,
            };
            chord.on_pointer_activity();
            state.mod_chord_dirty = chord.dirty;
        }
        state.seat.pointer.button(button_code, btn_state == ButtonState::Pressed, serial, time);
        state.seat.pointer.frame();
        return;
    };

    if btn_state == ButtonState::Released {
        let mut ended_toplevel_drag = false;
        if state.data_device_state.drag_grabbing() && state.seat.pointer.buttons_down <= 1 {
            let mods = state.seat.keyboard.modifier_state();
            let dh = state.display_handle.clone();
            ended_toplevel_drag = state.toplevel_drag_view.is_some();
            state.data_device_state.end_drag_grab(&dh, mods.ctrl, mods.shift);
            state.settle_toplevel_drag(true);
        }
        if ended_toplevel_drag
            || state.interactive_move.is_some()
            || state.interactive_resize.is_some()
        {
            state.finish_interactive_grab();
            state.pending_press = None;
            state.seat.pointer.button(button_code, false, serial, time);
            state.seat.pointer.frame();
            return;
        }

        if let Some(press) = state.pending_press.take() {
            if !press.drag_started {
                if let Some(mb) = find_matching_mousebinds(
                    state,
                    press.context,
                    press.button,
                    press.modifiers,
                    MouseAction::Release,
                ) {
                    let actions = mb.actions.clone();
                    for act in actions {
                        state.execute_action(&act, press.view_id);
                    }
                }
                let is_double = state
                    .last_click
                    .map(|(lb, lctx, lt, lp)| {
                        lb == press.button
                            && lctx == press.context
                            && lt.elapsed().as_millis() as u64 <= state.rc.doubleclick_time_ms
                            && (lp.x - pos.x).hypot(lp.y - pos.y) <= 8.0
                    })
                    .unwrap_or(false);
                if is_double {
                    state.last_click = None;
                    if let Some(mb) = find_matching_mousebinds(
                        state,
                        press.context,
                        press.button,
                        press.modifiers,
                        MouseAction::DoubleClick,
                    ) {
                        let actions = mb.actions.clone();
                        for act in actions {
                            state.execute_action(&act, press.view_id);
                        }
                        state.seat.pointer.button(button_code, false, serial, time);
                        state.seat.pointer.frame();
                        return;
                    }
                } else {
                    state.last_click = Some((press.button, press.context, Instant::now(), pos));
                }
                if let Some(mb) = find_matching_mousebinds(
                    state,
                    press.context,
                    press.button,
                    press.modifiers,
                    MouseAction::Click,
                ) {
                    let actions = mb.actions.clone();
                    for act in actions {
                        state.execute_action(&act, press.view_id);
                    }
                }
            }
        }

        state.seat.pointer.button(button_code, false, serial, time);
        state.seat.pointer.frame();
        return;
    }

    let mut chord = ModifierChordState {
        peak: state.mod_chord_peak,
        dirty: state.mod_chord_dirty,
    };
    chord.on_pointer_activity();
    state.mod_chord_dirty = chord.dirty;

    // Button press inside open server-side menu
    if state.open_menu.is_some() {
        let hit = state.open_menu.as_ref().and_then(|m| {
            let idx = m.hit_test(pos)?;
            let item = m.items.get(idx)?.clone();
            Some((item, m.target_view_id))
        });
        if let Some((item, target_vid)) = hit {
            match item {
                MenuItem::Action {
                    actions,
                    target_view_id: item_target,
                    ..
                } => {
                    state.open_menu = None;
                    let effective_target = item_target.or(target_vid);
                    for act in actions {
                        state.execute_action(&act, effective_target);
                    }
                }
                MenuItem::Submenu {
                    id,
                    ..
                } => {
                    state.open_menu_by_id(&id, true, target_vid);
                }
                MenuItem::Separator {
                    ..
                } => {}
            }
            return;
        }
        state.open_menu = None;
    }

    // Forward clicks on Overlay/Top layer-shell surfaces (e.g. Waybar, gefnag) directly.
    if let Some(layer) = state.layer_surface_under(pos, &[Layer::Overlay, Layer::Top]) {
        if layer.accepts_keyboard_on_demand() {
            state.focus_layer_surface_on_demand(layer.wl_surface());
        }
        let under = state.surface_under(pos);
        state.seat.pointer.motion(under, serial, time);
        state.seat.pointer.button(button_code, true, serial, time);
        state.seat.pointer.frame();
        return;
    }

    // Route clicks directly to active XDG popups (menus, dropdowns, URL bar).
    if let Some((_root_vid, surf, local)) = state.popup_under(pos) {
        state.seat.pointer.motion(Some((surf, local)), serial, time);
        state.seat.pointer.frame();
        state.seat.pointer.button(button_code, true, next_serial(), time);
        state.seat.pointer.frame();
        return;
    }
    state.dismiss_grabbed_popups();

    let mods = Modifiers::from_state(&state.seat.keyboard.modifier_state());
    let (target_view_id, part, ctx) = match state.view_under(pos) {
        Some((vid, part)) => (Some(vid), Some(part), part.to_mouse_context()),
        None => (None, None, MouseContext::Root),
    };
    let is_client = matches!(part, Some(SsdPart::Client));

    if let Some(mb) = find_matching_mousebinds(state, ctx, mouse_btn, mods, MouseAction::Press) {
        let actions = mb.actions.clone();
        for act in actions {
            state.execute_action(&act, target_view_id);
        }
    }

    if state.interactive_move.is_some()
        || state.interactive_resize.is_some()
        || state.open_menu.is_some()
    {
        return;
    }

    if let Some(vid) = target_view_id {
        if let Some(SsdPart::Border(edge)) = part {
            if mouse_btn == MouseButton::Left
                && mods.normalized().is_empty()
                && edge != ResizeEdge::None
            {
                state.start_resize(vid, edge);
                return;
            }
        }
    }

    state.pending_press = Some(PendingButtonPress {
        button: mouse_btn,
        modifiers: mods,
        context: ctx,
        view_id: target_view_id,
        press_pos: pos,
        press_time: Instant::now(),
        drag_started: false,
    });

    if !is_client {
        if let Some(vid) = target_view_id {
            if matches!(part, Some(SsdPart::Title | SsdPart::Titlebar | SsdPart::Border(_))) {
                state.raise_view(vid);
                state.focus_view(Some(vid));
            }
            return;
        }
    }

    if is_client
        && !mods.normalized().is_empty()
        && find_matching_mousebinds(state, ctx, mouse_btn, mods, MouseAction::Drag).is_some()
    {
        return;
    }

    if is_client || target_view_id.is_none() {
        if target_view_id.is_none() {
            if let Some(layer) = state.layer_surface_under(pos, &[Layer::Bottom, Layer::Background])
            {
                if layer.accepts_keyboard_on_demand() {
                    state.focus_layer_surface_on_demand(layer.wl_surface());
                }
            }
        }
        let under = state.surface_under(pos);
        let current_focus = state.seat.pointer.focused_surface().cloned();
        if current_focus.as_ref() != under.as_ref().map(|(s, _)| s) {
            state.seat.pointer.motion(under, next_serial(), time);
            state.seat.pointer.frame();
        }
        state.seat.pointer.button(button_code, true, next_serial(), time);
        state.seat.pointer.frame();
    }
}

fn handle_pointer_axis(
    state: &mut GefachState,
    horizontal: f64,
    vertical: f64,
    horizontal_v120: Option<i32>,
    vertical_v120: Option<i32>,
    source: AxisSource,
    time_msec: u32,
) {
    let mut chord = ModifierChordState {
        peak: state.mod_chord_peak,
        dirty: state.mod_chord_dirty,
    };
    chord.on_pointer_activity();
    state.mod_chord_dirty = chord.dirty;
    state.sync_pointer_focus();

    let mods = Modifiers::from_state(&state.seat.keyboard.modifier_state());
    let (target_vid, ctx) = if let Some((vid, part)) = state.view_under(state.cursor_pos) {
        (Some(vid), part.to_mouse_context())
    } else {
        (None, MouseContext::Root)
    };
    let scroll_btn = if vertical < 0.0 {
        Some(MouseButton::ScrollUp)
    } else if vertical > 0.0 {
        Some(MouseButton::ScrollDown)
    } else if horizontal < 0.0 {
        Some(MouseButton::ScrollLeft)
    } else if horizontal > 0.0 {
        Some(MouseButton::ScrollRight)
    } else {
        None
    };
    if let Some(sb) = scroll_btn {
        if let Some(mb) = find_matching_mousebinds(state, ctx, sb, mods, MouseAction::Scroll) {
            let actions = mb.actions.clone();
            for act in actions {
                state.execute_action(&act, target_vid);
            }
            return;
        }
    }

    state.seat.pointer.axis(
        time_msec,
        horizontal,
        vertical,
        horizontal_v120,
        vertical_v120,
        source.to_wl(),
    );
    state.seat.pointer.frame();
}

fn find_matching_mousebinds(
    state: &GefachState,
    target_ctx: MouseContext,
    button: MouseButton,
    mods: Modifiers,
    action: MouseAction,
) -> Option<&crate::config::mousebind::MouseBind> {
    let norm_mods = mods.normalized();
    for exact_only in [true, false] {
        for mb in &state.rc.mousebinds {
            if mb.button != button || mb.action != action || mb.modifiers.normalized() != norm_mods
            {
                continue;
            }
            if exact_only {
                if mb.context == target_ctx {
                    return Some(mb);
                }
            } else if mb.context.matches_target(target_ctx) {
                return Some(mb);
            }
        }
    }
    None
}
