// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Property tests for modifier state and multi-monitor geometry.

use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use wayland_client::protocol::{wl_compositor, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::Layer;
use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_surface_v1::{
    Anchor, KeyboardInteractivity,
};
use wayland_server::Display;
use wayland_server::protocol::wl_surface::WlSurface;

use gefach::config::keybind::Modifiers;
use gefach::config::rcxml::{PlacementPolicy, RcXml};
use gefach::fuzz_hooks::pump_client_wire;
use gefach::input::{InputEvent, KeyState, handle_input_event};
use gefach::output::{OutputModeInfo, OutputState};
use gefach::state::{GefachClientState, GefachState};
use gefach::types::{Logical, Point, Subpixel, Transform};
use gefach::view::placement::place_window;
use gefach::view::ssd::SsdMetrics;
use gefach::wayland::layer_shell::{LayerSurfaceHandle, LayerSurfaceInner};
use wayland_server::Resource;

const KEYS: [u32; 8] = [
    56,  // Alt_L
    100, // Alt_R
    42,  // Shift_L
    54,  // Shift_R
    125, // Super_L
    15,  // Tab
    19,  // r
    1,   // Escape
];

#[derive(Clone, Copy, Debug)]
enum Step {
    Down(usize),
    Up(usize),
    Repeat(usize),
    Reconfigure,
    VtResume,
}

fn step_strategy() -> impl Strategy<Value = Step> {
    prop_oneof![
        6 => (0..KEYS.len()).prop_map(Step::Down),
        6 => (0..KEYS.len()).prop_map(Step::Up),
        2 => (0..KEYS.len()).prop_map(Step::Repeat),
        1 => Just(Step::Reconfigure),
        1 => Just(Step::VtResume),
    ]
}

fn fresh_state(display: &Display<GefachState>, dir: &std::path::Path) -> GefachState {
    GefachState::new(display.handle(), "proptest".into(), None, Some(dir.to_path_buf()), false)
}

fn reconfigure_keymap(state: &mut GefachState) {
    let next = if state.seat.keyboard.layout_name() == "us" {
        "us,ru"
    } else {
        "us"
    };
    if state.seat.keyboard.reload_keymap(next) {
        state.seat.keyboard.replay_held_modifiers(&state.keys_down);
    }
    state.mod_chord_peak = Modifiers::empty();
    state.mod_chord_dirty = false;
}

fn vt_resume(state: &mut GefachState) {
    state.mod_chord_peak = Modifiers::empty();
    state.mod_chord_dirty = false;
}

fn assert_released(state: &GefachState) -> Result<(), TestCaseError> {
    if !state.keys_down.is_empty() {
        return Ok(());
    }
    prop_assert_eq!(state.seat.keyboard.depressed_mods(), 0);
    prop_assert!(state.consumed_keys.is_empty());
    prop_assert!(state.mod_chord_peak.is_empty());
    Ok(())
}

fn press(state: &mut GefachState, keycode: u32, time: u32) {
    handle_input_event(
        state,
        InputEvent::Keyboard {
            keycode,
            state: KeyState::Pressed,
            time_msec: time,
        },
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn no_stuck_modifiers_invariant(steps in prop::collection::vec(step_strategy(), 1..=200)) {
        let tmp = tempfile::tempdir().unwrap();
        let display = Display::<GefachState>::new().unwrap();
        let mut state = fresh_state(&display, tmp.path());
        let mut time = 1u32;
        for step in steps {
            match step {
                Step::Down(i) | Step::Repeat(i) => press(&mut state, KEYS[i], time),
                Step::Up(i) => handle_input_event(
                    &mut state,
                    InputEvent::Keyboard {
                        keycode: KEYS[i],
                        state: KeyState::Released,
                        time_msec: time,
                    },
                ),
                Step::Reconfigure => reconfigure_keymap(&mut state),
                Step::VtResume => vt_resume(&mut state),
            }
            time = time.wrapping_add(1);
            assert_released(&state)?;
        }
        let held: Vec<u32> = state.keys_down.iter().copied().collect();
        for keycode in held {
            handle_input_event(
                &mut state,
                InputEvent::Keyboard {
                    keycode,
                    state: KeyState::Released,
                    time_msec: time,
                },
            );
            time = time.wrapping_add(1);
            assert_released(&state)?;
        }
        prop_assert!(state.keys_down.is_empty());
    }
}

fn scales() -> impl Strategy<Value = f64> {
    prop::sample::select(vec![1.0, 1.25, 1.5, 2.0])
}

fn monitor_strategy() -> impl Strategy<Value = (i32, i32, f64, usize, i32)> {
    (320i32..3840, 240i32..2160, scales(), 0..4usize, -40i32..240)
}

fn panel_strategy() -> impl Strategy<Value = (u8, i32, u32, u32)> {
    (0u8..16, prop::sample::select(vec![-1, 0, 32, 10000]), 0u32..800, 0u32..400)
}

fn transform_of(index: usize) -> Transform {
    match index % 4 {
        0 => Transform::Normal,
        1 => Transform::_90,
        2 => Transform::_180,
        _ => Transform::_270,
    }
}

fn anchor_of(bits: u8) -> Anchor {
    let mut anchor = Anchor::empty();
    if bits & 1 != 0 {
        anchor |= Anchor::Top;
    }
    if bits & 2 != 0 {
        anchor |= Anchor::Bottom;
    }
    if bits & 4 != 0 {
        anchor |= Anchor::Left;
    }
    if bits & 8 != 0 {
        anchor |= Anchor::Right;
    }
    anchor
}

struct Binder {
    compositor: Option<wl_compositor::WlCompositor>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Binder {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == "wl_compositor" && state.compositor.is_none() {
                state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for Binder {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for Binder {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn one_surface(display: &mut Display<GefachState>, state: &mut GefachState) -> WlSurface {
    let (server, client_sock) = UnixStream::pair().unwrap();
    let server_client =
        display.handle().insert_client(server, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<Binder>();
    let qh = eq.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut binder = Binder {
        compositor: None,
    };
    for _ in 0..4 {
        let _ = conn.flush();
        display.dispatch_clients(state).unwrap();
        state.after_dispatch();
        let _ = display.flush_clients();
        eq.dispatch_pending(&mut binder).unwrap();
        if let Some(guard) = eq.prepare_read() {
            let _ = guard.read();
        }
        eq.dispatch_pending(&mut binder).unwrap();
    }
    let qh = eq.handle();
    let proxy = binder.compositor.as_ref().unwrap().create_surface(&qh, ());
    let _ = conn.flush();
    display.dispatch_clients(state).unwrap();
    let object = display
        .handle()
        .backend_handle()
        .object_for_protocol_id(
            server_client.id(),
            WlSurface::interface(),
            proxy.id().protocol_id(),
        )
        .unwrap();
    let surface = WlSurface::from_id(&display.handle(), object).unwrap();
    // The client socket has to stay open or the server drops the surface.
    std::mem::forget(conn);
    surface
}

fn point_inside(state: &GefachState, pt: Point<f64, Logical>) -> bool {
    state.outputs.iter().filter(|out| out.enabled).any(|out| {
        let rect = out.logical_geometry();
        let min_x = rect.loc.x as f64;
        let min_y = rect.loc.y as f64;
        let max_x = (rect.loc.x + rect.size.w - 1).max(rect.loc.x) as f64;
        let max_y = (rect.loc.y + rect.size.h - 1).max(rect.loc.y) as f64;
        pt.x >= min_x && pt.x <= max_x && pt.y >= min_y && pt.y <= max_y
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn monitor_layers_cursor_and_placement_stay_bounded(
        monitors in prop::collection::vec(monitor_strategy(), 1..=5),
        panels in prop::collection::vec(panel_strategy(), 0..=6),
        points in prop::collection::vec((-20000.0f64..20000.0, -20000.0f64..20000.0), 1..=6),
        window in (1i32..6000, 1i32..4000),
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let mut display = Display::<GefachState>::new().unwrap();
        let mut state = fresh_state(&display, tmp.path());
        let surface = one_surface(&mut display, &mut state);
        let mode_of = |w, h| OutputModeInfo {
            width: w,
            height: h,
            refresh_mhz: 60_000,
            preferred: true,
        };
        let mut x = 0i32;
        for (index, (w, h, scale, transform, gap)) in monitors.iter().copied().enumerate() {
            let mode = mode_of(w, h);
            let mut out = OutputState::new(
                &display.handle(),
                format!("P-{index}"),
                "proptest".into(),
                (w, h),
                Subpixel::Unknown,
                vec![mode],
                mode,
                Point::new(x, 0),
                transform_of(transform),
                scale,
                index == 0,
            );
            out.enabled = true;
            let logical = out.logical_geometry();
            x = logical.loc.x.saturating_add(logical.size.w).saturating_add(gap);
            for (bits, zone, pw, ph) in &panels {
                out.layer_map.map_layer(LayerSurfaceHandle {
                    inner: Arc::new(Mutex::new(LayerSurfaceInner {
                        wl_surface: surface.clone(),
                        layer_surface: None,
                        namespace: "panel".into(),
                        layer: Layer::Top,
                        size: (*pw, *ph),
                        anchor: anchor_of(*bits),
                        exclusive_zone: *zone,
                        margin: (0, 0, 0, 0),
                        keyboard_interactivity: KeyboardInteractivity::None,
                        pending_keyboard_interactivity: KeyboardInteractivity::None,
                        initial_configure_sent: false,
                        configured_size: (0, 0),
                    })),
                });
            }
            out.layer_map.arrange(out.logical_geometry().size);
            state.outputs.push(out);
        }
        state.refresh_outputs_and_notify();
        for out in &state.outputs {
            prop_assert!(out.usable_area.size.w >= 1);
            prop_assert!(out.usable_area.size.h >= 1);
        }
        for (px, py) in points {
            let clamped = state.clamp_cursor(Point::from((px, py)));
            prop_assert!(point_inside(&state, clamped), "cursor {:?} left the outputs", clamped);
        }
        let rc = RcXml::default();
        let metrics = SsdMetrics {
            border_width: 8,
            titlebar_height: 28,
            hit_margin: 8,
            corner_range: 16,
        };
        for out in &state.outputs {
            for policy in [
                PlacementPolicy::Center,
                PlacementPolicy::Cursor,
                PlacementPolicy::Cascade,
                PlacementPolicy::Automatic,
            ] {
                let _ = place_window(
                    policy,
                    gefach::types::Size::new(window.0, window.1),
                    metrics,
                    out.usable_area,
                    state.cursor_pos,
                    &[],
                    3,
                    &rc,
                );
            }
        }
    }
}

#[test]
fn wayland_garbage_does_not_panic() {
    pump_client_wire(&[], false);
    pump_client_wire(&[0, 1, 2, 3, 4, 5, 6, 7], false);
    pump_client_wire(&[0xff; 64], true);
    pump_client_wire(b"not a wayland message\0\0\0", true);
}
