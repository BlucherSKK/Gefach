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
//! Frame and input-feedback protocols: `wl_fixes`, presentation-time, alpha,
//! tearing, idle inhibit, idle notify, pointer gestures, and color representation.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use wayland_protocols::ext::idle_notify::v1::server::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::{self, ExtIdleNotifierV1},
};
use wayland_protocols::wp::alpha_modifier::v1::server::{
    wp_alpha_modifier_surface_v1::{self, WpAlphaModifierSurfaceV1},
    wp_alpha_modifier_v1::{self, WpAlphaModifierV1},
};
use wayland_protocols::wp::color_representation::v1::server::{
    wp_color_representation_manager_v1::{self, WpColorRepresentationManagerV1},
    wp_color_representation_surface_v1::{self, WpColorRepresentationSurfaceV1},
};
use wayland_protocols::wp::idle_inhibit::zv1::server::{
    zwp_idle_inhibit_manager_v1::{self, ZwpIdleInhibitManagerV1},
    zwp_idle_inhibitor_v1::{self, ZwpIdleInhibitorV1},
};
use wayland_protocols::wp::pointer_gestures::zv1::server::{
    zwp_pointer_gesture_hold_v1::{self, ZwpPointerGestureHoldV1},
    zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1},
    zwp_pointer_gesture_swipe_v1::{self, ZwpPointerGestureSwipeV1},
    zwp_pointer_gestures_v1::{self, ZwpPointerGesturesV1},
};
use wayland_protocols::wp::presentation_time::server::{
    wp_presentation::{self, WpPresentation},
    wp_presentation_feedback::{self, Kind as PresentKind, WpPresentationFeedback},
};
use wayland_protocols::wp::tearing_control::v1::server::{
    wp_tearing_control_manager_v1::{self, WpTearingControlManagerV1},
    wp_tearing_control_v1::{self, PresentationHint, WpTearingControlV1},
};
use wayland_server::protocol::wl_fixes::{self, WlFixes};
use wayland_server::protocol::wl_registry::WlRegistry;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::state::{GefachState, client_is_sandboxed};
use crate::types::next_serial;
use crate::wayland::compositor::SurfaceData;

const CLOCK_MONOTONIC: u32 = 1;

struct PendingFeedback {
    feedback: WpPresentationFeedback,
    surface: WlSurface,
}

struct IdleNote {
    notification: ExtIdleNotificationV1,
    timeout: Duration,
    idle: bool,
    /// `get_input_idle_notification` ignores inhibitors.
    input_only: bool,
}

struct Inhibitor {
    inhibitor: ZwpIdleInhibitorV1,
    surface: WlSurface,
}

pub struct FrameState {
    pending: Vec<PendingFeedback>,
    notes: Vec<IdleNote>,
    inhibitors: Vec<Inhibitor>,
    pub last_activity: Instant,
    swipes: Vec<ZwpPointerGestureSwipeV1>,
    pinches: Vec<ZwpPointerGesturePinchV1>,
    holds: Vec<ZwpPointerGestureHoldV1>,
}

impl FrameState {
    pub fn new(display: &DisplayHandle) -> Self {
        let _ = display.create_global::<GefachState, WlFixes, ()>(1, ());
        let _ = display.create_global::<GefachState, WpPresentation, ()>(1, ());
        let _ = display.create_global::<GefachState, WpAlphaModifierV1, ()>(1, ());
        let _ = display.create_global::<GefachState, WpTearingControlManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ZwpIdleInhibitManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ExtIdleNotifierV1, ()>(2, ());
        let _ = display.create_global::<GefachState, ZwpPointerGesturesV1, ()>(3, ());
        let _ = display.create_global::<GefachState, WpColorRepresentationManagerV1, ()>(1, ());
        Self {
            pending: Vec::new(),
            notes: Vec::new(),
            inhibitors: Vec::new(),
            last_activity: Instant::now(),
            swipes: Vec::new(),
            pinches: Vec::new(),
            holds: Vec::new(),
        }
    }
}

