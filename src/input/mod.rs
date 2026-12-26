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
//! Keyboard and pointer event handling for gefach.

pub mod cursor;

use std::time::Instant;

use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
    KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::input::keyboard::{FilterResult, Keysym, keysyms};
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::config::keybind::{KeybindTrigger, Modifiers, modifier_bit_for_keysym};
use crate::config::mousebind::{MouseAction, MouseButton, MouseContext};
use crate::menu::MenuItem;
use crate::state::{GefachState, PendingButtonPress};
use crate::view::ssd::SsdPart;

pub fn handle_input_event<I: InputBackend>(state: &mut GefachState, event: InputEvent<I>) {
    match event {
        InputEvent::Keyboard {
            event,
        } => handle_keyboard::<I>(state, event),
        InputEvent::PointerMotion {
            event,
        } => {
            let delta = event.delta();
            let proposed =
                Point::from((state.cursor_pos.x + delta.x, state.cursor_pos.y + delta.y));
            let pos = state.clamp_cursor(proposed);
            handle_pointer_motion(state, pos, event.time_msec());
        }
        InputEvent::PointerMotionAbsolute {
            event,
        } => {
            let bounds = state.total_layout_bounds();
            let pos_raw = event.position_transformed(bounds.size);
            let proposed =
                Point::from((bounds.loc.x as f64 + pos_raw.x, bounds.loc.y as f64 + pos_raw.y));
            let pos = state.clamp_cursor(proposed);
            handle_pointer_motion(state, pos, event.time_msec());
        }
        InputEvent::PointerButton {
            event,
        } => {
            handle_pointer_button(state, event.button_code(), event.state(), event.time_msec());
        }
        InputEvent::PointerAxis {
            event,
        } => {
            handle_pointer_axis::<I>(state, event);
        }
        _ => {}
    }
}

