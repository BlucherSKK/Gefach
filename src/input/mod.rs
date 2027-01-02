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
            if state.pointer_is_locked() {
                state.seat.pointer.relative_motion(dx, dy, time_msec as u64 * 1000);
                state.seat.pointer.frame();
                return;
            }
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
            if state.pointer_is_locked() {
                return;
            }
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
    let locks_before = (state.seat.keyboard.caps_lock(), state.seat.keyboard.num_lock());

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

            // Ctrl+Alt+F1..F12 VT switch. Separate contains: `|` and `^` are the same mask.
            if !is_release
                && lab_mods.contains(Modifiers::CTRL)
                && lab_mods.contains(Modifiers::ALT)
            {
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
    if (state.seat.keyboard.caps_lock(), state.seat.keyboard.num_lock()) != locks_before {
        state.broadcast_layout();
    }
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
        MenuNav::Close => state.dismiss_menu(),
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
                        state.dismiss_menu();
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

/// Dock is hidden under a window when its behavior currently draws below windows.
/// Pointer events then belong to the window or popup covering that tile.
fn dock_hidden_by_window(state: &GefachState, dock_idx: usize, pos: Point<f64, Logical>) -> bool {
    if state.dock_draws_above(dock_idx) {
        return false;
    }
    state.view_under(pos).is_some() || state.popup_under(pos).is_some()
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

    for rect in state.dockapps.on_pointer_move_global_rects(pos, &state.theme) {
        state.mark_rect_dirty(rect);
    }

    if state.dock_drag.is_some() {
        state.update_dock_drag(pos);
        state.seat.pointer.frame();
        return;
    }

    if let Some(press) = state.pending_dock_press {
        if press.button == gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT {
            let dx = pos.x - press.press_pos.x;
            let dy = pos.y - press.press_pos.y;
            if dx * dx + dy * dy >= 25.0 {
                state.pending_dock_press = None;
                state.start_dock_drag_panel(press.dock_idx, press.press_pos);
                state.update_dock_drag(pos);
                state.seat.pointer.frame();
                return;
            }
        }
        state.seat.pointer.frame();
        return;
    }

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
        state.seat.pointer.frame();
        return;
    }

    if state.interactive_move.is_some() || state.interactive_resize.is_some() {
        state.update_interactive_grab(pos);
        state.seat.pointer.frame();
        return;
    }

    if let Some(ref mut menu) = state.open_menu {
        let font_sz = state.rc.font_menu_item.size + 2.0;
        menu.update_hover(pos, &state.theme, &state.font, font_sz);
        state.cursor_from_client = false;
        state.cursor_icon = CursorIcon::Default;
        state.seat.pointer.frame();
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
                    state.seat.pointer.frame();
                    return;
                }
            }
        }
    }

    let view_hit = state.view_under(pos);
    state.update_hover_feedback_with_hit(pos, view_hit);

    let under = state.surface_under_with_hit(pos, view_hit);
    let serial = next_serial();
    state.seat.pointer.motion(under, serial, time_msec, pos);
    state.seat.pointer.frame();
    state.refresh_pointer_constraints();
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
        if state.dock_drag.is_some() {
            state.finish_dock_drag();
            return;
        }
        if let Some(press) = state.pending_dock_press.take() {
            if state.dockapps.on_pointer_click_panel(
                press.dock_idx,
                press.tile_idx,
                press.local,
                pos,
                press.button,
                &state.theme,
            ) {
                if let Some(panel) = state.dockapps.panels.get(press.dock_idx) {
                    state.mark_rect_dirty(panel.dock_rect);
                }
            }
            return;
        }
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
                    state.dismiss_menu();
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
        state.dismiss_menu();
    }

    // Forward clicks on Overlay/Top layer-shell surfaces (e.g. Waybar, gefnag) directly.
    if let Some(layer) = state.layer_surface_under(pos, &[Layer::Overlay, Layer::Top]) {
        if layer.accepts_keyboard_on_demand() {
            state.focus_layer_surface_on_demand(layer.wl_surface());
        }
        let under = state.surface_under(pos);
        state.seat.pointer.motion(under, serial, time, pos);
        state.seat.pointer.frame();
        state.refresh_pointer_constraints();
        state.seat.pointer.button(button_code, true, serial, time);
        state.seat.pointer.frame();
        return;
    }

    // Intercept clicks/drags on dockapps before routing to windows underneath.
    // A dock drawing below windows yields hits to any window or popup covering it.
    if let Some((dock_idx, tile_idx, local)) = state.dockapps.hit_test_panel(pos)
        && !dock_hidden_by_window(state, dock_idx, pos)
    {
        state.dismiss_grabbed_popups();
        let mods = Modifiers::from_state(&state.seat.keyboard.modifier_state());
        if mouse_btn == MouseButton::Middle
            || (mouse_btn == MouseButton::Left
                && (mods.contains(Modifiers::ALT) || mods.contains(Modifiers::SUPER)))
        {
            state.start_dock_drag_panel(dock_idx, pos);
        } else {
            let abi_btn = match mouse_btn {
                MouseButton::Left => gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT,
                MouseButton::Right => gefach_dockapp_abi::DOCKAPP_BUTTON_RIGHT,
                MouseButton::Middle => gefach_dockapp_abi::DOCKAPP_BUTTON_MIDDLE,
                _ => 0,
            };
            state.pending_dock_press = Some(crate::dockapps::PendingDockPress {
                dock_idx,
                tile_idx,
                local,
                press_pos: pos,
                button: abi_btn,
            });
        }
        return;
    }

    // Route clicks directly to active XDG popups (menus, dropdowns, URL bar).
    if let Some((_root_vid, surf, local)) = state.popup_under(pos) {
        state.seat.pointer.motion(Some((surf, local)), serial, time, pos);
        state.seat.pointer.frame();
        state.refresh_pointer_constraints();
        let btn_serial = next_serial();
        state.note_user_serial(btn_serial);
        state.seat.pointer.button(button_code, true, btn_serial, time);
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
            state.seat.pointer.motion(under, next_serial(), time, pos);
            state.seat.pointer.frame();
            state.refresh_pointer_constraints();
        }
        let btn_serial = next_serial();
        state.note_user_serial(btn_serial);
        state.seat.pointer.button(button_code, true, btn_serial, time);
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

    if let Some((dock_idx, tile_idx, local)) = state.dockapps.hit_test_panel(state.cursor_pos)
        && !dock_hidden_by_window(state, dock_idx, state.cursor_pos)
    {
        if state.dockapps.on_pointer_scroll_panel(
            dock_idx,
            tile_idx,
            local,
            state.cursor_pos,
            vertical as f32,
            &state.theme,
        ) {
            if let Some(panel) = state.dockapps.panels.get(dock_idx) {
                state.mark_rect_dirty(panel.dock_rect);
            }
        }
        return;
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Action;
    use crate::config::keybind::{Keybind, KeysymSpec};
    use crate::config::mousebind::MouseBind;
    use crate::menu::{MenuDef, OpenMenu};
    use crate::output::{OutputModeInfo, OutputState};
    use crate::types::{Rectangle, Size, Subpixel, Transform};
    use crate::view::View;
    use crate::wayland::xdg_shell::ToplevelHandle;
    use std::time::Duration;
    use wayland_server::Display;

    const KEY_ESC: u32 = 1;
    const KEY_TAB: u32 = 15;
    const KEY_ENTER: u32 = 28;
    const KEY_LEFTCTRL: u32 = 29;
    const KEY_A: u32 = 30;
    const KEY_LEFTSHIFT: u32 = 42;
    const KEY_LEFTALT: u32 = 56;
    const KEY_F2: u32 = 60;
    const KEY_KPENTER: u32 = 96;
    const KEY_UP: u32 = 103;
    const KEY_LEFT: u32 = 105;
    const KEY_RIGHT: u32 = 106;
    const KEY_DOWN: u32 = 108;
    const KEY_LEFTMETA: u32 = 125;
    const KEY_RIGHTMETA: u32 = 126;

    const BTN_LEFT: u32 = 0x110;
    const BTN_RIGHT: u32 = 0x111;

    fn make_input_state() -> (Display<GefachState>, GefachState, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let display: Display<GefachState> = Display::new().unwrap();
        let dh = display.handle();
        let mut state = GefachState::new(
            dh.clone(),
            "test-input".to_string(),
            None,
            Some(tmp.path().to_path_buf()),
            false,
        );
        let mode = OutputModeInfo {
            width: 800,
            height: 600,
            refresh_mhz: 60_000,
            preferred: true,
        };
        let out = OutputState::new(
            &dh,
            "HEADLESS-1".to_string(),
            "Test Output".to_string(),
            (300, 200),
            Subpixel::None,
            vec![mode],
            mode,
            Point::from((100, 50)),
            Transform::Normal,
            1.0,
            true,
        );
        state.outputs.push(out);
        state.cursor_pos = Point::from((200.0, 200.0));
        state.rc.workspace_names = vec!["1".into(), "2".into(), "3".into(), "4".into()];
        state.workspaces = crate::workspace::WorkspaceManager::new(&state.rc);
        (display, state, tmp)
    }

    fn add_test_view(state: &mut GefachState, rect: Rectangle<i32, Logical>, ssd: bool) -> u64 {
        let tl = ToplevelHandle::default();
        {
            let mut inner = tl.inner.lock().unwrap();
            inner.app_id = "test-app".to_string();
            inner.title = "Test Window".to_string();
            inner.geometry = Some(Rectangle::from_size(rect.size));
        }
        let id = state.next_view_id;
        state.next_view_id += 1;
        let mut view = View::new(id, tl, 0, ssd);
        view.location = rect.loc;
        view.placed = true;
        state.views.push(view);
        id
    }

    fn press_key(state: &mut GefachState, keycode: u32, time_msec: u32) {
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode,
                state: KeyState::Pressed,
                time_msec,
            },
        );
    }

    fn release_key(state: &mut GefachState, keycode: u32, time_msec: u32) {
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode,
                state: KeyState::Released,
                time_msec,
            },
        );
    }

    fn make_keybind(
        combo: &str,
        on_release: bool,
        allow_when_locked: bool,
        actions: Vec<Action>,
    ) -> Keybind {
        let trigger = Keybind::parse_trigger(combo).expect("valid trigger");
        let (modifiers, keysym) = match trigger {
            KeybindTrigger::Keysym {
                modifiers,
                keysym,
            } => (modifiers, keysym),
            KeybindTrigger::ModifierChord(mods) => (
                mods,
                KeysymSpec {
                    raw: 0,
                },
            ),
        };
        Keybind {
            raw_spec: combo.to_string(),
            trigger,
            modifiers,
            keysym,
            on_release,
            allow_when_locked,
            actions,
        }
    }

    fn title_center(state: &GefachState, vid: u64) -> Point<f64, Logical> {
        let v = state.views.iter().find(|v| v.id == vid).unwrap();
        let m = v.ssd_metrics(&state.theme, &state.rc);
        let c = v.client_geometry();
        Point::from((
            c.loc.x as f64 + c.size.w as f64 / 2.0,
            c.loc.y as f64 - m.titlebar_height as f64 / 2.0,
        ))
    }

    #[test]
    fn pure_helpers_evdev_vt_chord_and_mousebind_matching() {
        assert_eq!(evdev_modifier_bit(42), Some(Modifiers::SHIFT));
        assert_eq!(evdev_modifier_bit(54), Some(Modifiers::SHIFT));
        assert_eq!(evdev_modifier_bit(29), Some(Modifiers::CTRL));
        assert_eq!(evdev_modifier_bit(97), Some(Modifiers::CTRL));
        assert_eq!(evdev_modifier_bit(56), Some(Modifiers::ALT));
        assert_eq!(evdev_modifier_bit(100), Some(Modifiers::ALT));
        assert_eq!(evdev_modifier_bit(125), Some(Modifiers::SUPER));
        assert_eq!(evdev_modifier_bit(126), Some(Modifiers::SUPER));
        assert_eq!(evdev_modifier_bit(30), None);

        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_F1)), Some(1));
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_F2)), Some(2));
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_F12)), Some(12));
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_XF86Switch_VT_1)), Some(1));
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_XF86Switch_VT_3)), Some(3));
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_XF86Switch_VT_12)), Some(12));
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_a)), None);
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_F1 - 1)), None);
        assert_eq!(vt_from_keysym(Keysym::new(keysyms::KEY_F12 + 1)), None);

        // ModifierChordState::on_key_press
        let mut chord = ModifierChordState::default();
        chord.on_key_press(Some(Modifiers::ALT), Modifiers::empty());
        assert_eq!(chord.peak, Modifiers::ALT);
        assert!(!chord.dirty);
        chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::ALT);
        assert_eq!(chord.peak, Modifiers::ALT | Modifiers::SHIFT);
        chord.on_key_press(None, Modifiers::empty());
        assert!(chord.dirty);

        // Non-mod press with empty peak but non-empty norm_mods marks dirty
        let mut chord2 = ModifierChordState::default();
        chord2.on_key_press(None, Modifiers::CTRL);
        assert!(chord2.dirty);

        // Non-mod press with both empty leaves dirty false
        let mut chord3 = ModifierChordState::default();
        chord3.on_key_press(None, Modifiers::empty());
        assert!(!chord3.dirty);

        // AxisSource::to_wl
        assert_eq!(AxisSource::Wheel.to_wl(), WlAxisSource::Wheel);
        assert_eq!(AxisSource::Finger.to_wl(), WlAxisSource::Finger);
        assert_eq!(AxisSource::Continuous.to_wl(), WlAxisSource::Continuous);
        assert_eq!(AxisSource::WheelTilt.to_wl(), WlAxisSource::WheelTilt);

        // find_matching_mousebinds: exact beats broad even if broad is earlier
        let (_disp, mut state, _tmp) = make_input_state();
        state.rc.mousebinds = vec![
            MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::ALT,
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Iconify],
            },
            MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::META,
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Close],
            },
        ];
        let hit_title = find_matching_mousebinds(
            &state,
            MouseContext::Title,
            MouseButton::Left,
            Modifiers::ALT,
            MouseAction::Press,
        )
        .unwrap();
        assert_eq!(hit_title.context, MouseContext::Title);

        let hit_broad = find_matching_mousebinds(
            &state,
            MouseContext::Client,
            MouseButton::Left,
            Modifiers::ALT,
            MouseAction::Press,
        )
        .unwrap();
        assert_eq!(hit_broad.context, MouseContext::Frame);

        assert!(
            find_matching_mousebinds(
                &state,
                MouseContext::Title,
                MouseButton::Right,
                Modifiers::ALT,
                MouseAction::Press,
            )
            .is_none()
        );
        assert!(
            find_matching_mousebinds(
                &state,
                MouseContext::Title,
                MouseButton::Left,
                Modifiers::CTRL,
                MouseAction::Press,
            )
            .is_none()
        );
        assert!(
            find_matching_mousebinds(
                &state,
                MouseContext::Title,
                MouseButton::Left,
                Modifiers::ALT,
                MouseAction::Release,
            )
            .is_none()
        );
    }

    #[test]
    fn pointer_motion_absolute_and_drag_threshold() {
        let (_disp, mut state, _tmp) = make_input_state();
        state.rc.mousebinds = vec![MouseBind {
            context: MouseContext::Title,
            modifiers: Modifiers::empty(),
            button: MouseButton::Left,
            action: MouseAction::Drag,
            actions: vec![Action::Move],
        }];
        let vid = add_test_view(
            &mut state,
            Rectangle::new(Point::from((200, 200)), Size::from((300, 200))),
            true,
        );

        // Relative motion
        handle_input_event(
            &mut state,
            InputEvent::PointerMotion {
                dx: 15.0,
                dy: 25.0,
                time_msec: 1,
            },
        );
        assert_eq!(state.cursor_pos, Point::from((215.0, 225.0)));

        // Absolute motion with non-zero output origin (100, 50, 800, 600)
        handle_input_event(
            &mut state,
            InputEvent::PointerMotionAbsolute {
                norm_x: 0.25,
                norm_y: 0.5,
                time_msec: 2,
            },
        );
        assert_eq!(state.cursor_pos, Point::from((300.0, 350.0)));

        // Drag threshold tests in all 4 directions
        for (dx, dy) in [(4.0, 0.0), (-4.0, 0.0), (0.0, 4.0), (0.0, -4.0)] {
            let press_pos = title_center(&state, vid);
            state.cursor_pos = press_pos;
            state.interactive_move = None;
            state.pending_press = None;
            handle_input_event(
                &mut state,
                InputEvent::PointerButton {
                    button_code: BTN_LEFT,
                    state: ButtonState::Pressed,
                    time_msec: 10,
                },
            );
            assert!(state.pending_press.is_some());

            // Below threshold: 3^2 + 2^2 = 13 < 16
            handle_input_event(
                &mut state,
                InputEvent::PointerMotion {
                    dx: 3.0,
                    dy: 2.0,
                    time_msec: 11,
                },
            );
            assert!(state.interactive_move.is_none());
            assert!(!state.pending_press.as_ref().unwrap().drag_started);

            // Reset to press_pos then cross exact threshold 16.0
            state.cursor_pos = press_pos;
            handle_input_event(
                &mut state,
                InputEvent::PointerMotion {
                    dx,
                    dy,
                    time_msec: 12,
                },
            );
            let mv = state.interactive_move.as_ref().expect("drag should start at dist^2 == 16");
            assert_eq!(mv.start_cursor, press_pos);
            assert_ne!(
                state.views.iter().find(|v| v.id == vid).unwrap().location,
                Point::from((200, 200)),
                "threshold-crossing motion must immediately update interactive move"
            );

            // Further motion while interactive_move is active updates view position
            let loc_before = state.views.iter().find(|v| v.id == vid).unwrap().location;
            handle_input_event(
                &mut state,
                InputEvent::PointerMotion {
                    dx: 20.0,
                    dy: 10.0,
                    time_msec: 13,
                },
            );
            let loc_after = state.views.iter().find(|v| v.id == vid).unwrap().location;
            assert_ne!(loc_before, loc_after);

            handle_input_event(
                &mut state,
                InputEvent::PointerButton {
                    button_code: BTN_LEFT,
                    state: ButtonState::Released,
                    time_msec: 14,
                },
            );
            assert!(state.interactive_move.is_none());
            // Restore view location for next direction
            state.views.iter_mut().find(|v| v.id == vid).unwrap().location =
                Point::from((200, 200));
        }

        // Open menu hover resets cursor_from_client and cursor_icon
        let menu_def = MenuDef {
            id: "test-menu".into(),
            label: None,
            items: vec![
                MenuItem::Action {
                    label: "First".into(),
                    actions: vec![Action::Exit],
                    target_view_id: None,
                },
                MenuItem::Action {
                    label: "Second".into(),
                    actions: vec![Action::Exit],
                    target_view_id: None,
                },
            ],
        };
        let bounds = Rectangle::new(Point::from((100, 50)), Size::from((800, 600)));
        state.rc.font_menu_item.size = 14.0;
        let font_sz = state.rc.font_menu_item.size + 2.0;
        let menu = OpenMenu::open(
            &menu_def,
            Point::from((150, 100)),
            bounds,
            None,
            &state.theme,
            &state.font,
            font_sz,
        );
        let hover_target: Point<f64, Logical> =
            Point::from((menu.position.x as f64 + 10.0, menu.position.y as f64 + 10.0));
        let mut expected_menu = menu.clone();
        expected_menu.update_hover(hover_target, &state.theme, &state.font, font_sz);
        state.open_menu = Some(menu);
        state.cursor_from_client = true;
        state.cursor_icon = CursorIcon::Text;
        state.cursor_pos = Point::from((150.0, 100.0));
        handle_input_event(
            &mut state,
            InputEvent::PointerMotion {
                dx: hover_target.x - 150.0,
                dy: hover_target.y - 100.0,
                time_msec: 20,
            },
        );
        assert!(!state.cursor_from_client);
        assert_eq!(state.cursor_icon, CursorIcon::Default);
        assert_eq!(state.open_menu.as_ref().unwrap().selected, Some(0));
        assert_eq!(state.open_menu.as_ref().unwrap().buffer.bytes, expected_menu.buffer.bytes);
    }

    #[test]
    fn keyboard_vt_switcher_menu_lock_inhibit_and_on_release() {
        let (_disp, mut state, _tmp) = make_input_state();
        let v1 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((120, 100)), Size::from((200, 150))),
            true,
        );
        let v2 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((340, 100)), Size::from((200, 150))),
            true,
        );
        let v3 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((560, 100)), Size::from((200, 150))),
            true,
        );
        state.focus_view(Some(v1));

        // 1. VT switching: Ctrl+Alt+F2 triggers; Ctrl+F2 / Alt+F2 / release do not
        press_key(&mut state, KEY_LEFTCTRL, 1);
        press_key(&mut state, KEY_F2, 2);
        assert_eq!(state.pending_vt_switch, None);
        release_key(&mut state, KEY_F2, 3);
        release_key(&mut state, KEY_LEFTCTRL, 4);

        press_key(&mut state, KEY_LEFTALT, 5);
        press_key(&mut state, KEY_F2, 6);
        assert_eq!(state.pending_vt_switch, None);
        release_key(&mut state, KEY_F2, 7);
        release_key(&mut state, KEY_LEFTALT, 8);

        press_key(&mut state, KEY_LEFTCTRL, 9);
        press_key(&mut state, KEY_LEFTALT, 10);
        press_key(&mut state, KEY_F2, 11);
        assert_eq!(state.pending_vt_switch, Some(2));
        state.pending_vt_switch = None;
        release_key(&mut state, KEY_F2, 12);
        assert_eq!(state.pending_vt_switch, None);
        release_key(&mut state, KEY_LEFTALT, 13);
        release_key(&mut state, KEY_LEFTCTRL, 14);

        // 2. Window switcher navigation, Shift+Tab backward, Escape cancel, Enter/KP_Enter & Alt release commit
        state.rc.keybinds = vec![make_keybind("A-Tab", false, false, vec![Action::NextWindow])];
        press_key(&mut state, KEY_LEFTALT, 20);
        press_key(&mut state, KEY_TAB, 21);
        release_key(&mut state, KEY_TAB, 22);
        assert!(state.cycle.is_some());
        let start_sel = state.cycle.as_ref().unwrap().selected;

        press_key(&mut state, KEY_DOWN, 23);
        release_key(&mut state, KEY_DOWN, 24);
        assert_eq!(state.cycle.as_ref().unwrap().selected, (start_sel + 1) % 3);

        press_key(&mut state, KEY_RIGHT, 25);
        release_key(&mut state, KEY_RIGHT, 26);
        assert_eq!(state.cycle.as_ref().unwrap().selected, (start_sel + 2) % 3);

        press_key(&mut state, KEY_UP, 27);
        release_key(&mut state, KEY_UP, 28);
        assert_eq!(state.cycle.as_ref().unwrap().selected, (start_sel + 1) % 3);

        press_key(&mut state, KEY_LEFT, 29);
        release_key(&mut state, KEY_LEFT, 30);
        assert_eq!(state.cycle.as_ref().unwrap().selected, start_sel);

        // Shift+Tab steps backward; releasing Shift while Alt stays held keeps switcher open
        press_key(&mut state, KEY_LEFTSHIFT, 31);
        press_key(&mut state, KEY_TAB, 32);
        release_key(&mut state, KEY_TAB, 33);
        release_key(&mut state, KEY_LEFTSHIFT, 34);
        assert!(state.cycle.is_some());
        assert_eq!(state.cycle.as_ref().unwrap().selected, (start_sel + 2) % 3);

        // Escape cancels switcher and restores focus to v1
        press_key(&mut state, KEY_ESC, 35);
        release_key(&mut state, KEY_ESC, 36);
        assert!(state.cycle.is_none());
        assert_eq!(state.active_view_id, Some(v1));
        release_key(&mut state, KEY_LEFTALT, 37);

        // Return commits switcher
        press_key(&mut state, KEY_LEFTALT, 40);
        press_key(&mut state, KEY_TAB, 41);
        release_key(&mut state, KEY_TAB, 42);
        let target_return =
            state.cycle.as_ref().unwrap().entries[state.cycle.as_ref().unwrap().selected].view_id;
        press_key(&mut state, KEY_ENTER, 43);
        release_key(&mut state, KEY_ENTER, 44);
        assert!(state.cycle.is_none());
        assert_eq!(state.active_view_id, Some(target_return));
        release_key(&mut state, KEY_LEFTALT, 45);

        // KP_Enter commits switcher
        press_key(&mut state, KEY_LEFTALT, 50);
        press_key(&mut state, KEY_TAB, 51);
        release_key(&mut state, KEY_TAB, 52);
        let target_kp =
            state.cycle.as_ref().unwrap().entries[state.cycle.as_ref().unwrap().selected].view_id;
        press_key(&mut state, KEY_KPENTER, 53);
        release_key(&mut state, KEY_KPENTER, 54);
        assert!(state.cycle.is_none());
        assert_eq!(state.active_view_id, Some(target_kp));
        release_key(&mut state, KEY_LEFTALT, 55);

        // Releasing opening modifier Alt commits switcher
        press_key(&mut state, KEY_LEFTALT, 60);
        press_key(&mut state, KEY_TAB, 61);
        release_key(&mut state, KEY_TAB, 62);
        let target_rel =
            state.cycle.as_ref().unwrap().entries[state.cycle.as_ref().unwrap().selected].view_id;
        release_key(&mut state, KEY_LEFTALT, 63);
        assert!(state.cycle.is_none());
        assert_eq!(state.active_view_id, Some(target_rel));
        let _ = (v2, v3);

        // 3. Open menu keyboard nav: Down/Up skip separator, Return activates Action & Submenu, Escape closes on press only
        let sub_def = MenuDef {
            id: "sub".into(),
            label: Some("Sub".into()),
            items: vec![MenuItem::Action {
                label: "SubItem".into(),
                actions: vec![Action::GoToDesktop {
                    to: "4".into(),
                    wrap: false,
                }],
                target_view_id: None,
            }],
        };
        let main_def = MenuDef {
            id: "main".into(),
            label: None,
            items: vec![
                MenuItem::Action {
                    label: "WS2".into(),
                    actions: vec![Action::GoToDesktop {
                        to: "2".into(),
                        wrap: false,
                    }],
                    target_view_id: None,
                },
                MenuItem::Separator {
                    label: None,
                },
                MenuItem::Submenu {
                    id: "sub".into(),
                    label: "More".into(),
                },
                MenuItem::Action {
                    label: "WS3".into(),
                    actions: vec![Action::GoToDesktop {
                        to: "3".into(),
                        wrap: false,
                    }],
                    target_view_id: None,
                },
            ],
        };
        state.rc.font_menu_item.size = 14.0;
        state.menu_config.menus.insert("sub".into(), sub_def);
        state.menu_config.menus.insert("main".into(), main_def);
        state.open_menu_by_id("main", false, None);
        assert_eq!(state.open_menu.as_ref().unwrap().selected, None);

        let mut expected_kb_menu = state.open_menu.as_ref().unwrap().clone();
        expected_kb_menu.move_selection(1, &state.theme, &state.font, 16.0);
        press_key(&mut state, KEY_DOWN, 70);
        release_key(&mut state, KEY_DOWN, 71);
        assert_eq!(state.open_menu.as_ref().unwrap().selected, Some(0));
        assert_eq!(state.open_menu.as_ref().unwrap().buffer.bytes, expected_kb_menu.buffer.bytes);

        // Down skips Separator (index 1) -> lands on Submenu (index 2)
        press_key(&mut state, KEY_DOWN, 72);
        release_key(&mut state, KEY_DOWN, 73);
        assert_eq!(state.open_menu.as_ref().unwrap().selected, Some(2));

        // Up skips Separator -> back to index 0
        press_key(&mut state, KEY_UP, 74);
        release_key(&mut state, KEY_UP, 75);
        assert_eq!(state.open_menu.as_ref().unwrap().selected, Some(0));

        // Return executes Action and closes menu
        press_key(&mut state, KEY_ENTER, 76);
        release_key(&mut state, KEY_ENTER, 77);
        assert!(state.open_menu.is_none());
        assert_eq!(state.workspaces.current, 1);

        // Return on Submenu opens "sub"
        state.open_menu_by_id("main", false, None);
        press_key(&mut state, KEY_DOWN, 78);
        release_key(&mut state, KEY_DOWN, 79);
        press_key(&mut state, KEY_DOWN, 80);
        release_key(&mut state, KEY_DOWN, 81);
        assert_eq!(state.open_menu.as_ref().unwrap().selected, Some(2));
        press_key(&mut state, KEY_ENTER, 82);
        release_key(&mut state, KEY_ENTER, 83);
        assert_eq!(state.open_menu.as_ref().unwrap().menu_id, "sub");

        // Escape release alone does NOT close menu; press closes it
        state.keys_down.insert(KEY_ESC);
        release_key(&mut state, KEY_ESC, 84);
        assert!(state.open_menu.is_some());
        press_key(&mut state, KEY_ESC, 85);
        release_key(&mut state, KEY_ESC, 86);
        assert!(state.open_menu.is_none());

        // 4. Session lock blocks regular binds & chords, allows allow_when_locked
        state.workspaces.current = 0;
        state.rc.keybinds = vec![
            make_keybind(
                "a",
                false,
                false,
                vec![Action::GoToDesktop {
                    to: "2".into(),
                    wrap: false,
                }],
            ),
            make_keybind(
                "b",
                false,
                true,
                vec![Action::GoToDesktop {
                    to: "3".into(),
                    wrap: false,
                }],
            ),
            make_keybind(
                "A-Shift",
                false,
                false,
                vec![Action::GoToDesktop {
                    to: "4".into(),
                    wrap: false,
                }],
            ),
            make_keybind(
                "C-Shift",
                false,
                true,
                vec![Action::GoToDesktop {
                    to: "2".into(),
                    wrap: false,
                }],
            ),
        ];
        state.session_locked = true;
        press_key(&mut state, KEY_A, 90);
        assert!(state.consumed_keys.contains(&KEY_A) == false);
        release_key(&mut state, KEY_A, 91);
        assert_eq!(state.workspaces.current, 0);

        press_key(&mut state, KEY_LEFTALT, 92);
        press_key(&mut state, KEY_LEFTSHIFT, 93);
        release_key(&mut state, KEY_LEFTSHIFT, 94);
        release_key(&mut state, KEY_LEFTALT, 95);
        assert_eq!(state.workspaces.current, 0);

        // Allowed keybind while locked (b = evdev 48)
        press_key(&mut state, 48, 96);
        assert!(state.consumed_keys.contains(&48));
        release_key(&mut state, 48, 97);
        assert!(!state.consumed_keys.contains(&48));
        assert_eq!(state.workspaces.current, 2);

        // Allowed chord while locked (C-Shift)
        press_key(&mut state, KEY_LEFTCTRL, 98);
        press_key(&mut state, KEY_LEFTSHIFT, 99);
        release_key(&mut state, KEY_LEFTSHIFT, 100);
        release_key(&mut state, KEY_LEFTCTRL, 101);
        assert_eq!(state.workspaces.current, 1);
        state.session_locked = false;

        // 5. Keybind inhibition blocks regular binds & chords, allows ToggleKeybinds
        state.workspaces.current = 0;
        state.keybinds_inhibited = true;
        state.rc.keybinds = vec![
            make_keybind(
                "a",
                false,
                false,
                vec![Action::GoToDesktop {
                    to: "2".into(),
                    wrap: false,
                }],
            ),
            make_keybind(
                "A-Shift",
                false,
                false,
                vec![Action::GoToDesktop {
                    to: "3".into(),
                    wrap: false,
                }],
            ),
            make_keybind("W-a", false, false, vec![Action::ToggleKeybinds]),
        ];
        press_key(&mut state, KEY_A, 110);
        release_key(&mut state, KEY_A, 111);
        assert_eq!(state.workspaces.current, 0);
        assert!(state.keybinds_inhibited);

        press_key(&mut state, KEY_LEFTALT, 112);
        press_key(&mut state, KEY_LEFTSHIFT, 113);
        release_key(&mut state, KEY_LEFTSHIFT, 114);
        release_key(&mut state, KEY_LEFTALT, 115);
        assert_eq!(state.workspaces.current, 0);

        press_key(&mut state, KEY_LEFTMETA, 116);
        press_key(&mut state, KEY_A, 117);
        release_key(&mut state, KEY_A, 118);
        release_key(&mut state, KEY_LEFTMETA, 119);
        assert!(!state.keybinds_inhibited);

        // 6. on_release modifier keybind (Super_L) and dirty chord suppression
        state.workspaces.current = 0;
        state.rc.keybinds = vec![make_keybind(
            "W-Super_L",
            true,
            false,
            vec![Action::GoToDesktop {
                to: "2".into(),
                wrap: false,
            }],
        )];
        press_key(&mut state, KEY_LEFTMETA, 120);
        assert_eq!(state.workspaces.current, 0);
        release_key(&mut state, KEY_LEFTMETA, 121);
        assert_eq!(state.workspaces.current, 1);

        // Two simultaneous Super keys: releasing LeftMeta while RightMeta is held keeps mod bit set (| vs ^)
        state.workspaces.current = 0;
        press_key(&mut state, KEY_LEFTMETA, 122);
        press_key(&mut state, KEY_RIGHTMETA, 123);
        release_key(&mut state, KEY_LEFTMETA, 124);
        assert_eq!(state.workspaces.current, 1);
        release_key(&mut state, KEY_RIGHTMETA, 125);

        // Dirty pure ModifierChord(SUPER) does not fire when non-mod key pressed in between
        state.workspaces.current = 0;
        state.rc.keybinds = vec![make_keybind(
            "Super",
            false,
            false,
            vec![Action::GoToDesktop {
                to: "3".into(),
                wrap: false,
            }],
        )];
        press_key(&mut state, KEY_LEFTMETA, 126);
        press_key(&mut state, KEY_A, 127);
        release_key(&mut state, KEY_A, 128);
        release_key(&mut state, KEY_LEFTMETA, 129);
        assert_eq!(state.workspaces.current, 0);
    }

    #[test]
    fn pointer_button_clicks_doubleclick_border_resize_menu_and_axis() {
        let (_disp, mut state, _tmp) = make_input_state();
        let v1 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((150, 150)), Size::from((250, 180))),
            true,
        );
        let v2 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((450, 150)), Size::from((250, 180))),
            true,
        );
        state.focus_view(Some(v2));
        assert_eq!(state.active_view_id, Some(v2));

        // 1. Unknown button code 999: press dirties chord and updates buttons_down; release does not dirty
        state.mod_chord_peak = Modifiers::ALT;
        state.mod_chord_dirty = false;
        assert_eq!(state.seat.pointer.buttons_down, 0);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: 999,
                state: ButtonState::Released,
                time_msec: 1,
            },
        );
        assert!(!state.mod_chord_dirty);
        assert_eq!(state.seat.pointer.buttons_down, 0);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: 999,
                state: ButtonState::Pressed,
                time_msec: 2,
            },
        );
        assert!(state.mod_chord_dirty);
        assert_eq!(state.seat.pointer.buttons_down, 1);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: 999,
                state: ButtonState::Released,
                time_msec: 3,
            },
        );
        assert_eq!(state.seat.pointer.buttons_down, 0);
        state.mod_chord_peak = Modifiers::empty();
        state.mod_chord_dirty = false;

        // 2. Focus & raise on titlebar click
        state.rc.mousebinds.clear();
        state.cursor_pos = title_center(&state, v1);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 10,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 11,
            },
        );
        assert_eq!(state.active_view_id, Some(v1));

        // 3. Border resize on left click only without modifiers
        let m =
            state.views.iter().find(|v| v.id == v1).unwrap().ssd_metrics(&state.theme, &state.rc);
        let c = state.views.iter().find(|v| v.id == v1).unwrap().client_geometry();
        let right_border = Point::from((
            (c.loc.x + c.size.w) as f64 + (m.border_width as f64 / 2.0).max(0.5),
            c.loc.y as f64 + c.size.h as f64 / 2.0,
        ));
        state.cursor_pos = right_border;
        // Right button does not resize
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_RIGHT,
                state: ButtonState::Pressed,
                time_msec: 20,
            },
        );
        assert!(state.interactive_resize.is_none());
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_RIGHT,
                state: ButtonState::Released,
                time_msec: 21,
            },
        );
        // Ctrl held does not resize
        press_key(&mut state, KEY_LEFTCTRL, 22);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 23,
            },
        );
        assert!(state.interactive_resize.is_none());
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 24,
            },
        );
        release_key(&mut state, KEY_LEFTCTRL, 25);
        // Plain left-click starts resize; release finishes it
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 26,
            },
        );
        assert!(state.interactive_resize.is_some());
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 27,
            },
        );
        assert!(state.interactive_resize.is_none());

        // Interactive move finished on release
        state.interactive_move = Some(crate::state::InteractiveMove {
            view_id: v1,
            start_cursor: Point::from((200.0, 200.0)),
            start_location: Point::from((150, 150)),
            pending_snap: None,
        });
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 28,
            },
        );
        assert!(state.interactive_move.is_none());

        // 4. Release, Click, and DoubleClick (positive + 4 negative cases)
        state.rc.doubleclick_time_ms = 400;
        state.rc.mousebinds = vec![
            MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Release,
                actions: vec![Action::GoToDesktop {
                    to: "2".into(),
                    wrap: false,
                }],
            },
            MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::GoToDesktop {
                    to: "3".into(),
                    wrap: false,
                }],
            },
            MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::DoubleClick,
                actions: vec![Action::ToggleAlwaysOnTop],
            },
        ];
        state.last_click = None;
        state.workspaces.current = 0;
        state.views.iter_mut().find(|v| v.id == v1).unwrap().omnipresent = true;
        state.views.iter_mut().find(|v| v.id == v1).unwrap().stacking =
            crate::view::StackingLayer::Normal;
        let tc = title_center(&state, v1);
        state.cursor_pos = tc;

        // First click sets last_click, triggers Release then Click
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 30,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 31,
            },
        );
        assert_eq!(state.workspaces.current, 2);
        assert!(state.last_click.is_some());
        assert_eq!(
            state.views.iter().find(|v| v.id == v1).unwrap().stacking,
            crate::view::StackingLayer::Normal
        );

        // Second click within 8px and doubleclick_time_ms fires DoubleClick and clears last_click
        state.cursor_pos = Point::from((tc.x + 5.0, tc.y));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 32,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 33,
            },
        );
        assert_eq!(
            state.views.iter().find(|v| v.id == v1).unwrap().stacking,
            crate::view::StackingLayer::Top
        );
        assert!(state.last_click.is_none());

        let is_top = |st: &GefachState| {
            st.views.iter().find(|v| v.id == v1).unwrap().stacking
                == crate::view::StackingLayer::Top
        };

        // Reset stacking for negative double-click tests (v1 stays at exact same geometry)
        state.views.iter_mut().find(|v| v.id == v1).unwrap().stacking =
            crate::view::StackingLayer::Normal;

        // Negative 1: > 8px away on X
        state.last_click = Some((MouseButton::Left, MouseContext::Title, Instant::now(), tc));
        state.cursor_pos = Point::from((tc.x + 9.0, tc.y));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 40,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 41,
            },
        );
        assert!(!is_top(&state));

        // Negative 2: > 8px away on Y
        state.last_click = Some((
            MouseButton::Left,
            MouseContext::Title,
            Instant::now(),
            Point::from((tc.x, tc.y - 9.0)),
        ));
        state.cursor_pos = tc;
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 42,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 43,
            },
        );
        assert!(!is_top(&state));

        // Negative 3: different button
        state.last_click = Some((MouseButton::Right, MouseContext::Title, Instant::now(), tc));
        state.cursor_pos = tc;
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 44,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 45,
            },
        );
        assert!(!is_top(&state));

        // Negative 4: expired timestamp
        state.last_click = Some((
            MouseButton::Left,
            MouseContext::Title,
            Instant::now() - Duration::from_millis(state.rc.doubleclick_time_ms + 50),
            tc,
        ));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 46,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 47,
            },
        );
        assert!(!is_top(&state));

        // Negative 5: different context
        state.last_click = Some((MouseButton::Left, MouseContext::Root, Instant::now(), tc));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 48,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 49,
            },
        );
        assert!(!is_top(&state));

        // 5. Menu pointer click: Action closes menu & runs action, Submenu opens submenu, outside closes
        state.menu_config.menus.insert(
            "pm-sub".into(),
            MenuDef {
                id: "pm-sub".into(),
                label: None,
                items: vec![MenuItem::Action {
                    label: "Leaf".into(),
                    actions: vec![Action::GoToDesktop {
                        to: "4".into(),
                        wrap: false,
                    }],
                    target_view_id: None,
                }],
            },
        );
        state.menu_config.menus.insert(
            "pm-main".into(),
            MenuDef {
                id: "pm-main".into(),
                label: None,
                items: vec![
                    MenuItem::Action {
                        label: "Go2".into(),
                        actions: vec![Action::GoToDesktop {
                            to: "2".into(),
                            wrap: false,
                        }],
                        target_view_id: None,
                    },
                    MenuItem::Submenu {
                        id: "pm-sub".into(),
                        label: "Sub".into(),
                    },
                ],
            },
        );
        state.workspaces.current = 0;
        state.cursor_pos = Point::from((120.0, 80.0));
        state.open_menu_by_id("pm-main", true, None);
        let menu_pos = state.open_menu.as_ref().unwrap().position;
        let menu_sz = state.open_menu.as_ref().unwrap().size;
        state.cursor_pos = Point::from((menu_pos.x as f64 + 10.0, menu_pos.y as f64 + 10.0));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 50,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 51,
            },
        );
        assert!(state.open_menu.is_none());
        assert_eq!(state.workspaces.current, 1);

        // Click submenu item
        state.cursor_pos = Point::from((120.0, 80.0));
        state.open_menu_by_id("pm-main", true, None);
        state.cursor_pos =
            Point::from((menu_pos.x as f64 + 10.0, menu_pos.y as f64 + menu_sz.h as f64 - 10.0));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 52,
            },
        );
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 53,
            },
        );
        assert_eq!(state.open_menu.as_ref().unwrap().menu_id, "pm-sub");

        // Click outside closes menu
        state.cursor_pos = Point::from((850.0, 600.0));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 54,
            },
        );
        assert!(state.open_menu.is_none());

        // 5b. Press-bind early return (interactive_move and open_menu) + Client drag suppression
        state.rc.mousebinds = vec![
            MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Move],
            },
            MouseBind {
                context: MouseContext::Root,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::ShowMenu {
                    menu: "pm-main".into(),
                    at_cursor: true,
                }],
            },
            MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Drag,
                actions: vec![Action::Move],
            },
            MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::ALT,
                button: MouseButton::Left,
                action: MouseAction::Drag,
                actions: vec![Action::Move],
            },
        ];
        state.pending_press = None;
        state.cursor_pos = tc;
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 55,
            },
        );
        assert!(state.interactive_move.is_some());
        assert!(state.pending_press.is_none());
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 56,
            },
        );

        state.pending_press = None;
        state.cursor_pos = Point::from((105.0, 55.0)); // empty root
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 57,
            },
        );
        assert!(state.open_menu.is_some());
        assert!(state.pending_press.is_none());
        state.open_menu = None;

        // Client area: plain Left press is forwarded (buttons_down == 1), Alt+Left is suppressed for WM drag
        state.cursor_pos = Point::from((250.0, 220.0));
        state.seat.pointer.buttons_down = 0;
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 58,
            },
        );
        assert_eq!(state.seat.pointer.buttons_down, 1);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 59,
            },
        );
        assert_eq!(state.seat.pointer.buttons_down, 0);

        press_key(&mut state, KEY_LEFTALT, 60);
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 61,
            },
        );
        assert_eq!(state.seat.pointer.buttons_down, 0);
        release_key(&mut state, KEY_LEFTALT, 62);
        state.pending_press = None;

        // 6. PointerAxis scroll mousebinds on Root
        state.rc.mousebinds = vec![
            (MouseButton::ScrollUp, "1"),
            (MouseButton::ScrollDown, "2"),
            (MouseButton::ScrollLeft, "3"),
            (MouseButton::ScrollRight, "4"),
        ]
        .into_iter()
        .map(|(button, to)| MouseBind {
            context: MouseContext::Root,
            modifiers: Modifiers::empty(),
            button,
            action: MouseAction::Scroll,
            actions: vec![Action::GoToDesktop {
                to: to.into(),
                wrap: false,
            }],
        })
        .collect();
        state.views.clear();
        state.cursor_pos = Point::from((105.0, 55.0)); // empty root
        state.workspaces.current = 3;

        handle_input_event(
            &mut state,
            InputEvent::PointerAxis {
                horizontal: 0.0,
                vertical: -10.0,
                horizontal_v120: None,
                vertical_v120: Some(-120),
                source: AxisSource::Wheel,
                time_msec: 60,
            },
        );
        assert_eq!(state.workspaces.current, 0);

        handle_input_event(
            &mut state,
            InputEvent::PointerAxis {
                horizontal: 0.0,
                vertical: 10.0,
                horizontal_v120: None,
                vertical_v120: Some(120),
                source: AxisSource::Wheel,
                time_msec: 61,
            },
        );
        assert_eq!(state.workspaces.current, 1);

        handle_input_event(
            &mut state,
            InputEvent::PointerAxis {
                horizontal: -10.0,
                vertical: 0.0,
                horizontal_v120: Some(-120),
                vertical_v120: None,
                source: AxisSource::Wheel,
                time_msec: 62,
            },
        );
        assert_eq!(state.workspaces.current, 2);

        handle_input_event(
            &mut state,
            InputEvent::PointerAxis {
                horizontal: 10.0,
                vertical: 0.0,
                horizontal_v120: Some(120),
                vertical_v120: None,
                source: AxisSource::Wheel,
                time_msec: 63,
            },
        );
        assert_eq!(state.workspaces.current, 3);

        // Zero scroll does not change workspace (must start != 3 to catch >= on horizontal > 0.0), and dirties chord
        state.workspaces.current = 0;
        state.mod_chord_peak = Modifiers::ALT;
        state.mod_chord_dirty = false;
        handle_input_event(
            &mut state,
            InputEvent::PointerAxis {
                horizontal: 0.0,
                vertical: 0.0,
                horizontal_v120: None,
                vertical_v120: None,
                source: AxisSource::Continuous,
                time_msec: 64,
            },
        );
        assert_eq!(state.workspaces.current, 0);
        assert!(state.mod_chord_dirty);
    }

    #[test]
    fn pointer_relative_focus_drag_escape_and_multibutton() {
        use std::os::unix::net::UnixStream;
        use std::sync::Arc;
        use wayland_client::protocol::{
            wl_compositor::WlCompositor as CComp, wl_data_device::WlDataDevice as CDd,
            wl_data_device_manager::WlDataDeviceManager as CDdm, wl_pointer::WlPointer as CPtr,
            wl_registry, wl_seat::WlSeat as CSeat, wl_surface::WlSurface as CSurf,
        };
        use wayland_client::{Connection, Dispatch as CDisp, Proxy, QueueHandle};
        use wayland_protocols::wp::relative_pointer::zv1::client::{
            zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1 as CRelMgr,
            zwp_relative_pointer_v1::{self as c_rp, ZwpRelativePointerV1 as CRelPtr},
        };

        #[derive(Default)]
        struct RelCli {
            comp: Option<CComp>,
            seat: Option<CSeat>,
            ddm: Option<CDdm>,
            rel_mgr: Option<CRelMgr>,
            rel_times: Vec<(u32, u32)>,
        }

        impl CDisp<wl_registry::WlRegistry, ()> for RelCli {
            fn event(
                s: &mut Self,
                reg: &wl_registry::WlRegistry,
                ev: wl_registry::Event,
                _: &(),
                _: &Connection,
                qh: &QueueHandle<Self>,
            ) {
                if let wl_registry::Event::Global {
                    name,
                    interface,
                    version,
                } = ev
                {
                    match interface.as_str() {
                        "wl_compositor" => s.comp = Some(reg.bind(name, version.min(4), qh, ())),
                        "wl_seat" => s.seat = Some(reg.bind(name, version.min(5), qh, ())),
                        "wl_data_device_manager" => {
                            s.ddm = Some(reg.bind(name, version.min(3), qh, ()));
                        }
                        "zwp_relative_pointer_manager_v1" => {
                            s.rel_mgr = Some(reg.bind(name, 1, qh, ()));
                        }
                        _ => {}
                    }
                }
            }
        }
        macro_rules! ignore {
            ($($t:ty),* $(,)?) => {$(
                impl CDisp<$t, ()> for RelCli {
                    fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
                }
            )*};
        }
        ignore!(CComp, CSurf, CSeat, CPtr, CDdm, CDd, CRelMgr);
        impl CDisp<CRelPtr, ()> for RelCli {
            fn event(
                s: &mut Self,
                _: &CRelPtr,
                ev: c_rp::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let c_rp::Event::RelativeMotion {
                    utime_hi,
                    utime_lo,
                    ..
                } = ev
                {
                    s.rel_times.push((utime_hi, utime_lo));
                }
            }
        }

        let (mut display, mut state, _tmp) = make_input_state();
        let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
        let srv_client = display
            .handle()
            .insert_client(srv_sock, Arc::new(crate::state::GefachClientState::default()))
            .unwrap();
        let conn = Connection::from_socket(cli_sock).unwrap();
        let mut eq = conn.new_event_queue::<RelCli>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut cli = RelCli::default();

        let pump = |display: &mut Display<GefachState>,
                    state: &mut GefachState,
                    conn: &Connection,
                    eq: &mut wayland_client::EventQueue<RelCli>,
                    cli: &mut RelCli| {
            for _ in 0..3 {
                let _ = conn.flush();
                let _ = display.dispatch_clients(state);
                let _ = display.flush_clients();
                let _ = eq.dispatch_pending(cli);
                if let Some(g) = eq.prepare_read() {
                    let _ = g.read();
                }
                let _ = eq.dispatch_pending(cli);
            }
        };

        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        let c_surf = cli.comp.as_ref().unwrap().create_surface(&qh, ());
        let c_ptr = cli.seat.as_ref().unwrap().get_pointer(&qh, ());
        let c_rel = cli.rel_mgr.as_ref().unwrap().get_relative_pointer(&c_ptr, &qh, ());
        let c_dd = cli.ddm.as_ref().unwrap().get_data_device(cli.seat.as_ref().unwrap(), &qh, ());
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);

        let srv_surf: wayland_server::protocol::wl_surface::WlSurface = srv_client
            .object_from_protocol_id(&display.handle(), c_surf.id().protocol_id())
            .unwrap();
        let tl = ToplevelHandle::default();
        {
            let mut inner = tl.inner.lock().unwrap();
            inner.wl_surface = Some(srv_surf.clone());
            inner.geometry = Some(Rectangle::from_size(Size::from((250, 180))));
        }
        let id = state.next_view_id;
        state.next_view_id += 1;
        let mut view = View::new(id, tl, 0, true);
        view.location = Point::from((150, 150));
        view.placed = true;
        state.views.push(view);

        // Click on client area when pointer focus is None must set pointer focus.
        // Default Client/Left/Press runs Focus first, which already syncs the
        // pointer, so `!=` and `==` at the later motion check look the same.
        // With no mousebind, only the `!=` branch enters the surface.
        state.rc.mousebinds.clear();
        assert!(state.seat.pointer.focused_surface().is_none());
        state.cursor_pos = Point::from((250.0, 220.0));
        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Pressed,
                time_msec: 100,
            },
        );
        assert_eq!(state.seat.pointer.focused_surface(), Some(&srv_surf));

        // Relative motion converts time_msec * 1000 to microseconds (L116)
        handle_input_event(
            &mut state,
            InputEvent::PointerMotion {
                dx: 5.0,
                dy: 3.0,
                time_msec: 2000,
            },
        );
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.rel_times.last().copied(), Some((0, 2_000_000)));

        // Drag grab: release with buttons_down == 2 keeps drag active (L624)
        let drag_serial = next_serial();
        state.seat.pointer.buttons_down = 2;
        state.seat.pointer.grab_serial = Some(drag_serial);
        c_dd.start_drag(None, &c_surf, None, drag_serial);
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert!(state.data_device_state.drag_grabbing());

        handle_input_event(
            &mut state,
            InputEvent::PointerButton {
                button_code: BTN_LEFT,
                state: ButtonState::Released,
                time_msec: 2001,
            },
        );
        assert!(state.data_device_state.drag_grabbing());

        // Non-Escape press keeps drag active (L265 == -> !=)
        press_key(&mut state, KEY_A, 2002);
        release_key(&mut state, KEY_A, 2003);
        assert!(state.data_device_state.drag_grabbing());

        // Escape release does NOT cancel drag (L265 delete !)
        state.keys_down.insert(KEY_ESC);
        release_key(&mut state, KEY_ESC, 2004);
        assert!(state.data_device_state.drag_grabbing());

        // Escape press cancels drag
        press_key(&mut state, KEY_ESC, 2005);
        assert!(!state.data_device_state.drag_grabbing());

        drop((c_dd, c_rel, c_ptr, c_surf, cli, qh, eq, conn, srv_surf, srv_client, state, display));
    }

    #[test]
    fn cycle_release_keeps_open_while_opener_is_held() {
        let (_disp, mut state, _tmp) = make_input_state();
        let v1 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((10, 10)), Size::from((80, 60))),
            true,
        );
        let _v2 = add_test_view(
            &mut state,
            Rectangle::new(Point::from((200, 10)), Size::from((80, 60))),
            true,
        );
        state.focus_view(Some(v1));
        // `a` is pressed before the cycle, so its release is not swallowed and
        // reaches the opener check. `&&` keeps the switcher while Alt is held.
        // `||` commits, because the opener set is already non-empty.
        state.rc.keybinds = vec![make_keybind("A-Tab", false, false, vec![Action::NextWindow])];

        press_key(&mut state, KEY_LEFTALT, 1);
        press_key(&mut state, KEY_A, 2);
        press_key(&mut state, KEY_TAB, 3);
        assert!(state.cycle.is_some());
        assert!(state.cycle.as_ref().unwrap().held_mods.contains(Modifiers::ALT));

        release_key(&mut state, KEY_A, 4);
        assert!(
            state.cycle.is_some(),
            "releasing a key held from before the cycle must not commit while Alt is held"
        );

        release_key(&mut state, KEY_TAB, 5);
        release_key(&mut state, KEY_LEFTALT, 6);
        assert!(state.cycle.is_none(), "releasing Alt commits the switcher");
    }

    #[test]
    fn ime_grab_forwards_only_unbound_presses() {
        use std::os::unix::net::UnixStream;
        use std::sync::Arc;
        use wayland_client::protocol::{wl_registry, wl_seat::WlSeat as CSeat};
        use wayland_client::{Connection, Dispatch as CDisp, Proxy, QueueHandle};
        use wayland_protocols_misc::zwp_input_method_v2::client::{
            zwp_input_method_keyboard_grab_v2::{
                self as c_grab, ZwpInputMethodKeyboardGrabV2 as CGrab,
            },
            zwp_input_method_manager_v2::ZwpInputMethodManagerV2 as CImMgr,
            zwp_input_method_v2::ZwpInputMethodV2 as CIm,
        };

        #[derive(Default)]
        struct ImCli {
            seat: Option<CSeat>,
            mgr: Option<CImMgr>,
            keys: Vec<(u32, bool)>,
        }

        impl CDisp<wl_registry::WlRegistry, ()> for ImCli {
            fn event(
                s: &mut Self,
                reg: &wl_registry::WlRegistry,
                ev: wl_registry::Event,
                _: &(),
                _: &Connection,
                qh: &QueueHandle<Self>,
            ) {
                if let wl_registry::Event::Global {
                    name,
                    interface,
                    version,
                } = ev
                {
                    match interface.as_str() {
                        "wl_seat" => s.seat = Some(reg.bind(name, version.min(5), qh, ())),
                        "zwp_input_method_manager_v2" => {
                            s.mgr = Some(reg.bind(name, version.min(1), qh, ()));
                        }
                        _ => {}
                    }
                }
            }
        }

        impl CDisp<CSeat, ()> for ImCli {
            fn event(
                _: &mut Self,
                _: &CSeat,
                _: <CSeat as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        impl CDisp<CImMgr, ()> for ImCli {
            fn event(
                _: &mut Self,
                _: &CImMgr,
                _: <CImMgr as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        impl CDisp<CIm, ()> for ImCli {
            fn event(
                _: &mut Self,
                _: &CIm,
                _: <CIm as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        impl CDisp<CGrab, ()> for ImCli {
            fn event(
                s: &mut Self,
                _: &CGrab,
                ev: c_grab::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let c_grab::Event::Key {
                    key,
                    state,
                    ..
                } = ev
                {
                    let pressed = matches!(
                        state,
                        wayland_client::WEnum::Value(
                            wayland_client::protocol::wl_keyboard::KeyState::Pressed
                        )
                    );
                    s.keys.push((key, pressed));
                }
            }
        }

        let (mut display, mut state, _tmp) = make_input_state();
        let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
        display
            .handle()
            .insert_client(srv_sock, Arc::new(crate::state::GefachClientState::default()))
            .unwrap();
        let conn = Connection::from_socket(cli_sock).unwrap();
        let mut eq = conn.new_event_queue::<ImCli>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut cli = ImCli::default();

        let pump = |display: &mut Display<GefachState>,
                    state: &mut GefachState,
                    conn: &Connection,
                    eq: &mut wayland_client::EventQueue<ImCli>,
                    cli: &mut ImCli| {
            for _ in 0..4 {
                let _ = conn.flush();
                let _ = display.dispatch_clients(state);
                let _ = display.flush_clients();
                let _ = eq.dispatch_pending(cli);
                if let Some(g) = eq.prepare_read() {
                    let _ = g.read();
                }
                let _ = eq.dispatch_pending(cli);
            }
        };

        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        let im = cli.mgr.as_ref().expect("input method global").get_input_method(
            cli.seat.as_ref().unwrap(),
            &qh,
            (),
        );
        let _grab = im.grab_keyboard(&qh, ());
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert!(crate::protocols::input_ext::ime_grabbed(&state));

        state.rc.keybinds = vec![make_keybind(
            "a",
            false,
            false,
            vec![Action::GoToDesktop {
                to: "2".into(),
                wrap: false,
            }],
        )];
        state.workspaces.current = 0;

        // Unbound press is forwarded as pressed, release as released.
        // `!is_release` deleted would mark the press as released.
        press_key(&mut state, 48, 10);
        release_key(&mut state, 48, 11);
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.keys, vec![(48, true), (48, false)]);

        // A matched bind is intercepted: the action runs and the grab sees nothing.
        // `&&` → `||` would still forward the key while ime_grabbed is true.
        press_key(&mut state, KEY_A, 12);
        release_key(&mut state, KEY_A, 13);
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(state.workspaces.current, 1);
        assert_eq!(cli.keys, vec![(48, true), (48, false)]);

        drop((im, _grab, cli, qh, eq, conn, state, display));
    }

    #[test]
    fn lock_state_change_broadcasts_layout_snapshot_only_when_changed() {
        use crate::ipc::LayoutIpcServer;
        use std::io::Read;
        use std::os::unix::net::UnixStream;

        let (_disp, mut state, tmp) = make_input_state();
        let socket = tmp.path().join("layout.sock");
        let snapshot = state.layout_snapshot();
        let (mut server, _listener) = LayoutIpcServer::bind(socket, &snapshot).unwrap();
        let (server_stream, mut client_stream) = UnixStream::pair().unwrap();
        server.add_client(server_stream).unwrap();
        client_stream.set_nonblocking(true).unwrap();

        let drain = |stream: &mut UnixStream| -> Vec<u8> {
            let mut out = Vec::new();
            let mut buf = [0u8; 512];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => out.extend_from_slice(&buf[..n]),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(err) => panic!("layout ipc read: {err}"),
                }
            }
            out
        };
        let initial = drain(&mut client_stream);
        assert!(initial.contains(&b'\n'), "initial snapshot should be sent on connect");
        assert!(!state.seat.keyboard.caps_lock());
        assert!(!state.seat.keyboard.num_lock());

        state.layout_ipc = Some(server);

        // An ordinary key does not change locks, so no layout broadcast is sent.
        press_key(&mut state, KEY_A, 1);
        assert!(drain(&mut client_stream).is_empty(), "unchanged locks must not broadcast");
        release_key(&mut state, KEY_A, 2);

        // Caps Lock toggles lock state and must broadcast the updated snapshot.
        press_key(&mut state, 58, 3);
        assert!(state.seat.keyboard.caps_lock());
        let changed = drain(&mut client_stream);
        assert!(changed.contains(&b'\n'), "lock change must broadcast layout JSON");
        release_key(&mut state, 58, 4);
    }

    #[test]
    fn dock_hidden_button_motion_and_scroll_gates() {
        use crate::dockapps::runtime::test_support;
        use crate::dockapps::{DockPanelConfig, PendingDockPress};

        const BTN_MIDDLE: u32 = 0x112;
        let (_disp, mut state, _tmp) = make_input_state();
        let tile = Rectangle::new(Point::from((300, 200)), Size::from((64, 64)));
        let point = Point::from((310.0, 210.0));
        state.dockapps.add_test_panel(tile, vec![tile], crate::dockapps::DockBehavior::Above);

        // Above docks are never hidden, even with a window underneath.
        assert!(!dock_hidden_by_window(&state, 0, point));
        let vid = add_test_view(&mut state, tile, false);
        assert_eq!(state.view_under(point).map(|(v, _)| v), Some(vid));
        assert!(!dock_hidden_by_window(&state, 0, point));

        // Below docks are hidden only when a window/popup covers the point.
        state.dockapps.panels[0].config.behavior = crate::dockapps::DockBehavior::Below;
        assert!(dock_hidden_by_window(&state, 0, point));
        state.views.clear();
        assert!(!dock_hidden_by_window(&state, 0, point));

        // Restore an Above dock and remove the view for button/motion tests.
        state.dockapps.panels[0].config.behavior = crate::dockapps::DockBehavior::Above;
        state.cursor_pos = point;

        // Left press creates a pending dock press with the left ABI button.
        state.pending_dock_press = None;
        state.pending_press = None;
        handle_pointer_button(&mut state, BTN_LEFT, ButtonState::Pressed, 10);
        let press = state.pending_dock_press.expect("left press on dock");
        assert_eq!(press.button, gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT);
        assert!(state.dock_drag.is_none());

        // Right press creates a right ABI press.
        state.pending_dock_press = None;
        handle_pointer_button(&mut state, BTN_RIGHT, ButtonState::Pressed, 11);
        let press = state.pending_dock_press.expect("right press on dock");
        assert_eq!(press.button, gefach_dockapp_abi::DOCKAPP_BUTTON_RIGHT);

        // Middle press starts a dock drag instead of a click.
        state.pending_dock_press = None;
        state.dock_drag = None;
        handle_pointer_button(&mut state, BTN_MIDDLE, ButtonState::Pressed, 12);
        assert!(state.dock_drag.is_some(), "middle press should start dock drag");
        assert!(state.pending_dock_press.is_none());

        // Left+Alt and Left+Super drag; Right+Alt stays a click.
        state.dock_drag = None;
        state.pending_dock_press = None;
        press_key(&mut state, KEY_LEFTALT, 13);
        handle_pointer_button(&mut state, BTN_LEFT, ButtonState::Pressed, 14);
        assert!(state.dock_drag.is_some(), "left+alt should drag dock");
        assert!(state.pending_dock_press.is_none());
        state.dock_drag = None;
        state.pending_dock_press = None;
        handle_pointer_button(&mut state, BTN_RIGHT, ButtonState::Pressed, 15);
        assert!(state.dock_drag.is_none(), "right+alt must not drag dock");
        assert_eq!(
            state.pending_dock_press.as_ref().map(|p| p.button),
            Some(gefach_dockapp_abi::DOCKAPP_BUTTON_RIGHT)
        );
        release_key(&mut state, KEY_LEFTALT, 16);

        state.dock_drag = None;
        state.pending_dock_press = None;
        press_key(&mut state, KEY_LEFTMETA, 17);
        handle_pointer_button(&mut state, BTN_LEFT, ButtonState::Pressed, 18);
        assert!(state.dock_drag.is_some(), "left+super should drag dock");
        release_key(&mut state, KEY_LEFTMETA, 19);
        state.dock_drag = None;
        state.pending_dock_press = None;

        // A covered Below dock does not intercept button presses.
        state.dockapps.panels[0].config.behavior = crate::dockapps::DockBehavior::Below;
        let _cover = add_test_view(&mut state, tile, false);
        state.pending_dock_press = None;
        handle_pointer_button(&mut state, BTN_LEFT, ButtonState::Pressed, 20);
        assert!(state.pending_dock_press.is_none(), "covered below dock must not get click");
        state.views.clear();
        state.dockapps.panels[0].config.behavior = crate::dockapps::DockBehavior::Above;

        // Pending dock press motion: exact 5px axis threshold starts a drag.
        let prime_press = |state: &mut GefachState, button: u32, at: Point<f64, Logical>| {
            state.dock_drag = None;
            state.pending_dock_press = Some(PendingDockPress {
                dock_idx: 0,
                tile_idx: 0,
                local: Point::from((10.0, 10.0)),
                press_pos: at,
                button,
            });
        };
        let left = gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT;
        prime_press(&mut state, left, Point::from((300.0, 200.0)));
        handle_pointer_motion(&mut state, Point::from((305.0, 200.0)), 21);
        assert!(state.dock_drag.is_some(), "5px horizontal motion starts drag");
        assert!(state.pending_dock_press.is_none());

        // (4,3) gives 16+9=25; kills sum -> difference and dx/dy multiply -> add/div.
        prime_press(&mut state, left, Point::from((300.0, 200.0)));
        handle_pointer_motion(&mut state, Point::from((304.0, 203.0)), 22);
        assert!(state.dock_drag.is_some(), "(4,3) diagonal threshold starts drag");

        // (0,5) gives 25; kills y-square arithmetic and sum -> product.
        prime_press(&mut state, left, Point::from((300.0, 200.0)));
        handle_pointer_motion(&mut state, Point::from((300.0, 205.0)), 23);
        assert!(state.dock_drag.is_some(), "(0,5) vertical threshold starts drag");

        // Just below threshold stays pending.
        prime_press(&mut state, left, Point::from((300.0, 200.0)));
        handle_pointer_motion(&mut state, Point::from((304.0, 200.0)), 24);
        assert!(state.dock_drag.is_none());
        assert!(state.pending_dock_press.is_some());

        // Negative dx=-3 (9<25) must not start; dx + prep would become 303 -> starts.
        prime_press(&mut state, left, Point::from((100.0, 10.0)));
        handle_pointer_motion(&mut state, Point::from((97.0, 10.0)), 25);
        assert!(state.dock_drag.is_none(), "negative 3px dx stays below threshold");

        // dx=4 with press.x=1: correct 16<25; dx / press.x = 5 -> starts.
        prime_press(&mut state, left, Point::from((1.0, 1.0)));
        handle_pointer_motion(&mut state, Point::from((5.0, 1.0)), 26);
        assert!(state.dock_drag.is_none(), "dx division must not inflate distance");

        // Same two checks for dy.
        prime_press(&mut state, left, Point::from((10.0, 100.0)));
        handle_pointer_motion(&mut state, Point::from((10.0, 97.0)), 27);
        assert!(state.dock_drag.is_none(), "negative 3px dy stays below threshold");
        prime_press(&mut state, left, Point::from((1.0, 1.0)));
        handle_pointer_motion(&mut state, Point::from((1.0, 5.0)), 28);
        assert!(state.dock_drag.is_none(), "dy division must not inflate distance");

        // Non-left press never drags even past the threshold.
        prime_press(
            &mut state,
            gefach_dockapp_abi::DOCKAPP_BUTTON_RIGHT,
            Point::from((300.0, 200.0)),
        );
        handle_pointer_motion(&mut state, Point::from((320.0, 220.0)), 29);
        assert!(state.dock_drag.is_none(), "right press must not start dock drag");
        assert!(state.pending_dock_press.is_some());
        state.pending_dock_press = None;

        // Visible Above dock receives scroll events.
        state.cursor_pos = point;
        test_support::reset_pointer();
        handle_pointer_axis(&mut state, 0.0, 4.5, None, None, AxisSource::Wheel, 30);
        assert_eq!(
            test_support::POINTER_KIND.load(std::sync::atomic::Ordering::SeqCst),
            gefach_dockapp_abi::DOCKAPP_POINTER_SCROLL
        );
        assert_eq!(
            test_support::POINTER_SCROLL_BITS.load(std::sync::atomic::Ordering::SeqCst),
            4.5f32.to_bits()
        );

        // A Below dock covered by a window does not receive scroll events.
        state.dockapps.panels[0].config.behavior = crate::dockapps::DockBehavior::Below;
        let _cover = add_test_view(&mut state, tile, false);
        test_support::reset_pointer();
        handle_pointer_axis(&mut state, 0.0, 4.5, None, None, AxisSource::Wheel, 31);
        assert_eq!(
            test_support::POINTER_KIND.load(std::sync::atomic::Ordering::SeqCst),
            u32::MAX,
            "covered dock must not intercept scroll"
        );
        let _ = DockPanelConfig::default();
    }

    #[test]
    fn pzdc_guard_state_activation_recovery_and_forced_hold() {
        let (_disp, mut state, _tmp) = make_input_state();
        let tile = Rectangle::new(Point::from((120, 120)), Size::from((40, 40)));
        state.dockapps.add_test_panel(tile, vec![tile], crate::dockapps::DockBehavior::Above);
        state.rc.pzdc_guard_graceful_degradation = true;
        state.rc.pzdc_guard_retry_ms = 2000;
        crate::pzdc_guard::take_pzdc_guard_request();

        assert!(state.enter_pzdc_guard("test", false));
        assert!(state.pzdc_guard_active());
        assert!(state.dockapps.is_pzdc_active());
        assert!(state.burn_animations.is_empty());
        assert!(state.next_timer_wait().is_some());
        assert!(state.exit_pzdc_guard());
        assert!(!state.pzdc_guard_active());
        assert!(!state.dockapps.is_pzdc_active());

        // Forced debug mode stays active across ticks and timer wait until nopzdc.
        state.force_pzdc_guard(true);
        assert!(state.pzdc_guard_active());
        assert!(state.pzdc_guard.forced);
        assert!(state.next_timer_wait().is_none());
        state.tick_timers();
        assert!(state.pzdc_guard_active());
        state.force_pzdc_guard(false);
        assert!(!state.pzdc_guard_active());

        // Allocation failure request enters automatically on tick.
        crate::pzdc_guard::request_pzdc_guard();
        state.tick_timers();
        assert!(state.pzdc_guard_active());
        assert!(!state.pzdc_guard.forced);
        state.force_pzdc_guard(false);
        assert!(!state.pzdc_guard_active());
    }

    #[test]
    fn pzdc_guard_uses_solid_window_decorations_without_ssd_textures() {
        let (_disp, mut state, _tmp) = make_input_state();
        let _vid = add_test_view(
            &mut state,
            Rectangle::new(Point::from((200, 200)), Size::from((300, 200))),
            true,
        );
        let out_name = state.outputs[0].name.clone();
        let normal = crate::render::collect_output_render_items(&mut state, &out_name, false);
        assert!(
            normal.iter().any(|item| matches!(item, crate::render::RenderItem::Pixel { .. })),
            "normal mode should draw the cached SSD texture"
        );
        state.force_pzdc_guard(true);
        assert!(state.pzdc_guard_active());
        let degraded = crate::render::collect_output_render_items(&mut state, &out_name, false);
        assert!(
            degraded.iter().any(|item| matches!(item, crate::render::RenderItem::Solid { .. }))
        );
        assert!(
            !degraded.iter().any(|item| matches!(item, crate::render::RenderItem::Pixel { .. })),
            "PZDCguard must draw solid decorations instead of SSD textures"
        );
        // Dragged content is hidden while PZDCguard is active.
        state.interactive_move = Some(crate::state::InteractiveMove {
            view_id: _vid,
            start_cursor: Point::from((250.0, 150.0)),
            start_location: Point::new(200, 200),
            pending_snap: None,
        });
        let dragged = crate::render::collect_output_render_items(&mut state, &out_name, false);
        assert!(
            !dragged.iter().any(|item| matches!(item, crate::render::RenderItem::Surface { .. }))
        );
        state.interactive_move = None;
        state.force_pzdc_guard(false);
    }

    mod pointer_constraint_tests {
        use super::*;
        use std::os::unix::net::UnixStream;
        use std::sync::Arc;
        use wayland_client::protocol::{
            wl_compositor::WlCompositor as CComp, wl_pointer::WlPointer as CPtr,
            wl_region::WlRegion as CRegion, wl_registry, wl_seat::WlSeat as CSeat,
            wl_surface::WlSurface as CSurf,
        };
        use wayland_client::{Connection, EventQueue, Proxy, QueueHandle};
        use wayland_protocols::wp::pointer_constraints::zv1::client::{
            zwp_confined_pointer_v1::{self as c_conf, ZwpConfinedPointerV1 as CConfined},
            zwp_locked_pointer_v1::{self as c_lock, ZwpLockedPointerV1 as CLocked},
            zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1 as CConstraints},
        };
        use wayland_protocols::wp::relative_pointer::zv1::client::{
            zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1 as CRelMgr,
            zwp_relative_pointer_v1::{self as c_rp, ZwpRelativePointerV1 as CRelPtr},
        };

        #[derive(Debug, Clone, PartialEq)]
        enum PcEvent {
            Enter {
                x: f64,
                y: f64,
            },
            Leave,
            Motion {
                x: f64,
                y: f64,
            },
            Button {
                button: u32,
                pressed: bool,
            },
            Frame,
            Rel {
                dx: f64,
                dy: f64,
            },
            Locked,
            Unlocked,
            Confined,
            Unconfined,
        }

        #[derive(Default)]
        struct PcCli {
            reg: Option<wl_registry::WlRegistry>,
            comp: Option<CComp>,
            seat: Option<CSeat>,
            constraints: Option<CConstraints>,
            rel_mgr: Option<CRelMgr>,
            events: Vec<PcEvent>,
        }

        impl wayland_client::Dispatch<wl_registry::WlRegistry, ()> for PcCli {
            fn event(
                s: &mut Self,
                reg: &wl_registry::WlRegistry,
                ev: wl_registry::Event,
                _: &(),
                _: &Connection,
                qh: &QueueHandle<Self>,
            ) {
                if let wl_registry::Event::Global {
                    name,
                    interface,
                    version,
                } = ev
                {
                    match interface.as_str() {
                        "wl_compositor" => {
                            s.comp = Some(reg.bind(name, version.min(4), qh, ()));
                            s.reg = Some(reg.clone());
                        }
                        "wl_seat" => s.seat = Some(reg.bind(name, version.min(5), qh, ())),
                        "zwp_pointer_constraints_v1" => {
                            s.constraints = Some(reg.bind(name, 1, qh, ()));
                        }
                        "zwp_relative_pointer_manager_v1" => {
                            s.rel_mgr = Some(reg.bind(name, 1, qh, ()));
                        }
                        _ => {}
                    }
                }
            }
        }

        macro_rules! ignore_pc_events {
            ($($t:ty),* $(,)?) => {
                $(
                    impl wayland_client::Dispatch<$t, ()> for PcCli {
                        fn event(
                            _: &mut Self,
                            _: &$t,
                            _: <$t as Proxy>::Event,
                            _: &(),
                            _: &Connection,
                            _: &QueueHandle<Self>,
                        ) {
                        }
                    }
                )*
            };
        }
        ignore_pc_events!(CComp, CSurf, CSeat, CRegion, CConstraints, CRelMgr,);

        impl wayland_client::Dispatch<CPtr, ()> for PcCli {
            fn event(
                s: &mut Self,
                _: &CPtr,
                ev: wayland_client::protocol::wl_pointer::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                use wayland_client::protocol::wl_pointer::Event as P;
                match ev {
                    P::Enter {
                        surface_x,
                        surface_y,
                        ..
                    } => s.events.push(PcEvent::Enter {
                        x: surface_x,
                        y: surface_y,
                    }),
                    P::Leave {
                        ..
                    } => s.events.push(PcEvent::Leave),
                    P::Motion {
                        surface_x,
                        surface_y,
                        ..
                    } => s.events.push(PcEvent::Motion {
                        x: surface_x,
                        y: surface_y,
                    }),
                    P::Button {
                        button,
                        state,
                        ..
                    } => {
                        let pressed = matches!(
                            state,
                            wayland_client::WEnum::Value(
                                wayland_client::protocol::wl_pointer::ButtonState::Pressed
                            )
                        );
                        s.events.push(PcEvent::Button {
                            button,
                            pressed,
                        });
                    }
                    P::Frame => s.events.push(PcEvent::Frame),
                    _ => {}
                }
            }
        }

        impl wayland_client::Dispatch<CRelPtr, ()> for PcCli {
            fn event(
                s: &mut Self,
                _: &CRelPtr,
                ev: c_rp::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let c_rp::Event::RelativeMotion {
                    dx,
                    dy,
                    ..
                } = ev
                {
                    s.events.push(PcEvent::Rel {
                        dx,
                        dy,
                    });
                }
            }
        }

        impl wayland_client::Dispatch<CLocked, ()> for PcCli {
            fn event(
                s: &mut Self,
                _: &CLocked,
                ev: c_lock::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match ev {
                    c_lock::Event::Locked => s.events.push(PcEvent::Locked),
                    c_lock::Event::Unlocked => s.events.push(PcEvent::Unlocked),
                    _ => {}
                }
            }
        }

        impl wayland_client::Dispatch<CConfined, ()> for PcCli {
            fn event(
                s: &mut Self,
                _: &CConfined,
                ev: c_conf::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match ev {
                    c_conf::Event::Confined => s.events.push(PcEvent::Confined),
                    c_conf::Event::Unconfined => s.events.push(PcEvent::Unconfined),
                    _ => {}
                }
            }
        }

        struct PcHarness {
            display: wayland_server::Display<GefachState>,
            state: GefachState,
            _tmp: tempfile::TempDir,
            conn: Connection,
            eq: EventQueue<PcCli>,
            qh: QueueHandle<PcCli>,
            cli: PcCli,
            srv_client: wayland_server::Client,
        }

        impl PcHarness {
            fn new() -> Self {
                let (display, state, _tmp) = make_input_state();
                let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
                let srv_client = display
                    .handle()
                    .insert_client(srv_sock, Arc::new(crate::state::GefachClientState::default()))
                    .unwrap();
                let conn = Connection::from_socket(cli_sock).unwrap();
                let eq = conn.new_event_queue::<PcCli>();
                let qh = eq.handle();
                let _reg = conn.display().get_registry(&qh, ());
                let mut h = Self {
                    display,
                    state,
                    _tmp,
                    conn,
                    eq,
                    qh,
                    cli: PcCli::default(),
                    srv_client,
                };
                h.cli.reg = Some(_reg);
                h.state.rc.mousebinds.clear();
                h.pump();
                h
            }

            fn pump(&mut self) {
                let Self {
                    display,
                    state,
                    conn,
                    eq,
                    cli,
                    ..
                } = self;
                for _ in 0..4 {
                    let _ = conn.flush();
                    let _ = display.dispatch_clients(state);
                    let _ = display.flush_clients();
                    let _ = eq.dispatch_pending(cli);
                    if let Some(guard) = eq.prepare_read() {
                        let _ = guard.read();
                    }
                    let _ = eq.dispatch_pending(cli);
                }
            }

            fn take_events(&mut self) -> Vec<PcEvent> {
                self.pump();
                std::mem::take(&mut self.cli.events)
            }

            fn create_surface(
                &mut self,
                size: Size<i32, Logical>,
                location: Point<i32, Logical>,
            ) -> (CSurf, wayland_server::protocol::wl_surface::WlSurface, u64) {
                let comp = self.cli.comp.clone().expect("wl_compositor");
                let c_surf = comp.create_surface(&self.qh, ());
                self.pump();
                let srv_surf: wayland_server::protocol::wl_surface::WlSurface = self
                    .srv_client
                    .object_from_protocol_id(&self.display.handle(), c_surf.id().protocol_id())
                    .unwrap();
                if let Some(data) = crate::wayland::compositor::SurfaceData::of(&srv_surf) {
                    let mut st = data.inner.lock().unwrap();
                    st.buffer_px = (size.w, size.h);
                    st.buffer_size = size;
                }
                let tl = ToplevelHandle::default();
                {
                    let mut inner = tl.inner.lock().unwrap();
                    inner.wl_surface = Some(srv_surf.clone());
                    inner.geometry = Some(Rectangle::from_size(size));
                }
                let id = self.state.next_view_id;
                self.state.next_view_id += 1;
                let mut view = View::new(id, tl, 0, false);
                view.location = location;
                view.placed = true;
                self.state.views.push(view);
                (c_surf, srv_surf, id)
            }

            fn region_rect(&self, x: i32, y: i32, w: i32, h: i32) -> CRegion {
                let comp = self.cli.comp.clone().expect("wl_compositor");
                let region = comp.create_region(&self.qh, ());
                region.add(x, y, w, h);
                region
            }

            fn set_input_rect(&mut self, surf: &CSurf, x: i32, y: i32, w: i32, h: i32) {
                let region = self.region_rect(x, y, w, h);
                surf.set_input_region(Some(&region));
                region.destroy();
                surf.commit();
                self.pump();
            }

            fn focus_pointer(&mut self, pos: Point<f64, Logical>, time: u32) {
                self.state.cursor_pos = pos;
                handle_input_event(
                    &mut self.state,
                    InputEvent::PointerMotion {
                        dx: 0.0,
                        dy: 0.0,
                        time_msec: time,
                    },
                );
            }

            fn pointer(&self) -> CPtr {
                self.cli.seat.clone().expect("wl_seat").get_pointer(&self.qh, ())
            }

            fn relative(&self, pointer: &CPtr) -> CRelPtr {
                self.cli.rel_mgr.clone().expect("relative pointer manager").get_relative_pointer(
                    pointer,
                    &self.qh,
                    (),
                )
            }

            fn constraints(&self) -> CConstraints {
                self.cli.constraints.clone().expect("pointer constraints global")
            }
        }

        fn approx(a: f64, b: f64) {
            assert!((a - b).abs() < 1e-3, "expected {b}, got {a}");
        }

        #[test]
        fn pointer_constraint_lock_relative_motion_hint_and_buttons() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let _c_rel = h.relative(&c_ptr);
            let (c_surf, _srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            h.pump();
            let constraints = h.constraints();
            let locked =
                constraints.lock_pointer(&c_surf, &c_ptr, None, Lifetime::Persistent, &h.qh, ());
            h.pump();
            assert!(!h.state.pointer_is_locked());
            h.cli.events.clear();

            h.focus_pointer(Point::from((250.0, 220.0)), 10);
            let events = h.take_events();
            assert_eq!(
                events,
                vec![
                    PcEvent::Enter {
                        x: 100.0,
                        y: 70.0
                    },
                    PcEvent::Frame,
                    PcEvent::Locked,
                ]
            );
            assert!(h.state.pointer_is_locked());

            h.cli.events.clear();
            let frozen = h.state.cursor_pos;
            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 12.5,
                    dy: -4.25,
                    time_msec: 20,
                },
            );
            let events = h.take_events();
            assert_eq!(
                events,
                vec![
                    PcEvent::Rel {
                        dx: 12.5,
                        dy: -4.25
                    },
                    PcEvent::Frame,
                ]
            );
            assert_eq!(h.state.cursor_pos, frozen);
            assert!(
                !events.iter().any(|e| matches!(e, PcEvent::Motion { .. })),
                "locked pointer must not emit wl_pointer.motion"
            );

            h.cli.events.clear();
            handle_input_event(
                &mut h.state,
                InputEvent::PointerButton {
                    button_code: BTN_LEFT,
                    state: ButtonState::Pressed,
                    time_msec: 30,
                },
            );
            let events = h.take_events();
            assert_eq!(h.state.seat.pointer.buttons_down, 1);
            assert_eq!(
                events,
                vec![
                    PcEvent::Button {
                        button: BTN_LEFT,
                        pressed: true,
                    },
                    PcEvent::Frame,
                ]
            );

            h.cli.events.clear();
            locked.set_cursor_position_hint(40.0, 30.0);
            h.pump();
            assert!(
                h.state.pointer_constraints[0].cursor_hint.is_none(),
                "cursor hint is double-buffered until surface commit"
            );
            c_surf.commit();
            h.pump();
            assert_eq!(h.state.pointer_constraints[0].cursor_hint, Some((40.0, 30.0)));
            assert!(h.state.pointer_is_locked());

            h.cli.events.clear();
            locked.destroy();
            let events = h.take_events();
            assert!(!h.state.pointer_is_locked());
            approx(h.state.cursor_pos.x, 190.0);
            approx(h.state.cursor_pos.y, 180.0);
            assert_eq!(
                events,
                vec![
                    PcEvent::Motion {
                        x: 40.0,
                        y: 30.0
                    },
                    PcEvent::Frame,
                ],
                "unlock hint warp must emit motion without relative motion"
            );
        }

        #[test]
        fn pointer_constraint_confine_region_commit_and_unconfine() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let _c_rel = h.relative(&c_ptr);
            let (c_surf, _srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            h.pump();
            let region = h.region_rect(20, 20, 80, 60);
            let confined = h.constraints().confine_pointer(
                &c_surf,
                &c_ptr,
                Some(&region),
                Lifetime::Persistent,
                &h.qh,
                (),
            );
            h.pump();
            assert!(!h.state.pointer_is_locked());
            h.cli.events.clear();

            h.focus_pointer(Point::from((200.0, 200.0)), 1);
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Confined));
            assert_eq!(h.state.pointer_constraints.len(), 1);
            assert!(h.state.pointer_constraints[0].active);

            h.cli.events.clear();
            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 500.0,
                    dy: 0.0,
                    time_msec: 2,
                },
            );
            let events = h.take_events();
            approx(h.state.cursor_pos.x, 150.0 + 100.0 - 1.0 / 256.0);
            approx(h.state.cursor_pos.y, 200.0);
            assert!(events.contains(&PcEvent::Rel {
                dx: 500.0,
                dy: 0.0
            }));
            assert!(events.iter().any(|e| matches!(e, PcEvent::Motion { .. })));
            assert!(events.contains(&PcEvent::Frame));

            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 0.0,
                    dy: -500.0,
                    time_msec: 3,
                },
            );
            h.pump();
            approx(h.state.cursor_pos.x, 150.0 + 100.0 - 1.0 / 256.0);
            approx(h.state.cursor_pos.y, 150.0 + 20.0);

            // set_region is double-buffered until the surface commits. The new
            // region excludes the pointer, so the active confinement warps it
            // to the nearest allowed point with wl_pointer.motion and no
            // relative motion.
            let tiny = h.region_rect(10, 10, 30, 30);
            confined.set_region(Some(&tiny));
            h.pump();
            assert!(h.state.pointer_constraints[0].region.is_some());
            assert_eq!(
                h.state.pointer_constraints[0].pending_region.as_ref().map(|r| r.is_some()),
                Some(true)
            );
            h.cli.events.clear();
            c_surf.commit();
            let events = h.take_events();
            approx(h.state.cursor_pos.x, 150.0 + 40.0 - 1.0 / 256.0);
            approx(h.state.cursor_pos.y, 150.0 + 20.0);
            assert!(h.state.pointer_constraints[0].active);
            assert_eq!(
                events,
                vec![
                    PcEvent::Motion {
                        x: 40.0 - 1.0 / 256.0,
                        y: 20.0,
                    },
                    PcEvent::Frame,
                ]
            );

            h.cli.events.clear();
            confined.destroy();
            h.pump();
            assert!(h.state.pointer_constraints.is_empty());
            assert!(h.cli.events.is_empty());
        }

        #[test]
        fn pointer_constraint_confine_without_region_uses_surface_input_region() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let (c_surf, _srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            h.set_input_rect(&c_surf, 50, 40, 100, 80);
            let confined = h.constraints().confine_pointer(
                &c_surf,
                &c_ptr,
                None,
                Lifetime::Persistent,
                &h.qh,
                (),
            );
            h.pump();
            h.cli.events.clear();

            h.focus_pointer(Point::from((250.0, 230.0)), 1);
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Confined));

            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: -400.0,
                    dy: 0.0,
                    time_msec: 2,
                },
            );
            h.pump();
            approx(h.state.cursor_pos.x, 150.0 + 50.0);
            approx(h.state.cursor_pos.y, 230.0);

            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 0.0,
                    dy: -400.0,
                    time_msec: 3,
                },
            );
            h.pump();
            approx(h.state.cursor_pos.x, 150.0 + 50.0);
            approx(h.state.cursor_pos.y, 150.0 + 40.0);

            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 500.0,
                    dy: 0.0,
                    time_msec: 4,
                },
            );
            h.pump();
            approx(h.state.cursor_pos.x, 150.0 + 150.0 - 1.0 / 256.0);
            approx(h.state.cursor_pos.y, 150.0 + 40.0);
            assert!(h.state.pointer_constraints[0].active);
            drop(confined);
        }

        #[test]
        fn pointer_constraint_lock_region_input_intersection_and_reactivation() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let (c_surf, _srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            h.set_input_rect(&c_surf, 100, 80, 60, 50);
            let disjoint = h.region_rect(0, 0, 50, 50);
            let locked = h.constraints().lock_pointer(
                &c_surf,
                &c_ptr,
                Some(&disjoint),
                Lifetime::Persistent,
                &h.qh,
                (),
            );
            h.pump();
            h.cli.events.clear();

            // Focus exists inside the surface input region, but the effective
            // region is the intersection with the disjoint constraint region,
            // so the lock must not activate yet.
            h.focus_pointer(Point::from((270.0, 250.0)), 1);
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Enter {
                x: 120.0,
                y: 100.0
            }));
            assert!(!events.contains(&PcEvent::Locked));
            assert!(!h.state.pointer_is_locked());

            // Clearing the region is double-buffered. Before the commit the
            // effective region is still the old disjoint one.
            locked.set_region(None);
            let events = h.take_events();
            assert!(!events.contains(&PcEvent::Locked));
            assert!(!h.state.pointer_is_locked());
            c_surf.commit();
            let events = h.take_events();
            assert_eq!(events, vec![PcEvent::Locked]);
            assert!(h.state.pointer_is_locked());

            // Active lock: shrink the region so the pointer is no longer in it.
            let relock = h.region_rect(150, 80, 10, 50);
            locked.set_region(Some(&relock));
            c_surf.commit();
            let events = h.take_events();
            assert_eq!(events, vec![PcEvent::Unlocked]);
            assert!(!h.state.pointer_is_locked());
            assert_eq!(h.state.pointer_constraints.len(), 1);
            assert!(!h.state.pointer_constraints[0].defunct);

            // Persistent constraint reactivates when the pointer enters the
            // new region after the commit applied it.
            h.cli.events.clear();
            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 35.0,
                    dy: 0.0,
                    time_msec: 2,
                },
            );
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Motion {
                x: 155.0,
                y: 100.0
            }));
            assert!(events.contains(&PcEvent::Locked));
            assert!(h.state.pointer_is_locked());
            drop(locked);
        }

        #[test]
        fn pointer_constraint_surface_destroy_unlocks_and_cleans_up() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let (c_surf, _srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            let locked = h.constraints().lock_pointer(
                &c_surf,
                &c_ptr,
                None,
                Lifetime::Persistent,
                &h.qh,
                (),
            );
            h.pump();
            h.cli.events.clear();
            h.focus_pointer(Point::from((250.0, 220.0)), 1);
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Locked));
            assert!(h.state.pointer_is_locked());

            h.cli.events.clear();
            c_surf.destroy();
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Unlocked));
            assert!(h.state.pointer_constraints.is_empty());
            assert!(!h.state.pointer_is_locked());
            drop(locked);
        }

        #[test]
        fn pointer_constraint_duplicate_raises_already_constrained() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let (c_surf, srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            let constraints = h.constraints();
            let locked =
                constraints.lock_pointer(&c_surf, &c_ptr, None, Lifetime::Persistent, &h.qh, ());
            h.pump();
            assert_eq!(h.state.pointer_constraints.len(), 1);
            assert!(h.state.pointer_constraint_conflict(&srv_surf));

            // The second request on the same surface raises `already_constrained`;
            // wayland-server disconnects the offending client, whose resources
            // are then cleaned up instead of leaving a second constraint behind.
            let duplicate =
                constraints.confine_pointer(&c_surf, &c_ptr, None, Lifetime::Persistent, &h.qh, ());
            h.pump();
            assert!(h.state.pointer_constraints.is_empty());
            assert!(!h.state.pointer_constraint_conflict(&srv_surf));
            drop(duplicate);
            drop(locked);
        }

        #[test]
        fn pointer_constraint_oneshot_defunct_after_deactivation() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let (c_surf, _srv_surf, _vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            let region = h.region_rect(0, 0, 50, 50);
            let locked = h.constraints().lock_pointer(
                &c_surf,
                &c_ptr,
                Some(&region),
                Lifetime::Oneshot,
                &h.qh,
                (),
            );
            h.pump();
            h.focus_pointer(Point::from((170.0, 170.0)), 1);
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Locked));
            assert!(h.state.pointer_is_locked());

            // A region change that excludes the pointer unlocks and defuncts a
            // oneshot constraint: moving into the new region must not re-lock.
            let next = h.region_rect(100, 100, 50, 50);
            locked.set_region(Some(&next));
            c_surf.commit();
            let events = h.take_events();
            assert_eq!(events, vec![PcEvent::Unlocked]);
            assert!(!h.state.pointer_is_locked());
            assert!(h.state.pointer_constraints.is_empty());

            h.cli.events.clear();
            handle_input_event(
                &mut h.state,
                InputEvent::PointerMotion {
                    dx: 100.0,
                    dy: 100.0,
                    time_msec: 2,
                },
            );
            let events = h.take_events();
            assert!(events.iter().any(|e| matches!(e, PcEvent::Motion { .. })));
            assert!(!events.contains(&PcEvent::Locked));
            assert!(h.state.pointer_constraints.is_empty());
        }

        #[test]
        fn pointer_constraint_confine_focus_loss_unconfines() {
            let mut h = PcHarness::new();
            let c_ptr = h.pointer();
            let (c_surf, _srv_surf, vid) =
                h.create_surface(Size::from((250, 180)), Point::from((150, 150)));
            let confined = h.constraints().confine_pointer(
                &c_surf,
                &c_ptr,
                None,
                Lifetime::Persistent,
                &h.qh,
                (),
            );
            h.pump();
            h.focus_pointer(Point::from((200.0, 200.0)), 1);
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Confined));
            assert!(h.state.pointer_constraints[0].active);

            // Removing the focused view makes the pointer lose focus.
            h.state.views.retain(|v| v.id != vid);
            h.state.sync_pointer_focus();
            let events = h.take_events();
            assert!(events.contains(&PcEvent::Leave));
            assert!(events.contains(&PcEvent::Unconfined));
            assert!(!h.state.pointer_constraints[0].active);
            assert_eq!(h.state.pointer_constraints.len(), 1);
            drop(confined);
        }
    }
}