fn surface_has_buffer(surface: &WlSurface) -> bool {
    SurfaceData::of(surface).is_some_and(|sd| {
        let st = sd.inner.lock().unwrap();
        st.buffer.is_some() || (st.buffer_px.0 > 0 && st.buffer_px.1 > 0)
    })
}

fn inhibitor_blocks(state: &GefachState, surface: &WlSurface) -> bool {
    if !surface.is_alive() || !surface_has_buffer(surface) {
        return false;
    }
    if let Some(idx) = state.view_index_by_surface(surface) {
        let view = &state.views[idx];
        return !view.minimized && view.is_visible_on_workspace(state.workspaces.current);
    }
    true
}

/// User input arrived. Idle notifications that were idle send `resumed`.
pub fn note_activity(state: &mut GefachState) {
    state.labwc.frames.last_activity = Instant::now();
    state.cursor_last_activity = Instant::now();
    for note in &mut state.labwc.frames.notes {
        if note.idle && note.notification.is_alive() {
            note.notification.resumed();
            note.idle = false;
        }
    }
    state.labwc.frames.notes.retain(|n| n.notification.is_alive());
}

/// Soonest idle notification that has not fired yet. `None` when nothing is waiting.
pub fn next_idle_wait(state: &GefachState) -> Option<Duration> {
    let elapsed = state.labwc.frames.last_activity.elapsed();
    let mut wait = None;
    for note in &state.labwc.frames.notes {
        if !note.notification.is_alive() || note.idle {
            continue;
        }
        let rem = note.timeout.saturating_sub(elapsed);
        wait = Some(wait.map_or(rem, |cur: Duration| cur.min(rem)));
    }
    wait
}

/// Sends `idled` when a notification's timeout elapses.
pub fn idle_tick(state: &mut GefachState) {
    let inhibited = state
        .labwc
        .frames
        .inhibitors
        .iter()
        .any(|inh| inh.inhibitor.is_alive() && inhibitor_blocks(state, &inh.surface));
    state.labwc.frames.inhibitors.retain(|inh| inh.inhibitor.is_alive());
    let elapsed = state.labwc.frames.last_activity.elapsed();
    for note in &mut state.labwc.frames.notes {
        if !note.notification.is_alive() || note.idle {
            continue;
        }
        if elapsed >= note.timeout && (note.input_only || !inhibited) {
            note.notification.idled();
            note.idle = true;
        }
    }
    state.labwc.frames.notes.retain(|n| n.notification.is_alive());
}

/// Finish presentation feedback for surfaces that were painted this frame.
pub fn present_frame(
    state: &mut GefachState,
    shown: &[WlSurface],
    refresh_ns: u32,
    output_name: &str,
) {
    let pending = std::mem::take(&mut state.labwc.frames.pending);
    let mut keep = Vec::new();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let sec = now.as_secs();
    let nsec = now.subsec_nanos();
    let output = state.outputs.iter().find(|o| o.name == output_name).map(|o| o.output.clone());
    for fb in pending {
        if !fb.feedback.is_alive() || !fb.surface.is_alive() {
            continue;
        }
        let shown_here = shown.iter().any(|s| s == &fb.surface);
        if !shown_here {
            if surface_has_buffer(&fb.surface) {
                keep.push(fb);
            } else {
                fb.feedback.discarded();
            }
            continue;
        }
        if let (Some(out), Some(client)) = (output.as_ref(), fb.feedback.client()) {
            if let Some(wl) = out.resource_for_client(&client) {
                fb.feedback.sync_output(&wl);
            }
        }
        fb.feedback.presented(
            (sec >> 32) as u32,
            sec as u32,
            nsec,
            refresh_ns,
            0,
            0,
            PresentKind::Vsync,
        );
    }
    state.labwc.frames.pending = keep;
    crate::protocols::drm_ext::signal_releases(state);
}