fn handle_keyboard<I: InputBackend>(state: &mut GefachState, event: I::KeyboardKeyEvent) {
    let keycode = event.key_code();
    let key_state = event.state();
    let serial = SERIAL_COUNTER.next_serial();
    let time = event.time_msec();

    let Some(keyboard) = state.keyboard() else {
        return;
    };

    let mut pending_actions = Vec::new();
    let mut intercept = false;

    let cycle_active = state.cycle.is_some();
    let menu_active = state.open_menu.is_some();
    let session_locked = state.session_locked;
    let keybinds_inhibited = state.keybinds_inhibited;
    let keybinds = state.rc.keybinds.clone();

    let mut vt_switch = None;
    let mut cancel_cycle = false;
    let mut commit_cycle = false;
    let mut menu_nav: Option<MenuNav> = None;

    keyboard.input::<(), _>(state, keycode, key_state, serial, time, |st, mods, handle| {
        let raw_sym = handle.modified_sym();
        let base_sym = handle.raw_syms().first().copied().unwrap_or(raw_sym);
        let latin_sym = handle.raw_latin_sym_or_raw_current_sym().unwrap_or(base_sym);
        let lab_mods = Modifiers::from_smithay(*mods);
        let norm_mods = lab_mods.normalized();
        let mod_bit = modifier_bit_for_keysym(base_sym);
        let is_release = key_state == KeyState::Released;

        // Track pure modifier chords (e.g. Alt+Shift) cleanly so Alt+Shift+Tab never triggers.
        if !is_release {
            if mod_bit.is_some() {
                st.mod_chord_peak |= norm_mods;
            } else {
                st.mod_chord_dirty = true;
            }
        }

        // Ctrl+Alt+F1..F12 VT switch
        if key_state == KeyState::Pressed && lab_mods.contains(Modifiers::CTRL | Modifiers::ALT) {
            if let Some(vt) = vt_from_keysym(base_sym) {
                vt_switch = Some(vt);
                intercept = true;
                return FilterResult::Intercept(());
            }
        }

        // Release Alt commits window switcher cycle
        if cycle_active && is_release && !mods.alt {
            commit_cycle = true;
            intercept = true;
            return FilterResult::Intercept(());
        }

        // Modal cycle keys
        if cycle_active && !is_release {
            if raw_sym.raw() == keysyms::KEY_Escape {
                cancel_cycle = true;
                intercept = true;
                return FilterResult::Intercept(());
            }
            if raw_sym.raw() == keysyms::KEY_Tab || raw_sym.raw() == keysyms::KEY_ISO_Left_Tab {
                let fwd = !mods.shift;
                let font_sz = st.rc.font_osd.size + 2.0;
                if let Some(ref mut c) = st.cycle {
                    c.step(fwd, &st.theme, &st.font, font_sz);
                }
                intercept = true;
                return FilterResult::Intercept(());
            }
        }

        // Modal menu navigation
        if menu_active && !is_release {
            match raw_sym.raw() {
                keysyms::KEY_Escape => {
                    menu_nav = Some(MenuNav::Close);
                    intercept = true;
                    return FilterResult::Intercept(());
                }
                keysyms::KEY_Up => {
                    menu_nav = Some(MenuNav::Move(-1));
                    intercept = true;
                    return FilterResult::Intercept(());
                }
                keysyms::KEY_Down => {
                    menu_nav = Some(MenuNav::Move(1));
                    intercept = true;
                    return FilterResult::Intercept(());
                }
                keysyms::KEY_Return => {
                    menu_nav = Some(MenuNav::Activate);
                    intercept = true;
                    return FilterResult::Intercept(());
                }
                _ => {}
            }
        }

        // Fire pure modifier chord binds on release of the first modifier key,
        // forwarding the release so clients never see a stuck modifier.
        if is_release && mod_bit.is_some() {
            let peak = st.mod_chord_peak;
            let dirty = st.mod_chord_dirty;
            if !dirty && !peak.is_empty() && !cycle_active && !menu_active {
                for kb in &keybinds {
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
                        pending_actions = kb.actions.clone();
                        st.mod_chord_dirty = true;
                        if norm_mods.is_empty() {
                            st.mod_chord_peak = Modifiers::empty();
                            st.mod_chord_dirty = false;
                        }
                        return FilterResult::Forward;
                    }
                }
            }
            if norm_mods.is_empty() {
                st.mod_chord_peak = Modifiers::empty();
                st.mod_chord_dirty = false;
            }
        }

        let mods_for_match = if is_release {
            lab_mods | mod_bit.unwrap_or_default()
        } else {
            lab_mods
        };
        for kb in &keybinds {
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
                && !kb.actions.iter().any(|a| matches!(a, crate::actions::Action::ToggleKeybinds))
            {
                continue;
            }
            if kb.matches_key(mods_for_match, raw_sym, base_sym, latin_sym) {
                pending_actions = kb.actions.clone();
                // For modifier keys with explicit onRelease binds, forward release to avoid stuck mods.
                if is_release && mod_bit.is_some() {
                    return FilterResult::Forward;
                }
                intercept = true;
                return FilterResult::Intercept(());
            }
        }

        FilterResult::Forward
    });

    if let Some(vt) = vt_switch {
        state.pending_vt_switch = Some(vt);
        return;
    }
    if cancel_cycle {
        state.cycle = None;
        return;
    }
    if commit_cycle {
        if let Some(c) = state.cycle.take() {
            if let Some(vid) = c.selected_view_id() {
                state.raise_view(vid);
                state.focus_view(Some(vid));
            }
        }
        return;
    }
    if let Some(nav) = menu_nav {
        let font_sz = state.rc.font_menu_item.size + 1.0;
        match nav {
            MenuNav::Close => state.open_menu = None,
            MenuNav::Move(delta) => {
                if let Some(ref mut m) = state.open_menu {
                    m.move_selection(delta, &state.theme, &state.font, font_sz);
                }
            }
            MenuNav::Activate => {
                if let Some(menu) = state.open_menu.take() {
                    if let Some(MenuItem::Action {
                        actions,
                        ..
                    }) = menu.selected_item()
                    {
                        for a in actions.clone() {
                            state.execute_action(&a, menu.target_view_id);
                        }
                    }
                }
            }
        }
        return;
    }

    if intercept || !pending_actions.is_empty() {
        for action in pending_actions {
            state.execute_action(&action, None);
        }
    }
}

enum MenuNav {
    Close,
    Move(i32),
    Activate,
}

fn vt_from_keysym(sym: Keysym) -> Option<i32> {
    let raw = sym.raw();
    if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&raw) {
        Some((raw - keysyms::KEY_XF86Switch_VT_1 + 1) as i32)
    } else if (keysyms::KEY_F1..=keysyms::KEY_F12).contains(&raw) {
        Some((raw - keysyms::KEY_F1 + 1) as i32)
    } else {
        None
    }
}

fn handle_pointer_motion(state: &mut GefachState, pos: Point<f64, Logical>, time: u32) {
    // Check drag threshold on pending mouse button press
    if let Some(mut press) = state.pending_press.take() {
        if !press.drag_started {
            let dx = pos.x - press.press_pos.x;
            let dy = pos.y - press.press_pos.y;
            if dx * dx + dy * dy >= 16.0 {
                let actions = find_matching_mousebinds(
                    state,
                    press.context,
                    press.modifiers,
                    press.button,
                    MouseAction::Drag,
                );
                if !actions.is_empty() {
                    press.drag_started = true;
                    for a in actions {
                        state.execute_action(&a, press.view_id);
                    }
                }
            }
        }
        state.pending_press = Some(press);
    }

    if state.interactive_move.is_some() || state.interactive_resize.is_some() {
        state.update_interactive_grab(pos);
        return;
    }

    state.update_hover_feedback(pos);

    let under = state.surface_under(pos);
    let serial = SERIAL_COUNTER.next_serial();
    if let Some(ptr) = state.pointer() {
        ptr.motion(
            state,
            under,
            &MotionEvent {
                location: pos,
                serial,
                time,
            },
        );
        ptr.frame(state);
    }
}

