// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Protocol state machines that run on a free runner: no DRM, no KVM.

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Display, Resource};

use gefach::output::{OutputModeInfo, OutputState};
use gefach::state::{GefachClientState, GefachState};
use gefach::types::{Point, Rectangle, Size, Subpixel, Transform};
use gefach::wayland::xdg_shell::ToplevelHandle;

fn fresh(name: &str) -> (Display<GefachState>, GefachState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let display: Display<GefachState> = Display::new().unwrap();
    let state = GefachState::new(
        display.handle(),
        name.into(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    (display, state, tmp)
}

fn add_output(
    display: &Display<GefachState>,
    state: &mut GefachState,
    name: &str,
    w: i32,
    h: i32,
    x: i32,
) {
    let mode = OutputModeInfo {
        width: w,
        height: h,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &display.handle(),
        name.into(),
        name.into(),
        (w, h),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(x, 0),
        Transform::Normal,
        1.0,
        state.outputs.is_empty(),
    ));
}

fn shm_fd(bytes: &[u8]) -> OwnedFd {
    let fd = rustix::fs::memfd_create(c"gefach-fsm", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    rustix::fs::ftruncate(&fd, bytes.len() as u64).unwrap();
    let mut file = std::fs::File::from(fd.try_clone().unwrap());
    std::io::Write::write_all(&mut file, bytes).unwrap();
    fd
}

fn server_surface(
    display: &Display<GefachState>,
    server_id: &wayland_server::backend::ClientId,
    proxy: &wl_surface::WlSurface,
) -> WlSurface {
    let object = display
        .handle()
        .backend_handle()
        .object_for_protocol_id(server_id.clone(), WlSurface::interface(), proxy.id().protocol_id())
        .unwrap();
    WlSurface::from_id(&display.handle(), object).unwrap()
}

fn parse_action(xml: &str) -> gefach::actions::Action {
    let wrapped = format!("<root>{xml}</root>");
    let doc = roxmltree::Document::parse(&wrapped).unwrap();
    let node =
        doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "action").unwrap();
    gefach::actions::Action::from_xml(node).unwrap()
}

fn add_named(state: &mut GefachState, app: &str, title: &str) -> u64 {
    let tl = ToplevelHandle::default();
    {
        let mut inner = tl.inner.lock().unwrap();
        inner.app_id = app.into();
        inner.title = title.into();
        inner.geometry = Some(Rectangle::from_size(Size::new(200, 150)));
    }
    let id = state.register_new_view(tl, false);
    let idx = state.view_index_by_id(id).unwrap();
    state.views[idx].location = Point::new(0, 0);
    state.views[idx].placed = true;
    id
}

const QUERY_IF: &str = r#"
<action name="If">
  <query>
    <identifier>firefox</identifier>
    <title>*YouTube*</title>
    <shaded>no</shaded>
    <maximized>yes</maximized>
  </query>
  <then><action name="Iconify"/></then>
  <else><action name="Shade"/></else>
</action>
"#;

#[test]
fn action_if_evaluates_all_predicates_and_falls_back_to_else() {
    let (_display, mut state, _tmp) = fresh("fsm-if");
    let action = parse_action(QUERY_IF);

    let match_id = add_named(&mut state, "firefox", "Live YouTube stream");
    let match_idx = state.view_index_by_id(match_id).unwrap();
    state.views[match_idx].fullscreen = true;
    state.execute_action(&action, Some(match_id));
    {
        let view = &state.views[state.view_index_by_id(match_id).unwrap()];
        assert!(view.minimized, "all four predicates take the then branch");
        assert!(!view.shaded);
    }

    let miss_id = add_named(&mut state, "firefox", "Inbox");
    let miss_idx = state.view_index_by_id(miss_id).unwrap();
    state.views[miss_idx].fullscreen = true;
    state.execute_action(&action, Some(miss_id));
    {
        let view = &state.views[state.view_index_by_id(miss_id).unwrap()];
        assert!(!view.minimized, "a missed title takes else");
        assert!(view.shaded);
    }

    let empty = parse_action(
        r#"<action name="If"><query/><then><action name="Iconify"/></then><else><action name="Shade"/></else></action>"#,
    );
    let any_id = add_named(&mut state, "other", "plain");
    state.execute_action(&empty, Some(any_id));
    {
        let view = &state.views[state.view_index_by_id(any_id).unwrap()];
        assert!(view.minimized, "an empty query matches");
        assert!(!view.shaded);
    }

    let each = parse_action(
        r#"<action name="ForEach"><then>
            <action name="If">
              <query>
                <identifier>firefox</identifier>
                <title>*YouTube*</title>
                <shaded>no</shaded>
                <maximized>yes</maximized>
              </query>
              <then><action name="Iconify"/></then>
            </action>
        </then></action>"#,
    );
    let yes = add_named(&mut state, "firefox", "Night YouTube mix");
    let no = add_named(&mut state, "kate", "notes");
    let yes_idx = state.view_index_by_id(yes).unwrap();
    state.views[yes_idx].fullscreen = true;
    state.execute_action(&each, None);
    assert!(state.views[state.view_index_by_id(yes).unwrap()].minimized);
    assert!(!state.views[state.view_index_by_id(no).unwrap()].minimized);
}

#[test]
fn tearing_control_page_flip_flags_truth_table() {
    use drm::control::PageFlipFlags;
    use wayland_client::protocol::wl_shm::Format;

    use gefach::backend::udev::page_flip_flags;
    use gefach::config::rcxml::TearingMode;
    use gefach::wayland::compositor::SurfaceData;

    let (mut display, mut state, _tmp) = fresh("fsm-tear");
    add_output(&display, &mut state, "DP-2", 64, 48, 0);
    let mut pipe = connect_shell(&mut display, &mut state);
    let qh = pipe.eq.handle();
    let surface = pipe.shell.compositor.as_ref().unwrap().create_surface(&qh, ());
    commit_shell(&mut pipe, &surface, &vec![0u8; 64 * 48 * 4], 64, 48, Format::Xrgb8888);
    pump_shell(&mut display, &mut state, &mut pipe);
    let server = server_surface(&display, &pipe.server_id, &surface);

    let tl = ToplevelHandle::default();
    {
        let mut inner = tl.inner.lock().unwrap();
        inner.wl_surface = Some(server.clone());
        inner.geometry = Some(Rectangle::from_size(Size::new(64, 48)));
    }
    let id = state.register_new_view(tl, false);
    let idx = state.view_index_by_id(id).unwrap();
    state.views[idx].location = Point::new(0, 0);
    state.views[idx].placed = true;
    state.views[idx].fullscreen = true;
    state.views[idx].ssd_enabled = false;

    let async_on =
        |state: &GefachState| page_flip_flags(state, "DP-2").contains(PageFlipFlags::ASYNC);
    assert!(page_flip_flags(&state, "DP-2").contains(PageFlipFlags::EVENT));

    let set_tear = |on: bool| {
        SurfaceData::of(&server).unwrap().inner.lock().unwrap().tearing_async = on;
    };

    state.rc.allow_tearing = TearingMode::Disabled;
    set_tear(true);
    assert!(!async_on(&state), "disabled never flips async");

    for mode in [TearingMode::Enabled, TearingMode::Fullscreen] {
        state.rc.allow_tearing = mode;
        state.views[idx].fullscreen = false;
        set_tear(true);
        assert!(!async_on(&state), "{mode:?} without fullscreen stays vsync");
        state.views[idx].fullscreen = true;
        set_tear(false);
        assert!(!async_on(&state), "{mode:?} without the tearing hint stays vsync");
        set_tear(true);
        assert!(async_on(&state), "{mode:?} tears for a fullscreen hinted surface");
        state.views[idx].minimized = true;
        assert!(!async_on(&state), "{mode:?} ignores a minimized window");
        state.views[idx].minimized = false;
    }

    state.rc.allow_tearing = TearingMode::FullscreenForced;
    set_tear(false);
    state.views[idx].fullscreen = true;
    state.views[idx].minimized = false;
    assert!(async_on(&state), "fullscreen-forced tears without the client hint");
    state.views[idx].minimized = true;
    assert!(!async_on(&state), "fullscreen-forced still skips a minimized window");
    state.views[idx].minimized = false;
    state.views[idx].fullscreen = false;
    assert!(!async_on(&state), "fullscreen-forced does nothing for a floating window");
}

#[test]
fn cursor_motion_dirties_only_intersected_monitors() {
    use gefach::input::{InputEvent, handle_input_event};

    let (display, mut state, _tmp) = fresh("fsm-cursor");
    add_output(&display, &mut state, "DP-2", 2560, 1440, 0);
    add_output(&display, &mut state, "HDMI-A-1", 1920, 1080, 2560);

    state.needs_redraw = u64::MAX;
    state.clear_output_redraw(0);
    assert!(!state.output_needs_redraw(0));
    assert!(
        state.output_needs_redraw(1),
        "clearing one bit of the all-dirty mask leaves the other output"
    );

    let (hx, hy) = {
        let img = state.cursor_manager.get(state.cursor_icon);
        (img.hotspot.x, img.hotspot.y)
    };
    state.needs_redraw = 0;
    state.cursor_pos = Point::new(200.0, 200.0);
    handle_input_event(
        &mut state,
        InputEvent::PointerMotion {
            dx: 1.0,
            dy: 0.0,
            time_msec: 1,
        },
    );
    assert_eq!(state.needs_redraw, 0b01, "a step inside DP-2 dirties only that output");

    let seam_x = 2550.0 + f64::from(hx + 8);
    let seam_y = 40.0 + f64::from(hy + 8);
    let dx = seam_x - state.cursor_pos.x;
    let dy = seam_y - state.cursor_pos.y;
    state.needs_redraw = 0;
    handle_input_event(
        &mut state,
        InputEvent::PointerMotion {
            dx,
            dy,
            time_msec: 2,
        },
    );
    assert_eq!(state.needs_redraw, 0b11, "a sprite across the seam dirties both outputs");
}

#[derive(Default)]
struct Shell {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wayland_client::protocol::wl_seat::WlSeat>,
    idle: Option<wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1>,
    inhibit: Option<
        wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
    >,
    idled: u32,
}

macro_rules! shell_sink {
    ($($iface:ty),* $(,)?) => {$(
        impl Dispatch<$iface, ()> for Shell {
            fn event(
                _: &mut Self,
                _: &$iface,
                _: <$iface as wayland_client::Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

shell_sink!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface,
    wayland_client::protocol::wl_seat::WlSeat,
    wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1,
    wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
    wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
);

impl Dispatch<wl_registry::WlRegistry, ()> for Shell {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" if state.compositor.is_none() => {
                state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
            }
            "wl_shm" if state.shm.is_none() => {
                state.shm = Some(registry.bind(name, version.min(1), qh, ()));
            }
            "wl_seat" if state.seat.is_none() => {
                state.seat = Some(registry.bind(name, version.min(8), qh, ()));
            }
            "ext_idle_notifier_v1" if state.idle.is_none() => {
                state.idle = Some(registry.bind(name, version.min(2), qh, ()));
            }
            "zwp_idle_inhibit_manager_v1" if state.inhibit.is_none() => {
                state.inhibit = Some(registry.bind(name, version.min(1), qh, ()));
            }
            _ => {}
        }
    }
}

impl Dispatch<
    wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::ExtIdleNotificationV1,
    (),
> for Shell
{
    fn event(
        state: &mut Self,
        _: &wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::ExtIdleNotificationV1,
        event: wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::Event;
        if matches!(event, Event::Idled) {
            state.idled += 1;
        }
    }
}

struct Pipe {
    conn: Connection,
    eq: wayland_client::EventQueue<Shell>,
    shell: Shell,
    server_id: wayland_server::backend::ClientId,
}

fn pump_shell(display: &mut Display<GefachState>, state: &mut GefachState, pipe: &mut Pipe) {
    for _ in 0..6 {
        let _ = pipe.conn.flush();
        display.dispatch_clients(state).unwrap();
        state.after_dispatch();
        let _ = display.flush_clients();
        pipe.eq.dispatch_pending(&mut pipe.shell).unwrap();
        if let Some(guard) = pipe.eq.prepare_read() {
            let _ = guard.read();
        }
        pipe.eq.dispatch_pending(&mut pipe.shell).unwrap();
    }
}

fn connect_shell(display: &mut Display<GefachState>, state: &mut GefachState) -> Pipe {
    let (server, client) = UnixStream::pair().unwrap();
    let server_client =
        display.handle().insert_client(server, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let eq = conn.new_event_queue();
    let _registry = conn.display().get_registry(&eq.handle(), ());
    let mut pipe = Pipe {
        conn,
        eq,
        shell: Shell::default(),
        server_id: server_client.id(),
    };
    pump_shell(display, state, &mut pipe);
    pipe
}

fn commit_shell(
    pipe: &mut Pipe,
    surface: &wl_surface::WlSurface,
    pixels: &[u8],
    w: i32,
    h: i32,
    format: wl_shm::Format,
) {
    let qh = pipe.eq.handle();
    let fd = shm_fd(pixels);
    let pool =
        pipe.shell.shm.as_ref().unwrap().create_pool(fd.as_fd(), pixels.len() as i32, &qh, ());
    let buffer = pool.create_buffer(0, w, h, w * 4, format, &qh, ());
    pool.destroy();
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
}

fn age(state: &mut GefachState, ms: u64) {
    state.labwc.frames.last_activity =
        Instant::now().checked_sub(Duration::from_millis(ms)).unwrap();
}

#[test]
fn ext_idle_notify_exact_deadline_and_inhibitor_workspace_scoping() {
    use wayland_client::protocol::wl_shm::Format;

    use gefach::protocols::feedback::{idle_tick, next_idle_wait};

    let (mut display, mut state, _tmp) = fresh("fsm-idle");
    assert!(next_idle_wait(&state).is_none(), "no notification means no wait");

    let mut pipe = connect_shell(&mut display, &mut state);
    let qh = pipe.eq.handle();
    let note = pipe.shell.idle.as_ref().unwrap().get_idle_notification(
        5000,
        pipe.shell.seat.as_ref().unwrap(),
        &qh,
        (),
    );
    pump_shell(&mut display, &mut state, &mut pipe);
    let wait = next_idle_wait(&state).expect("a 5s note is waiting");
    assert!(wait <= Duration::from_millis(5000));
    assert!(
        wait >= Duration::from_millis(4000),
        "the wait is the remaining time until 5s, got {wait:?}"
    );

    age(&mut state, 5000);
    idle_tick(&mut state);
    pump_shell(&mut display, &mut state, &mut pipe);
    assert_eq!(pipe.shell.idled, 1, "the deadline sends idled");
    assert!(next_idle_wait(&state).is_none(), "an idle note is not waited on again");
    note.destroy();
    pump_shell(&mut display, &mut state, &mut pipe);

    let qh = pipe.eq.handle();
    let surface = pipe.shell.compositor.as_ref().unwrap().create_surface(&qh, ());
    commit_shell(&mut pipe, &surface, &vec![0u8; 16 * 16 * 4], 16, 16, Format::Xrgb8888);
    pump_shell(&mut display, &mut state, &mut pipe);
    let server = server_surface(&display, &pipe.server_id, &surface);
    let tl = ToplevelHandle::default();
    tl.inner.lock().unwrap().wl_surface = Some(server.clone());
    let id = state.register_new_view(tl, false);
    let idx = state.view_index_by_id(id).unwrap();
    state.views[idx].placed = true;
    let qh = pipe.eq.handle();
    let _inhibitor = pipe.shell.inhibit.as_ref().unwrap().create_inhibitor(&surface, &qh, ());
    pump_shell(&mut display, &mut state, &mut pipe);

    let arm = |pipe: &mut Pipe, input_only: bool| {
        let qh = pipe.eq.handle();
        let seat = pipe.shell.seat.as_ref().unwrap();
        let note = if input_only {
            pipe.shell.idle.as_ref().unwrap().get_input_idle_notification(1000, seat, &qh, ())
        } else {
            pipe.shell.idle.as_ref().unwrap().get_idle_notification(1000, seat, &qh, ())
        };
        pipe.shell.idled = 0;
        note
    };

    let note = arm(&mut pipe, false);
    pump_shell(&mut display, &mut state, &mut pipe);
    pipe.shell.idled = 0;
    age(&mut state, 1000);
    idle_tick(&mut state);
    pump_shell(&mut display, &mut state, &mut pipe);
    assert_eq!(pipe.shell.idled, 0, "a visible inhibitor blocks an ordinary note");
    note.destroy();

    let note = arm(&mut pipe, true);
    pump_shell(&mut display, &mut state, &mut pipe);
    pipe.shell.idled = 0;
    age(&mut state, 1000);
    idle_tick(&mut state);
    pump_shell(&mut display, &mut state, &mut pipe);
    assert_eq!(pipe.shell.idled, 1, "an input-only note ignores the inhibitor");
    note.destroy();

    state.views[idx].minimized = true;
    let note = arm(&mut pipe, false);
    pump_shell(&mut display, &mut state, &mut pipe);
    pipe.shell.idled = 0;
    age(&mut state, 1000);
    idle_tick(&mut state);
    pump_shell(&mut display, &mut state, &mut pipe);
    assert_eq!(pipe.shell.idled, 1, "a minimized window does not inhibit");
    note.destroy();

    state.views[idx].minimized = false;
    state.views[idx].workspace = state.workspaces.current + 1;
    let _note = arm(&mut pipe, false);
    pump_shell(&mut display, &mut state, &mut pipe);
    pipe.shell.idled = 0;
    age(&mut state, 1000);
    idle_tick(&mut state);
    pump_shell(&mut display, &mut state, &mut pipe);
    assert_eq!(pipe.shell.idled, 1, "an inhibitor on another workspace does not block");
}

#[test]
fn closing_overlay_layer_surface_restores_pointer_enter_without_mouse_move() {
    use wayland_client::WEnum;
    use wayland_client::protocol::{wl_output, wl_pointer, wl_seat};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
        Layer, ZwlrLayerShellV1,
    };
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
        self, Anchor, ZwlrLayerSurfaceV1,
    };

    use gefach::input::{AxisSource, InputEvent, handle_input_event};

    #[derive(Default)]
    struct App {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        xdg: Option<xdg_wm_base::XdgWmBase>,
        layer_shell: Option<ZwlrLayerShellV1>,
        output: Option<wl_output::WlOutput>,
        configured: Option<(i32, i32)>,
        enters: u32,
        axes: u32,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for App {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            else {
                return;
            };
            match interface.as_str() {
                "wl_compositor" if state.compositor.is_none() => {
                    state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "wl_shm" if state.shm.is_none() => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(8), qh, ()));
                }
                "xdg_wm_base" if state.xdg.is_none() => {
                    state.xdg = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "zwlr_layer_shell_v1" if state.layer_shell.is_none() => {
                    state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_output" if state.output.is_none() => {
                    state.output = Some(registry.bind(name, version.min(4), qh, ()));
                }
                _ => {}
            }
        }
    }

    macro_rules! app_sink {
        ($($iface:ty),* $(,)?) => {$(
            impl Dispatch<$iface, ()> for App {
                fn event(
                    _: &mut Self,
                    _: &$iface,
                    _: <$iface as wayland_client::Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )*};
    }
    app_sink!(
        wl_compositor::WlCompositor,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_buffer::WlBuffer,
        wl_surface::WlSurface,
        wl_output::WlOutput,
        ZwlrLayerShellV1,
        xdg_toplevel::XdgToplevel,
    );
    impl Dispatch<wl_seat::WlSeat, ()> for App {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = event
            {
                if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                    state.pointer = Some(seat.get_pointer(qh, ()));
                }
            }
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for App {
        fn event(
            state: &mut Self,
            _: &wl_pointer::WlPointer,
            event: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                wl_pointer::Event::Enter {
                    ..
                } => state.enters += 1,
                wl_pointer::Event::Axis {
                    ..
                } => state.axes += 1,
                _ => {}
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            event: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = event
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for App {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            event: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = event
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<ZwlrLayerSurfaceV1, ()> for App {
        fn event(
            state: &mut Self,
            ls: &ZwlrLayerSurfaceV1,
            event: zwlr_layer_surface_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } = event
            {
                ls.ack_configure(serial);
                state.configured = Some((width as i32, height as i32));
            }
        }
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        eq: &mut wayland_client::EventQueue<App>,
        app: &mut App,
    ) {
        for _ in 0..6 {
            let _ = conn.flush();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            let _ = display.flush_clients();
            eq.dispatch_pending(app).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(app).unwrap();
        }
    }

    let (mut display, mut state, _tmp) = fresh("fsm-layer");
    add_output(&display, &mut state, "DP-2", 800, 600, 0);
    let (server, client) = UnixStream::pair().unwrap();
    display.handle().insert_client(server, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let mut eq = conn.new_event_queue::<App>();
    let _registry = conn.display().get_registry(&eq.handle(), ());
    let mut app = App::default();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);

    let qh = eq.handle();
    let surf = app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xs = app.xdg.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    surf.commit();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    let qh = eq.handle();
    let pixels = vec![0u8; 200 * 150 * 4];
    let fd = shm_fd(&pixels);
    let pool = app.shm.as_ref().unwrap().create_pool(fd.as_fd(), pixels.len() as i32, &qh, ());
    let buf = pool.create_buffer(0, 200, 150, 800, wl_shm::Format::Argb8888, &qh, ());
    pool.destroy();
    surf.attach(Some(&buf), 0, 0);
    surf.commit();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    let id = state.active_view_id.expect("mapped window");
    let idx = state.view_index_by_id(id).unwrap();
    state.views[idx].location = Point::new(400, 400);
    state.views[idx].placed = true;
    state.cursor_pos = Point::new(500.0, 500.0);
    state.sync_pointer_focus();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    assert!(app.enters >= 1, "the window under the cursor gets enter");
    let enters_on_window = app.enters;

    let qh = eq.handle();
    let layer_surf = app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let layer = app.layer_shell.as_ref().unwrap().get_layer_surface(
        &layer_surf,
        Some(app.output.as_ref().unwrap()),
        Layer::Overlay,
        "overlay".into(),
        &qh,
        (),
    );
    layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
    layer.set_exclusive_zone(-1);
    layer.set_size(0, 0);
    layer_surf.commit();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    let (lw, lh) = app.configured.expect("overlay configure");
    let (lw, lh) = (lw.max(1), lh.max(1));
    let qh = eq.handle();
    let layer_px = vec![0u8; (lw * lh * 4) as usize];
    let fd = shm_fd(&layer_px);
    let pool = app.shm.as_ref().unwrap().create_pool(fd.as_fd(), layer_px.len() as i32, &qh, ());
    let lbuf = pool.create_buffer(0, lw, lh, lw * 4, wl_shm::Format::Argb8888, &qh, ());
    pool.destroy();
    layer_surf.attach(Some(&lbuf), 0, 0);
    layer_surf.commit();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    state.sync_pointer_focus();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    let enters_while_covered = app.enters;

    layer.destroy();
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    assert!(
        app.enters > enters_while_covered,
        "destroying the overlay enters the window again without moving the pointer"
    );
    assert!(app.enters > enters_on_window);

    app.axes = 0;
    handle_input_event(
        &mut state,
        InputEvent::PointerAxis {
            horizontal: 0.0,
            vertical: 10.0,
            horizontal_v120: None,
            vertical_v120: Some(120),
            source: AxisSource::Wheel,
            time_msec: 5,
        },
    );
    pump(&mut display, &mut state, &conn, &mut eq, &mut app);
    assert_eq!(app.axes, 1, "the wheel follows the restored window");
}

#[test]
fn ext_session_lock_v1_security_invariants() {
    use wayland_client::WEnum;
    use wayland_client::protocol::{wl_keyboard, wl_output, wl_seat};
    use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
    use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_surface_v1::ExtSessionLockSurfaceV1;
    use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_v1::ExtSessionLockV1;
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

    use gefach::input::{InputEvent, KeyState, handle_input_event};

    const KEY_X: u32 = 45;
    const KEY_C: u32 = 46;
    const KEY_M: u32 = 50;
    const KEY_D: u32 = 32;
    const KEY_LEFTCTRL: u32 = 29;

    #[derive(Default)]
    struct Desk {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        seat: Option<wl_seat::WlSeat>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        xdg: Option<xdg_wm_base::XdgWmBase>,
        keys: u32,
    }
    #[derive(Default)]
    struct Locker {
        compositor: Option<wl_compositor::WlCompositor>,
        seat: Option<wl_seat::WlSeat>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        output: Option<wl_output::WlOutput>,
        locks: Option<ExtSessionLockManagerV1>,
        keys: u32,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Desk {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            else {
                return;
            };
            match interface.as_str() {
                "wl_compositor" if state.compositor.is_none() => {
                    state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "wl_shm" if state.shm.is_none() => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(8), qh, ()));
                }
                "xdg_wm_base" if state.xdg.is_none() => {
                    state.xdg = Some(registry.bind(name, version.min(5), qh, ()));
                }
                _ => {}
            }
        }
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for Locker {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            else {
                return;
            };
            match interface.as_str() {
                "wl_compositor" if state.compositor.is_none() => {
                    state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(8), qh, ()));
                }
                "wl_output" if state.output.is_none() => {
                    state.output = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "ext_session_lock_manager_v1" if state.locks.is_none() => {
                    state.locks = Some(registry.bind(name, version.min(1), qh, ()));
                }
                _ => {}
            }
        }
    }

    macro_rules! both_sink {
        ($ty:ty, $($iface:ty),* $(,)?) => {$(
            impl Dispatch<$iface, ()> for $ty {
                fn event(
                    _: &mut Self,
                    _: &$iface,
                    _: <$iface as wayland_client::Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )*};
    }
    both_sink!(
        Desk,
        wl_compositor::WlCompositor,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_buffer::WlBuffer,
        wl_surface::WlSurface,
        xdg_toplevel::XdgToplevel,
    );
    both_sink!(
        Locker,
        wl_compositor::WlCompositor,
        wl_surface::WlSurface,
        wl_output::WlOutput,
        ExtSessionLockManagerV1,
        ExtSessionLockV1,
        ExtSessionLockSurfaceV1,
    );

    fn on_seat<T: SeatKeys + 'static>(
        state: &mut T,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        qh: &QueueHandle<T>,
    ) where
        T: Dispatch<wl_keyboard::WlKeyboard, ()>,
    {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard().is_none() {
                state.set_keyboard(seat.get_keyboard(qh, ()));
            }
        }
    }
    trait SeatKeys {
        fn keyboard(&self) -> Option<&wl_keyboard::WlKeyboard>;
        fn set_keyboard(&mut self, kb: wl_keyboard::WlKeyboard);
        fn add_key(&mut self);
    }
    impl SeatKeys for Desk {
        fn keyboard(&self) -> Option<&wl_keyboard::WlKeyboard> {
            self.keyboard.as_ref()
        }
        fn set_keyboard(&mut self, kb: wl_keyboard::WlKeyboard) {
            self.keyboard = Some(kb);
        }
        fn add_key(&mut self) {
            self.keys += 1;
        }
    }
    impl SeatKeys for Locker {
        fn keyboard(&self) -> Option<&wl_keyboard::WlKeyboard> {
            self.keyboard.as_ref()
        }
        fn set_keyboard(&mut self, kb: wl_keyboard::WlKeyboard) {
            self.keyboard = Some(kb);
        }
        fn add_key(&mut self) {
            self.keys += 1;
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Desk {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            on_seat(state, seat, event, qh);
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Locker {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            on_seat(state, seat, event, qh);
        }
    }
    fn count_key<T: SeatKeys>(state: &mut T, event: wl_keyboard::Event) {
        if let wl_keyboard::Event::Key {
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            state.add_key();
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Desk {
        fn event(
            state: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            event: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            count_key(state, event);
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Locker {
        fn event(
            state: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            event: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            count_key(state, event);
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Desk {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            event: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = event
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Desk {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            event: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = event
            {
                xs.ack_configure(serial);
            }
        }
    }

    fn pump_desk(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        eq: &mut wayland_client::EventQueue<Desk>,
        desk: &mut Desk,
    ) {
        for _ in 0..4 {
            let _ = conn.flush();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            let _ = display.flush_clients();
            eq.dispatch_pending(desk).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(desk).unwrap();
        }
    }
    fn pump_both(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        desk_conn: &Connection,
        desk_eq: &mut wayland_client::EventQueue<Desk>,
        desk: &mut Desk,
        lock_conn: &Connection,
        lock_eq: &mut wayland_client::EventQueue<Locker>,
        locker: &mut Locker,
    ) {
        for _ in 0..6 {
            let _ = desk_conn.flush();
            let _ = lock_conn.flush();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            let _ = display.flush_clients();
            desk_eq.dispatch_pending(desk).unwrap();
            lock_eq.dispatch_pending(locker).unwrap();
            if let Some(guard) = desk_eq.prepare_read() {
                let _ = guard.read();
            }
            if let Some(guard) = lock_eq.prepare_read() {
                let _ = guard.read();
            }
            desk_eq.dispatch_pending(desk).unwrap();
            lock_eq.dispatch_pending(locker).unwrap();
        }
    }
    fn tap(state: &mut GefachState, code: u32, t: u32) {
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode: code,
                state: KeyState::Pressed,
                time_msec: t,
            },
        );
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode: code,
                state: KeyState::Released,
                time_msec: t + 1,
            },
        );
    }
    fn chord(state: &mut GefachState, code: u32, t: u32) {
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode: KEY_LEFTCTRL,
                state: KeyState::Pressed,
                time_msec: t,
            },
        );
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode: code,
                state: KeyState::Pressed,
                time_msec: t + 1,
            },
        );
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode: code,
                state: KeyState::Released,
                time_msec: t + 2,
            },
        );
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode: KEY_LEFTCTRL,
                state: KeyState::Released,
                time_msec: t + 3,
            },
        );
    }

    let (mut display, mut state, tmp) = fresh("fsm-lock");
    add_output(&display, &mut state, "DP-2", 640, 480, 0);
    let marker = tmp.path().join("locked-exec");
    state.rc.workspace_names = vec!["1".into(), "2".into(), "3".into(), "4".into()];
    state.workspaces.reconfigure(&state.rc);
    state.rc.keybinds.clear();
    state
        .rc
        .merge_xml(&format!(
            r#"<gefach_config><keyboard>
            <keybind key="C-x"><action name="Execute"><command>touch {}</command></action></keybind>
            <keybind key="C-c"><action name="NextWindow"/></keybind>
            <keybind key="C-m"><action name="ShowMenu" menu="root-menu"/></keybind>
            <keybind key="C-d" allowWhenLocked="yes"><action name="GoToDesktop" to="2"/></keybind>
            </keyboard></gefach_config>"#,
            marker.display()
        ))
        .unwrap();

    let (desk_srv, desk_cli) = UnixStream::pair().unwrap();
    display.handle().insert_client(desk_srv, Arc::new(GefachClientState::default())).unwrap();
    let desk_conn = Connection::from_socket(desk_cli).unwrap();
    let mut desk_eq = desk_conn.new_event_queue::<Desk>();
    let _reg = desk_conn.display().get_registry(&desk_eq.handle(), ());
    let mut desk = Desk::default();
    pump_desk(&mut display, &mut state, &desk_conn, &mut desk_eq, &mut desk);

    let qh = desk_eq.handle();
    let surf = desk.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xs = desk.xdg.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    surf.commit();
    pump_desk(&mut display, &mut state, &desk_conn, &mut desk_eq, &mut desk);
    let qh = desk_eq.handle();
    let pixels = vec![0u8; 80 * 60 * 4];
    let fd = shm_fd(&pixels);
    let pool = desk.shm.as_ref().unwrap().create_pool(fd.as_fd(), pixels.len() as i32, &qh, ());
    let buf = pool.create_buffer(0, 80, 60, 320, wl_shm::Format::Xrgb8888, &qh, ());
    pool.destroy();
    surf.attach(Some(&buf), 0, 0);
    surf.commit();
    pump_desk(&mut display, &mut state, &desk_conn, &mut desk_eq, &mut desk);
    assert!(desk.keyboard.is_some(), "the desktop client has a keyboard");
    tap(&mut state, KEY_X, 10);
    pump_desk(&mut display, &mut state, &desk_conn, &mut desk_eq, &mut desk);
    assert_eq!(desk.keys, 1, "an unbound key reaches the focused desktop client");

    let (lock_srv, lock_cli) = UnixStream::pair().unwrap();
    display.handle().insert_client(lock_srv, Arc::new(GefachClientState::default())).unwrap();
    let lock_conn = Connection::from_socket(lock_cli).unwrap();
    let mut lock_eq = lock_conn.new_event_queue::<Locker>();
    let _reg = lock_conn.display().get_registry(&lock_eq.handle(), ());
    let mut locker = Locker::default();
    pump_both(
        &mut display,
        &mut state,
        &desk_conn,
        &mut desk_eq,
        &mut desk,
        &lock_conn,
        &mut lock_eq,
        &mut locker,
    );
    let qh = lock_eq.handle();
    let lock = locker.locks.as_ref().unwrap().lock(&qh, ());
    let lock_surf = locker.compositor.as_ref().unwrap().create_surface(&qh, ());
    let _ls = lock.get_lock_surface(&lock_surf, locker.output.as_ref().unwrap(), &qh, ());
    pump_both(
        &mut display,
        &mut state,
        &desk_conn,
        &mut desk_eq,
        &mut desk,
        &lock_conn,
        &mut lock_eq,
        &mut locker,
    );
    assert!(state.session_locked);
    let keys_before = desk.keys;
    tap(&mut state, KEY_X, 20);
    pump_both(
        &mut display,
        &mut state,
        &desk_conn,
        &mut desk_eq,
        &mut desk,
        &lock_conn,
        &mut lock_eq,
        &mut locker,
    );
    assert_eq!(desk.keys, keys_before, "a locked session does not deliver keys to the desktop");
    assert!(locker.keys >= 1, "the same key is delivered to the lock surface");

    chord(&mut state, KEY_X, 30);
    chord(&mut state, KEY_C, 40);
    chord(&mut state, KEY_M, 50);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!marker.exists(), "Execute does not run while locked");
    assert!(state.cycle.is_none(), "NextWindow does not run while locked");
    assert!(state.open_menu.is_none(), "ShowMenu does not run while locked");
    assert_eq!(state.workspaces.current, 0);

    chord(&mut state, KEY_D, 60);
    assert_eq!(state.workspaces.current, 1, "allowWhenLocked still runs");

    drop(lock_conn);
    drop(lock_eq);
    drop(locker);
    display.dispatch_clients(&mut state).unwrap();
    state.after_dispatch();
    assert!(state.session_locked, "dropping the locker does not unlock the session");
    let keys_after_drop = desk.keys;
    tap(&mut state, KEY_X, 70);
    pump_desk(&mut display, &mut state, &desk_conn, &mut desk_eq, &mut desk);
    assert_eq!(desk.keys, keys_after_drop);
}