pub fn output_wants_tearing(state: &GefachState, output_name: &str) -> bool {
    let Some(out) = state.outputs.iter().find(|o| o.name == output_name) else {
        return false;
    };
    let geo = out.logical_geometry();
    state.views.iter().any(|v| {
        if !v.fullscreen || v.minimized {
            return false;
        }
        let rect = v.client_geometry();
        let overlaps = rect.loc.x < geo.loc.x + geo.size.w
            && rect.loc.x + rect.size.w > geo.loc.x
            && rect.loc.y < geo.loc.y + geo.size.h
            && rect.loc.y + rect.size.h > geo.loc.y;
        overlaps
            && v.toplevel.try_wl_surface().is_some_and(|s| {
                SurfaceData::of(&s).is_some_and(|sd| sd.inner.lock().unwrap().tearing_async)
            })
    })
}

fn gesture_surface(state: &GefachState) -> Option<WlSurface> {
    state.seat.pointer.focused_surface().cloned()
}

pub fn gesture_swipe(
    state: &mut GefachState,
    phase: GesturePhase,
    fingers: u32,
    time: u32,
    dx: f64,
    dy: f64,
) {
    let Some(surface) = gesture_surface(state) else {
        return;
    };
    let Some(client) = surface.client() else {
        return;
    };
    let serial = next_serial();
    state.labwc.frames.swipes.retain(Resource::is_alive);
    for g in &state.labwc.frames.swipes {
        if g.client().as_ref() != Some(&client) {
            continue;
        }
        match phase {
            GesturePhase::Begin => g.begin(serial, time, &surface, fingers),
            GesturePhase::Update => g.update(time, dx, dy),
            GesturePhase::End {
                cancelled,
            } => g.end(serial, time, i32::from(cancelled)),
        }
    }
}

pub fn gesture_pinch(
    state: &mut GefachState,
    phase: GesturePhase,
    fingers: u32,
    time: u32,
    dx: f64,
    dy: f64,
    scale: f64,
    rotation: f64,
) {
    let Some(surface) = gesture_surface(state) else {
        return;
    };
    let Some(client) = surface.client() else {
        return;
    };
    let serial = next_serial();
    state.labwc.frames.pinches.retain(Resource::is_alive);
    for g in &state.labwc.frames.pinches {
        if g.client().as_ref() != Some(&client) {
            continue;
        }
        match phase {
            GesturePhase::Begin => g.begin(serial, time, &surface, fingers),
            GesturePhase::Update => g.update(time, dx, dy, scale, rotation),
            GesturePhase::End {
                cancelled,
            } => g.end(serial, time, i32::from(cancelled)),
        }
    }
}

pub fn gesture_hold(
    state: &mut GefachState,
    begin: bool,
    fingers: u32,
    time: u32,
    cancelled: bool,
) {
    let Some(surface) = gesture_surface(state) else {
        return;
    };
    let Some(client) = surface.client() else {
        return;
    };
    let serial = next_serial();
    state.labwc.frames.holds.retain(Resource::is_alive);
    for g in &state.labwc.frames.holds {
        if g.client().as_ref() != Some(&client) {
            continue;
        }
        if begin {
            g.begin(serial, time, &surface, fingers);
        } else {
            g.end(serial, time, i32::from(cancelled));
        }
    }
}

#[derive(Clone, Copy)]
pub enum GesturePhase {
    Begin,
    Update,
    End {
        cancelled: bool,
    },
}

fn set_alpha(surface: &WlSurface, factor: u32) {
    if let Some(sd) = SurfaceData::of(surface) {
        sd.inner.lock().unwrap().pending.alpha_multiplier = Some(factor);
    }
}

