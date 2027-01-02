// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Deterministic lifecycle checks. No profiler: file descriptors, memfd maps,
//! and protocol maps after `kill -9` (drop the connection, never `.destroy()`).

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard};

/// `/proc/self/fd` is the whole process. These tests take it in turn so a
/// neighbour cannot open or close a descriptor between the two counts.
fn process_fds() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap()
}

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::WpFractionalScaleV1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3::ZwpTextInputV3,
};
use wayland_protocols::xdg::activation::v1::client::{
    xdg_activation_token_v1::XdgActivationTokenV1, xdg_activation_v1::XdgActivationV1,
};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
    zxdg_toplevel_decoration_v1::{self, ZxdgToplevelDecorationV1},
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};
use wayland_protocols::xdg::toplevel_icon::v1::client::{
    xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1, xdg_toplevel_icon_v1::XdgToplevelIconV1,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1::ZxdgOutputV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, ZwlrLayerSurfaceV1},
};
use wayland_server::Display;

use gefach::output::{OutputModeInfo, OutputState};
use gefach::state::{GefachClientState, GefachState};
use gefach::types::{Point, Subpixel, Transform};
use gefach::xwayland::{self, HostEvent};

const POOL_BYTES: i32 = 4 * 1024 * 1024;

fn fd_count() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

fn memfd_map_count() -> usize {
    std::fs::read_to_string("/proc/self/maps")
        .unwrap()
        .lines()
        .filter(|line| line.contains("memfd"))
        .count()
}