fn handle_pointer_button(
    state: &mut GefachState,
    button_code: u32,
    btn_state: ButtonState,
    time: u32,
) {
    let serial = SERIAL_COUNTER.next_serial();
    let pos = state.cursor_pos;
    let mods =
        state.keyboard().map(|kb| Modifiers::from_smithay(kb.modifier_state())).unwrap_or_default();
    let mouse_btn = MouseButton::from_evdev(button_code);

    // Handle active menu popup clicks first
    if btn_state == ButtonState::Pressed {
        if let Some(menu) = state.open_menu.take() {
            if let Some(item_idx) = menu.hit_test(pos) {
                match menu.items[item_idx].clone() {
                    MenuItem::Action {
                        actions,
                        ..
                    } => {
                        for a in actions {
                            state.execute_action(&a, menu.target_view_id);
                        }
                    }
                    MenuItem::Submenu {
                        id,
                        ..
                    } => {
                        state.open_menu_by_id(&id, true, menu.target_view_id);
                    }
                    MenuItem::Separator {
                        ..
                    } => {
                        state.open_menu = Some(menu);
                    }
                }
            }
            let _ = menu.dirty;
            return;
        }
    }

    if btn_state == ButtonState::Released {
        // Finish interactive move/resize grab
        if state.interactive_move.is_some() || state.interactive_resize.is_some() {
            state.finish_interactive_grab();
            state.pending_press = None;
            return;
        }

        if state.has_top_layer_under(pos) {
            state.pending_press = None;
            if let Some(ptr) = state.pointer() {
                ptr.button(
                    state,
                    &ButtonEvent {
                        button: button_code,
                        state: btn_state,
                        serial,
                        time,
                    },
                );
                ptr.frame(state);
            }
            return;
        }

        // Fire Release / Click / DoubleClick mousebinds
        if let Some(press) = state.pending_press.take() {
            if !press.drag_started {
                let release_actions = find_matching_mousebinds(
                    state,
                    press.context,
                    press.modifiers,
                    press.button,
                    MouseAction::Release,
                );
                for a in release_actions {
                    state.execute_action(&a, press.view_id);
                }

                // Double-click detection
                let now = Instant::now();
                let mut is_double = false;
                if let Some((lb, lctx, ltime, lpos)) = state.last_click {
                    let dt = now.duration_since(ltime).as_millis() as u64;
                    let dist2 = (pos.x - lpos.x).powi(2) + (pos.y - lpos.y).powi(2);
                    if lb == press.button
                        && lctx == press.context
                        && dt <= state.rc.doubleclick_time_ms
                        && dist2 <= 25.0
                    {
                        is_double = true;
                    }
                }

                if is_double {
                    let dbl = find_matching_mousebinds(
                        state,
                        press.context,
                        press.modifiers,
                        press.button,
                        MouseAction::DoubleClick,
                    );
                    if !dbl.is_empty() {
                        state.last_click = None;
                        for a in dbl {
                            state.execute_action(&a, press.view_id);
                        }
                    } else {
                        let clicks = find_matching_mousebinds(
                            state,
                            press.context,
                            press.modifiers,
                            press.button,
                            MouseAction::Click,
                        );
                        for a in clicks {
                            state.execute_action(&a, press.view_id);
                        }
                    }
                } else {
                    state.last_click = Some((press.button, press.context, now, pos));
                    let clicks = find_matching_mousebinds(
                        state,
                        press.context,
                        press.modifiers,
                        press.button,
                        MouseAction::Click,
                    );
                    for a in clicks {
                        state.execute_action(&a, press.view_id);
                    }
                }
            }
        }

        if let Some(ptr) = state.pointer() {
            ptr.button(
                state,
                &ButtonEvent {
                    button: button_code,
                    state: btn_state,
                    serial,
                    time,
                },
            );
            ptr.frame(state);
        }
        return;
    }

    // Forward clicks on Overlay/Top layer-shell surfaces (e.g. Waybar, gefnag) directly.
    if state.has_top_layer_under(pos) {
        if let Some(ptr) = state.pointer() {
            ptr.button(
                state,
                &ButtonEvent {
                    button: button_code,
                    state: btn_state,
                    serial,
                    time,
                },
            );
            ptr.frame(state);
        }
        return;
    }

    // ButtonState::Pressed
    let (target_view_id, context, is_client) = if let Some((vid, part)) = state.view_under(pos) {
        (Some(vid), part.to_mouse_context(), part == SsdPart::Client)
    } else {
        (None, MouseContext::Root, false)
    };

    if let Some(btn) = mouse_btn {
        // Immediate Press mousebinds (focus, raise, etc.)
        let press_actions = find_matching_mousebinds(state, context, mods, btn, MouseAction::Press);
        for a in &press_actions {
            state.execute_action(a, target_view_id);
        }

        // Start immediate resize on border left-click or Super/Alt+Right drag
        if let Some(vid) = target_view_id {
            if let Some((_, SsdPart::Border(edge))) = state.view_under(pos) {
                if btn == MouseButton::Left && mods.normalized().is_empty() {
                    state.start_resize(vid, edge);
                    return;
                }
            }
        }

        state.pending_press = Some(PendingButtonPress {
            button: btn,
            modifiers: mods,
            context,
            view_id: target_view_id,
            press_pos: pos,
            press_time: Instant::now(),
            drag_started: false,
        });

        // If modified Frame drag (e.g. Super/Alt + click on client), do not forward to client.
        if is_client && mods.normalized().contains(Modifiers::SUPER) {
            return;
        }
        if is_client && mods.normalized().contains(Modifiers::ALT) {
            return;
        }
    }

    if is_client || target_view_id.is_none() {
        if let Some(ptr) = state.pointer() {
            ptr.button(
                state,
                &ButtonEvent {
                    button: button_code,
                    state: btn_state,
                    serial,
                    time,
                },
            );
            ptr.frame(state);
        }
    }
}