impl GlobalDispatch<WlFixes, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlFixes>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlFixes, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlFixes,
        request: wl_fixes::Request,
        _: &(),
        dhandle: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_fixes::Request::Destroy => {}
            wl_fixes::Request::DestroyRegistry {
                registry,
            } => {
                let _ = dhandle.backend_handle().destroy_object::<GefachState>(&registry.id());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlRegistry,
        _: <WlRegistry as Resource>::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<WpPresentation, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpPresentation>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let pres = data_init.init(resource, ());
        pres.clock_id(CLOCK_MONOTONIC);
    }
}

impl Dispatch<WpPresentation, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpPresentation,
        request: wp_presentation::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_presentation::Request::Destroy => {}
            wp_presentation::Request::Feedback {
                surface,
                callback,
            } => {
                let feedback = data_init.init(callback, ());
                state.labwc.frames.pending.push(PendingFeedback {
                    feedback,
                    surface,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<WpPresentationFeedback, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpPresentationFeedback,
        _: wp_presentation_feedback::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<WpAlphaModifierV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpAlphaModifierV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpAlphaModifierV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpAlphaModifierV1,
        request: wp_alpha_modifier_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_alpha_modifier_v1::Request::Destroy => {}
            wp_alpha_modifier_v1::Request::GetSurface {
                id,
                surface,
            } => {
                data_init.init(id, surface);
                let _ = resource;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpAlphaModifierSurfaceV1, WlSurface> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpAlphaModifierSurfaceV1,
        request: wp_alpha_modifier_surface_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_alpha_modifier_surface_v1::Request::Destroy => set_alpha(surface, u32::MAX),
            wp_alpha_modifier_surface_v1::Request::SetMultiplier {
                factor,
            } => {
                if !surface.is_alive() {
                    resource.post_error(
                        wp_alpha_modifier_surface_v1::Error::NoSurface,
                        "wl_surface destroyed",
                    );
                    return;
                }
                set_alpha(surface, factor);
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<WpTearingControlManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpTearingControlManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpTearingControlManagerV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpTearingControlManagerV1,
        request: wp_tearing_control_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_tearing_control_manager_v1::Request::Destroy => {}
            wp_tearing_control_manager_v1::Request::GetTearingControl {
                id,
                surface,
            } => {
                data_init.init(id, surface);
                let _ = resource;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpTearingControlV1, WlSurface> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpTearingControlV1,
        request: wp_tearing_control_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let wp_tearing_control_v1::Request::SetPresentationHint {
            hint,
        } = request
        {
            let async_hint = matches!(hint, WEnum::Value(PresentationHint::Async));
            if let Some(sd) = SurfaceData::of(surface) {
                sd.inner.lock().unwrap().pending.tearing_async = Some(async_hint);
            }
        }
    }
}

impl GlobalDispatch<ZwpIdleInhibitManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpIdleInhibitManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpIdleInhibitManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpIdleInhibitManagerV1,
        request: zwp_idle_inhibit_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_idle_inhibit_manager_v1::Request::Destroy => {}
            zwp_idle_inhibit_manager_v1::Request::CreateInhibitor {
                id,
                surface,
            } => {
                let inhibitor = data_init.init(id, ());
                state.labwc.frames.inhibitors.push(Inhibitor {
                    inhibitor,
                    surface,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpIdleInhibitorV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpIdleInhibitorV1,
        request: zwp_idle_inhibitor_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_idle_inhibitor_v1::Request::Destroy = request {
            state.labwc.frames.inhibitors.retain(|i| i.inhibitor != *resource);
        }
    }
}

impl GlobalDispatch<ExtIdleNotifierV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtIdleNotifierV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        !client_is_sandboxed(&client)
    }
}

impl Dispatch<ExtIdleNotifierV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ExtIdleNotifierV1,
        request: ext_idle_notifier_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (id, timeout, input_only) = match request {
            ext_idle_notifier_v1::Request::Destroy => return,
            ext_idle_notifier_v1::Request::GetIdleNotification {
                id,
                timeout,
                ..
            } => (id, timeout, false),
            ext_idle_notifier_v1::Request::GetInputIdleNotification {
                id,
                timeout,
                ..
            } => (id, timeout, true),
            _ => return,
        };
        let notification = data_init.init(id, ());
        state.labwc.frames.notes.push(IdleNote {
            notification,
            timeout: Duration::from_millis(u64::from(timeout)),
            idle: false,
            input_only,
        });
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ExtIdleNotificationV1,
        request: ext_idle_notification_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let ext_idle_notification_v1::Request::Destroy = request {
            state.labwc.frames.notes.retain(|n| n.notification != *resource);
        }
    }
}

impl GlobalDispatch<ZwpPointerGesturesV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpPointerGesturesV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpPointerGesturesV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpPointerGesturesV1,
        request: zwp_pointer_gestures_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_pointer_gestures_v1::Request::GetSwipeGesture {
                id,
                ..
            } => {
                let g = data_init.init(id, ());
                state.labwc.frames.swipes.push(g);
            }
            zwp_pointer_gestures_v1::Request::GetPinchGesture {
                id,
                ..
            } => {
                let g = data_init.init(id, ());
                state.labwc.frames.pinches.push(g);
            }
            zwp_pointer_gestures_v1::Request::GetHoldGesture {
                id,
                ..
            } => {
                let g = data_init.init(id, ());
                state.labwc.frames.holds.push(g);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpPointerGestureSwipeV1,
        request: zwp_pointer_gesture_swipe_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_pointer_gesture_swipe_v1::Request::Destroy = request {
            state.labwc.frames.swipes.retain(|g| g != resource);
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpPointerGesturePinchV1,
        request: zwp_pointer_gesture_pinch_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_pointer_gesture_pinch_v1::Request::Destroy = request {
            state.labwc.frames.pinches.retain(|g| g != resource);
        }
    }
}

impl Dispatch<ZwpPointerGestureHoldV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwpPointerGestureHoldV1,
        request: zwp_pointer_gesture_hold_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwp_pointer_gesture_hold_v1::Request::Destroy = request {
            state.labwc.frames.holds.retain(|g| g != resource);
        }
    }
}