fn memfd_pool() -> OwnedFd {
    let fd = rustix::fs::memfd_create(c"gefach-leak", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    rustix::fs::ftruncate(&fd, POOL_BYTES as u64).unwrap();
    fd
}

#[derive(Default)]
struct App {
    compositor: Option<wl_compositor::WlCompositor>,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    wm: Option<xdg_wm_base::XdgWmBase>,
    deco_manager: Option<ZxdgDecorationManagerV1>,
    fractional_scale_manager: Option<WpFractionalScaleManagerV1>,
    layer_shell: Option<ZwlrLayerShellV1>,
    output: Option<wl_output::WlOutput>,
    output_manager: Option<ZxdgOutputManagerV1>,
    icons: Option<XdgToplevelIconManagerV1>,
    activation: Option<XdgActivationV1>,
    text: Option<ZwpTextInputManagerV3>,
}

struct Link {
    conn: Connection,
    eq: wayland_client::EventQueue<App>,
    app: App,
}

impl Link {
    fn connect(display: &mut Display<GefachState>) -> Self {
        let (server, client) = UnixStream::pair().unwrap();
        display.handle().insert_client(server, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let eq = conn.new_event_queue();
        let qh = eq.handle();
        let _registry = conn.display().get_registry(&qh, ());
        Self {
            conn,
            eq,
            app: App::default(),
        }
    }

    fn queue(&self) -> QueueHandle<App> {
        self.eq.handle()
    }
}

fn settle(display: &mut Display<GefachState>, state: &mut GefachState, links: &mut [&mut Link]) {
    for _ in 0..4 {
        for link in links.iter() {
            let _ = link.conn.flush();
        }
        display.dispatch_clients(state).unwrap();
        state.after_dispatch();
        display.flush_clients().unwrap();
        for link in links.iter_mut() {
            link.eq.dispatch_pending(&mut link.app).unwrap();
            if let Some(guard) = link.eq.prepare_read() {
                let _ = guard.read();
            }
            link.eq.dispatch_pending(&mut link.app).unwrap();
        }
    }
}

fn attach_pool(link: &mut Link, surface: &wl_surface::WlSurface) -> wl_buffer::WlBuffer {
    let qh = link.queue();
    let shm = link.app.shm.as_ref().unwrap();
    let pool = shm.create_pool(memfd_pool().as_fd(), POOL_BYTES, &qh, ());
    let buffer = pool.create_buffer(0, 8, 8, 32, wl_shm::Format::Argb8888, &qh, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
    buffer
}

macro_rules! sink {
    ($($iface:ty),* $(,)?) => {$(
        impl Dispatch<$iface, ()> for App {
            fn event(
                _: &mut Self,
                _: &$iface,
                _: <$iface as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

sink!(
    wl_compositor::WlCompositor,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_seat::WlSeat,
    wl_output::WlOutput,
    ZxdgOutputManagerV1,
    ZxdgOutputV1,
    xdg_positioner::XdgPositioner,
    xdg_toplevel::XdgToplevel,
    xdg_popup::XdgPopup,
    ZxdgDecorationManagerV1,
    ZxdgToplevelDecorationV1,
    WpFractionalScaleManagerV1,
    WpFractionalScaleV1,
    XdgToplevelIconManagerV1,
    XdgToplevelIconV1,
    XdgActivationV1,
    XdgActivationTokenV1,
    ZwpTextInputManagerV3,
    ZwpTextInputV3,
    ZwlrLayerShellV1,
);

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
        let bind = |cap: u32| version.min(cap);
        match interface.as_str() {
            "wl_compositor" if state.compositor.is_none() => {
                state.compositor = Some(registry.bind(name, bind(6), qh, ()));
            }
            "wl_subcompositor" if state.subcompositor.is_none() => {
                state.subcompositor = Some(registry.bind(name, bind(1), qh, ()));
            }
            "wl_shm" if state.shm.is_none() => {
                state.shm = Some(registry.bind(name, bind(1), qh, ()));
            }
            "wl_seat" if state.seat.is_none() => {
                state.seat = Some(registry.bind(name, bind(8), qh, ()));
            }
            "xdg_wm_base" if state.wm.is_none() => {
                state.wm = Some(registry.bind(name, bind(6), qh, ()));
            }
            "zxdg_decoration_manager_v1" if state.deco_manager.is_none() => {
                state.deco_manager = Some(registry.bind(name, bind(1), qh, ()));
            }
            "wp_fractional_scale_manager_v1" if state.fractional_scale_manager.is_none() => {
                state.fractional_scale_manager = Some(registry.bind(name, bind(1), qh, ()));
            }
            "zwlr_layer_shell_v1" if state.layer_shell.is_none() => {
                state.layer_shell = Some(registry.bind(name, bind(4), qh, ()));
            }
            "wl_output" if state.output.is_none() => {
                state.output = Some(registry.bind(name, bind(4), qh, ()));
            }
            "zxdg_output_manager_v1" if state.output_manager.is_none() => {
                state.output_manager = Some(registry.bind(name, bind(3), qh, ()));
            }
            "xdg_toplevel_icon_manager_v1" if state.icons.is_none() => {
                state.icons = Some(registry.bind(name, bind(1), qh, ()));
            }
            "xdg_activation_v1" if state.activation.is_none() => {
                state.activation = Some(registry.bind(name, bind(1), qh, ()));
            }
            "zwp_text_input_manager_v3" if state.text.is_none() => {
                state.text = Some(registry.bind(name, bind(1), qh, ()));
            }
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
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure {
            serial,
        } = event
        {
            surface.ack_configure(serial);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for App {
    fn event(
        _: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            ..
        } = event
        {
            layer.ack_configure(serial);
        }
    }
}

fn fresh_state() -> (Display<GefachState>, GefachState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "lifecycle".into(),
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
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-0".into(),
        "test0".into(),
        (200, 150),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    (display, state, tmp)
}

fn toplevel_with_buffer(link: &mut Link) -> (wl_surface::WlSurface, xdg_surface::XdgSurface) {
    let qh = link.queue();
    let surface = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xdg = link.app.wm.as_ref().unwrap().get_xdg_surface(&surface, &qh, ());
    let _toplevel = xdg.get_toplevel(&qh, ());
    surface.commit();
    let _buffer = attach_pool(link, &surface);
    (surface, xdg)
}

#[test]
fn abrupt_client_disconnect_without_destroy_releases_all_handles_and_fds() {
    let _guard = process_fds();
    let (mut display, mut state, _tmp) = fresh_state();
    let fds_before = fd_count();
    let memfd_before = memfd_map_count();

    for _ in 0..50 {
        let mut first = Link::connect(&mut display);
        let mut second = Link::connect(&mut display);
        let mut third = Link::connect(&mut display);
        settle(&mut display, &mut state, &mut [&mut first, &mut second, &mut third]);

        let qh = first.queue();
        let output = first.app.output.as_ref().expect("wl_output");
        let _xdg_output =
            first.app.output_manager.as_ref().unwrap().get_xdg_output(output, &qh, ());
        let (_toplevel_wl, _toplevel_xdg) = toplevel_with_buffer(&mut first);

        let (_parent, parent_xdg) = toplevel_with_buffer(&mut second);
        let qh = second.queue();
        let popup_wl = second.app.compositor.as_ref().unwrap().create_surface(&qh, ());
        let popup_xdg = second.app.wm.as_ref().unwrap().get_xdg_surface(&popup_wl, &qh, ());
        let positioner = second.app.wm.as_ref().unwrap().create_positioner(&qh, ());
        positioner.set_size(20, 20);
        positioner.set_anchor_rect(0, 0, 20, 20);
        let _popup = popup_xdg.get_popup(Some(&parent_xdg), &positioner, &qh, ());
        let _popup_buffer = attach_pool(&mut second, &popup_wl);

        let qh = third.queue();
        let layer_wl = third.app.compositor.as_ref().unwrap().create_surface(&qh, ());
        let _layer = third.app.layer_shell.as_ref().unwrap().get_layer_surface(
            &layer_wl,
            None,
            Layer::Overlay,
            "leak".into(),
            &qh,
            (),
        );
        let _layer_buffer = attach_pool(&mut third, &layer_wl);
        let _icon = third.app.icons.as_ref().unwrap().create_icon(&qh, ());
        let seat = third.app.seat.as_ref().unwrap();
        let token = third.app.activation.as_ref().unwrap().get_activation_token(&qh, ());
        token.set_serial(1, seat);
        let text = third.app.text.as_ref().unwrap().get_text_input(seat, &qh, ());
        text.set_cursor_rectangle(1, 2, 3, 4);

        settle(&mut display, &mut state, &mut [&mut first, &mut second, &mut third]);
        // `kill -9`: the socket closes. No `.destroy()` is sent.
        drop(first);
        drop(second);
        drop(third);
        display.dispatch_clients(&mut state).unwrap();
        state.after_dispatch();
        let _ = display.flush_clients();
        state.tick_timers();
    }

    assert_eq!(fd_count(), fds_before, "file descriptors leaked across kill -9");
    assert_eq!(memfd_map_count(), memfd_before, "memfd mappings left in /proc/self/maps");
    assert!(state.views.is_empty(), "views survived client disconnect");
    assert!(state.activation_pending.is_empty());
    assert!(state.activation_pending_surfaces.is_empty());
    assert!(state.labwc.input.pending.is_empty());
    assert!(state.labwc.shell.icons.is_empty());
}

#[test]
fn two_clients_with_identical_protocol_ids_never_collide() {
    let _guard = process_fds();
    let (mut display, mut state, _tmp) = fresh_state();
    let mut one = Link::connect(&mut display);
    let mut two = Link::connect(&mut display);
    settle(&mut display, &mut state, &mut [&mut one, &mut two]);

    let arm = |link: &mut Link, serial: u32, name: &str, cursor_x: i32| {
        let qh = link.queue();
        let seat = link.app.seat.as_ref().unwrap();
        let icon = link.app.icons.as_ref().unwrap().create_icon(&qh, ());
        icon.set_name(name.to_string());
        let token = link.app.activation.as_ref().unwrap().get_activation_token(&qh, ());
        token.set_serial(serial, seat);
        let text = link.app.text.as_ref().unwrap().get_text_input(seat, &qh, ());
        text.set_cursor_rectangle(cursor_x, 0, 1, 1);
        (icon, token, text)
    };
    // Same bind order, then the same three constructors. Each client numbers
    // its own objects from the same point, so `protocol_id()` matches.
    let (icon_one, token_one, text_one) = arm(&mut one, u32::MAX, "one", 11);
    let (_icon_two, _token_two, _text_two) = arm(&mut two, 7, "two", 22);
    settle(&mut display, &mut state, &mut [&mut one, &mut two]);

    assert_eq!(state.labwc.shell.icons.len(), 2);
    assert_eq!(state.activation_pending.len(), 2);
    assert_eq!(state.labwc.input.pending.len(), 2);
    let mut serials: Vec<u32> =
        state.activation_pending.values().filter_map(|slot| *slot).collect();
    serials.sort_unstable();
    assert_eq!(serials, vec![7, u32::MAX]);

    icon_one.destroy();
    token_one.destroy();
    text_one.destroy();
    settle(&mut display, &mut state, &mut [&mut one, &mut two]);

    assert_eq!(state.labwc.shell.icons.len(), 1);
    assert_eq!(state.labwc.shell.icons.values().next().unwrap().name.as_deref(), Some("two"));
    assert_eq!(state.activation_pending.len(), 1);
    assert_eq!(state.activation_pending.values().next().copied(), Some(Some(7)));
    assert_eq!(state.labwc.input.pending.len(), 1);
    assert_eq!(state.labwc.input.pending.values().next().unwrap().cursor, Some((22, 0, 1, 1)));
}

#[test]
fn xwayland_destroy_lifecycle_leaves_zero_entries_in_serial_maps() {
    let _guard = process_fds();
    let (mut display, mut state, _tmp) = fresh_state();
    let mut link = Link::connect(&mut display);
    settle(&mut display, &mut state, &mut [&mut link]);
    let (_surface_proxy, _xdg) = toplevel_with_buffer(&mut link);
    settle(&mut display, &mut state, &mut [&mut link]);
    let surface = state.views[0].toplevel.try_wl_surface().expect("server surface");

    for n in 1..=500u32 {
        let serial = u64::from(n);
        xwayland::dispatch(
            &mut state,
            HostEvent::Created {
                id: n,
            },
        );
        xwayland::dispatch(
            &mut state,
            HostEvent::Serial {
                id: n,
                serial,
            },
        );
        xwayland::note_wayland_serial(&mut state, serial, surface.clone());
        xwayland::dispatch(
            &mut state,
            HostEvent::MapAsk {
                id: n,
            },
        );
        xwayland::dispatch(
            &mut state,
            HostEvent::Destroyed {
                id: n,
            },
        );
        assert!(state.xwayland.serial_surfaces.is_empty(), "serial {serial}");
        assert!(state.xwayland.serial_windows.is_empty(), "serial {serial}");
        assert!(state.xwayland.windows.is_empty(), "window {n}");
        assert!(state.xwayland.unmanaged.is_empty(), "window {n}");
    }
}

#[test]
fn dropping_display_with_connected_clients_leaves_no_resource_cycles() {
    use gefach::wayland::compositor::SurfaceData;
    use gefach::wayland::xdg_shell::XdgSurfaceData;
    use wayland_server::Resource;

    // Hold process_fds() so parallel FD-count tests do not observe this test's sockets/memfds.
    let _guard = process_fds();
    let (mut display, mut state, _tmp) = fresh_state();
    let mut link = Link::connect(&mut display);
    settle(&mut display, &mut state, &mut [&mut link]);

    let qh = link.queue();
    let parent_wl = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xdg_surface = link.app.wm.as_ref().unwrap().get_xdg_surface(&parent_wl, &qh, ());
    let toplevel = xdg_surface.get_toplevel(&qh, ());
    let deco = link.app.deco_manager.as_ref().unwrap().get_toplevel_decoration(&toplevel, &qh, ());
    deco.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
    let _frac = link.app.fractional_scale_manager.as_ref().unwrap().get_fractional_scale(
        &parent_wl,
        &qh,
        (),
    );
    let child_wl = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let _subsurface =
        link.app.subcompositor.as_ref().unwrap().get_subsurface(&child_wl, &parent_wl, &qh, ());
    parent_wl.commit();
    let _buf = attach_pool(&mut link, &parent_wl);

    let layer_wl = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let _layer = link.app.layer_shell.as_ref().unwrap().get_layer_surface(
        &layer_wl,
        None,
        Layer::Overlay,
        "cycle".into(),
        &qh,
        (),
    );
    let _layer_buf = attach_pool(&mut link, &layer_wl);

    let out = link.app.output.as_ref().expect("wl_output");
    let _xdg_out = link.app.output_manager.as_ref().unwrap().get_xdg_output(out, &qh, ());
    drop(qh);

    settle(&mut display, &mut state, &mut [&mut link]);
    // Queue a pending order op targeting the parent without committing parent_wl.
    _subsurface.place_below(&parent_wl);
    settle(&mut display, &mut state, &mut [&mut link]);

    let weak_toplevel = Arc::downgrade(&state.views[0].toplevel.inner);
    let weak_xdg_surface = {
        let xs_weak = state.views[0].toplevel.inner.lock().unwrap().xdg_surface.clone().unwrap();
        let xs = xs_weak.upgrade().expect("xdg_surface alive");
        let arc = xs.data::<Arc<Mutex<XdgSurfaceData>>>().expect("XdgSurfaceData");
        Arc::downgrade(arc)
    };
    let (weak_parent_surface, weak_child_surface) = {
        let parent_srv = state.views[0].toplevel.try_wl_surface().expect("parent WlSurface");
        let pd = SurfaceData::of(&parent_srv).expect("parent SurfaceData");
        let child_srv = pd.inner.lock().unwrap().subsurfaces[0].clone();
        let cd = SurfaceData::of(&child_srv).expect("child SurfaceData");
        (Arc::downgrade(&pd.inner), Arc::downgrade(&cd.inner))
    };
    let weak_layer = {
        let layer = state.outputs[0].layer_map.layers().next().expect("layer surface");
        Arc::downgrade(&layer.inner)
    };

    // Drop client, state, and display WITHOUT dispatching disconnect.
    drop(deco);
    drop(toplevel);
    drop(xdg_surface);
    drop(child_wl);
    drop(parent_wl);
    drop(layer_wl);
    drop(_subsurface);
    drop(_frac);
    drop(_buf);
    drop(_layer);
    drop(_layer_buf);
    drop(_xdg_out);
    drop(link);
    drop(state);
    drop(display);

    assert_eq!(weak_toplevel.strong_count(), 0, "ToplevelInner leaked via cycle");
    assert_eq!(weak_xdg_surface.strong_count(), 0, "XdgSurfaceData leaked via cycle");
    assert_eq!(weak_parent_surface.strong_count(), 0, "parent SurfaceState leaked via cycle");
    assert_eq!(weak_child_surface.strong_count(), 0, "child SurfaceState leaked via cycle");
    assert_eq!(weak_layer.strong_count(), 0, "LayerSurfaceInner leaked via cycle");
}