fn handle_pointer_axis<I: InputBackend>(state: &mut GefachState, event: I::PointerAxisEvent) {
    let source = event.source();
    let horizontal = event
        .amount(Axis::Horizontal)
        .unwrap_or_else(|| event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.0);
    let vertical = event
        .amount(Axis::Vertical)
        .unwrap_or_else(|| event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.0);

    // Check scroll mousebinds on Titlebar or Root
    let mods =
        state.keyboard().map(|kb| Modifiers::from_smithay(kb.modifier_state())).unwrap_or_default();
    let (target_vid, ctx) = if let Some((vid, part)) = state.view_under(state.cursor_pos) {
        (Some(vid), part.to_mouse_context())
    } else {
        (None, MouseContext::Root)
    };
    if ctx != MouseContext::Client && vertical.abs() > 0.1 {
        let btn = if vertical < 0.0 {
            MouseButton::ScrollUp
        } else {
            MouseButton::ScrollDown
        };
        let actions = find_matching_mousebinds(state, ctx, mods, btn, MouseAction::Scroll);
        if !actions.is_empty() {
            for a in actions {
                state.execute_action(&a, target_vid);
            }
            return;
        }
    }

    let mut frame = AxisFrame::new(event.time_msec()).source(source);
    if horizontal != 0.0 {
        frame = frame.value(Axis::Horizontal, horizontal);
        if let Some(d) = event.amount_v120(Axis::Horizontal) {
            frame = frame.v120(Axis::Horizontal, d as i32);
        }
    }
    if vertical != 0.0 {
        frame = frame.value(Axis::Vertical, vertical);
        if let Some(d) = event.amount_v120(Axis::Vertical) {
            frame = frame.v120(Axis::Vertical, d as i32);
        }
    }
    if source == AxisSource::Finger {
        if event.amount(Axis::Horizontal) == Some(0.0) {
            frame = frame.stop(Axis::Horizontal);
        }
        if event.amount(Axis::Vertical) == Some(0.0) {
            frame = frame.stop(Axis::Vertical);
        }
    }

    if let Some(ptr) = state.pointer() {
        ptr.axis(state, frame);
        ptr.frame(state);
    }
}

fn find_matching_mousebinds(
    state: &GefachState,
    target_ctx: MouseContext,
    mods: Modifiers,
    button: MouseButton,
    action: MouseAction,
) -> Vec<crate::actions::Action> {
    let norm_mods = mods.normalized();
    // Prefer exact context match before broader matches like Frame / All
    for exact_only in [true, false] {
        for mb in &state.rc.mousebinds {
            if mb.button != button || mb.action != action || mb.modifiers.normalized() != norm_mods
            {
                continue;
            }
            if exact_only {
                if mb.context == target_ctx {
                    return mb.actions.clone();
                }
            } else if mb.context.matches_target(target_ctx) {
                return mb.actions.clone();
            }
        }
    }
    Vec::new()
}