impl GlobalDispatch<WpColorRepresentationManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpColorRepresentationManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_color_representation_surface_v1::{AlphaMode, Coefficients, Range};
        let mgr = data_init.init(resource, ());
        mgr.supported_alpha_mode(AlphaMode::PremultipliedElectrical);
        mgr.supported_coefficients_and_ranges(Coefficients::Identity, Range::Full);
        mgr.done();
    }
}

impl Dispatch<WpColorRepresentationManagerV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpColorRepresentationManagerV1,
        request: wp_color_representation_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wp_color_representation_manager_v1::Request::Destroy => {}
            wp_color_representation_manager_v1::Request::GetSurface {
                id,
                surface,
            } => {
                data_init.init(id, surface);
                let _ = resource;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorRepresentationSurfaceV1, WlSurface> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &WpColorRepresentationSurfaceV1,
        request: wp_color_representation_surface_v1::Request,
        _: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use wp_color_representation_surface_v1::{AlphaMode, Coefficients, Error, Range};
        match request {
            wp_color_representation_surface_v1::Request::Destroy => {}
            wp_color_representation_surface_v1::Request::SetAlphaMode {
                alpha_mode,
            } => {
                let ok = matches!(alpha_mode, WEnum::Value(AlphaMode::PremultipliedElectrical));
                if !ok {
                    resource.post_error(Error::AlphaMode, "only premultiplied electrical alpha");
                }
            }
            wp_color_representation_surface_v1::Request::SetCoefficientsAndRange {
                coefficients,
                range,
            } => {
                let coeffs_ok = matches!(coefficients, WEnum::Value(Coefficients::Identity));
                let range_ok = matches!(range, WEnum::Value(Range::Full));
                if !coeffs_ok || !range_ok {
                    resource.post_error(Error::Coefficients, "only identity full-range RGB");
                }
            }
            _ => {}
        }
    }
}
