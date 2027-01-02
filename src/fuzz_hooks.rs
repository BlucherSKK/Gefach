// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Hooks for `cargo fuzz` and the in-process wire check. A bad client must
//! be disconnected. The compositor itself must not panic.

use std::io::{IoSlice, Write};
use std::mem::MaybeUninit;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use wayland_server::Display;

use crate::state::{GefachClientState, GefachState};

/// Feed one client socket arbitrary bytes and, when `with_rights` is set, one
/// `SCM_RIGHTS` memfd. Malformed input ends that client. This process stays up.
pub fn pump_client_wire(payload: &[u8], with_rights: bool) {
    let payload = &payload[..payload.len().min(4096)];
    let Ok(mut display) = Display::<GefachState>::new() else {
        return;
    };
    let Ok((server, mut client)) = UnixStream::pair() else {
        return;
    };
    let _ = client.set_nonblocking(true);
    if display.handle().insert_client(server, Arc::new(GefachClientState::default())).is_err() {
        return;
    }
    if with_rights {
        let _ = send_with_memfd(&client, payload);
    } else if !payload.is_empty() {
        let _ = client.write_all(payload);
    }
    let dh = display.handle();
    let mut state = GefachState::new(dh, "fuzz-wire".into(), None, None, false);
    for _ in 0..4 {
        let _ = display.dispatch_clients(&mut state);
        state.after_dispatch();
        let _ = display.flush_clients();
    }
}

fn send_with_memfd(client: &UnixStream, payload: &[u8]) -> std::io::Result<()> {
    let mem = rustix::fs::memfd_create(c"gefach-fuzz", rustix::fs::MemfdFlags::CLOEXEC)?;
    let byte = if payload.is_empty() {
        &[0][..]
    } else {
        payload
    };
    let iov = [IoSlice::new(byte)];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut cmsg = rustix::net::SendAncillaryBuffer::new(&mut space);
    let fds = [mem.as_fd()];
    if !cmsg.push(rustix::net::SendAncillaryMessage::ScmRights(&fds)) {
        return Err(std::io::Error::other("cmsg full"));
    }
    rustix::net::sendmsg(client, &iov, &mut cmsg, rustix::net::SendFlags::empty())?;
    Ok(())
}

/// Drive a real `wayland-client` through valid registry binding and arbitrary
/// surface/shm/xdg requests. This complements [`pump_client_wire`]: random wire
/// bytes rarely pass the Wayland handshake, while this hook reaches the
/// protocol handlers with structurally valid objects.
pub fn pump_client_structured(data: &[u8]) {
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

    #[derive(Default)]
    struct FuzzClient {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm_base: Option<xdg_wm_base::XdgWmBase>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for FuzzClient {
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
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => {
                        state.shm = Some(registry.bind(name, version.min(2), qh, ()));
                    }
                    "xdg_wm_base" => {
                        state.wm_base = Some(registry.bind(name, version.min(6), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_compositor::WlCompositor, ()> for FuzzClient {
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

    impl Dispatch<wl_surface::WlSurface, ()> for FuzzClient {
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

    impl Dispatch<wl_shm::WlShm, ()> for FuzzClient {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_shm_pool::WlShmPool, ()> for FuzzClient {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_buffer::WlBuffer, ()> for FuzzClient {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for FuzzClient {
        fn event(
            _: &mut Self,
            wm_base: &xdg_wm_base::XdgWmBase,
            event: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = event
            {
                wm_base.pong(serial);
            }
        }
    }

    impl Dispatch<xdg_surface::XdgSurface, ()> for FuzzClient {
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

    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for FuzzClient {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    #[derive(Default)]
    struct Objects {
        surfaces: Vec<Option<wl_surface::WlSurface>>,
        xdg_surfaces: Vec<Option<xdg_surface::XdgSurface>>,
        toplevels: Vec<Option<xdg_toplevel::XdgToplevel>>,
        buffers: Vec<wl_buffer::WlBuffer>,
        _pools: Vec<wl_shm_pool::WlShmPool>,
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        eq: &mut EventQueue<FuzzClient>,
        client: &mut FuzzClient,
        rounds: usize,
    ) -> bool {
        for _ in 0..rounds {
            if conn.flush().is_err() {
                return false;
            }
            let _ = display.dispatch_clients(state);
            state.after_dispatch();
            let _ = display.flush_clients();
            let _ = eq.dispatch_pending(client);
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            let _ = eq.dispatch_pending(client);
        }
        true
    }

    let Ok(mut display) = Display::<GefachState>::new() else {
        return;
    };
    let Ok((server, client_sock)) = UnixStream::pair() else {
        return;
    };
    let _ = client_sock.set_nonblocking(true);
    let Ok(conn) = Connection::from_socket(client_sock) else {
        return;
    };
    let mut dh = display.handle();
    if dh.insert_client(server, Arc::new(GefachClientState::default())).is_err() {
        return;
    }
    let mut state = GefachState::new(dh, "fuzz-ops".into(), None, None, false);
    let mut eq = conn.new_event_queue::<FuzzClient>();
    let qh = eq.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut client = FuzzClient::default();
    if !pump(&mut display, &mut state, &conn, &mut eq, &mut client, 4) {
        return;
    }

    let mut objects = Objects::default();
    if let Some(compositor) = client.compositor.clone() {
        objects.surfaces.push(Some(compositor.create_surface(&qh, ())));
    }

    let mut ops = data.iter().copied();
    for _ in 0..96 {
        let Some(op) = ops.next() else {
            break;
        };
        let arg = ops.next().unwrap_or(0);
        match op % 14 {
            0 => {
                if let Some(compositor) = client.compositor.clone() {
                    objects.surfaces.push(Some(compositor.create_surface(&qh, ())));
                }
            }
            1 => {
                if let Some(Some(surface)) = objects.surfaces.iter().rev().find(|s| s.is_some()) {
                    surface.commit();
                }
            }
            2 => {
                if let Some(Some(surface)) = objects.surfaces.iter().rev().find(|s| s.is_some()) {
                    let w = 1 + i32::from(arg % 32);
                    let h = 1 + i32::from((arg >> 3) % 32);
                    let x = i32::from((arg >> 6) % 8);
                    let y = i32::from((arg >> 3) % 8);
                    surface.damage(x, y, w, h);
                }
            }
            3 => {
                if let Some(Some(surface)) = objects.surfaces.iter().rev().find(|s| s.is_some()) {
                    surface.attach(None, 0, 0);
                }
            }
            4 => {
                if let (Some(Some(surface)), Some(buffer)) =
                    (objects.surfaces.iter().rev().find(|s| s.is_some()), objects.buffers.last())
                {
                    surface.attach(Some(buffer), 0, 0);
                }
            }
            5 => {
                if let Some(Some(surface)) = objects.surfaces.iter().rev().find(|s| s.is_some()) {
                    surface.set_buffer_scale(1 + i32::from(arg % 4));
                }
            }
            6 => {
                if let (Some(wm_base), Some(Some(surface))) =
                    (client.wm_base.clone(), objects.surfaces.iter().rev().find(|s| s.is_some()))
                {
                    let xdg_surface = wm_base.get_xdg_surface(surface, &qh, ());
                    objects.xdg_surfaces.push(Some(xdg_surface));
                }
            }
            7 => {
                if let Some(Some(xdg_surface)) =
                    objects.xdg_surfaces.iter().rev().find(|s| s.is_some())
                {
                    let toplevel = xdg_surface.get_toplevel(&qh, ());
                    objects.toplevels.push(Some(toplevel));
                }
            }
            8 => {
                if let Some(Some(toplevel)) = objects.toplevels.iter().rev().find(|t| t.is_some()) {
                    if arg & 1 == 0 {
                        toplevel.set_title(format!("fuzz-{}", arg));
                    } else {
                        toplevel.set_app_id(format!("fuzz.app.{}", arg));
                    }
                }
            }
            9 => {
                if let Some(Some(toplevel)) = objects.toplevels.iter().rev().find(|t| t.is_some()) {
                    match arg % 4 {
                        0 => toplevel.set_maximized(),
                        1 => toplevel.unset_maximized(),
                        2 => toplevel.set_fullscreen(None),
                        _ => toplevel.unset_fullscreen(),
                    }
                }
            }
            10 => {
                if let Some(Some(xdg_surface)) =
                    objects.xdg_surfaces.iter().rev().find(|s| s.is_some())
                {
                    let w = 1 + i32::from(arg % 64);
                    let h = 1 + i32::from((arg >> 3) % 64);
                    xdg_surface.set_window_geometry(0, 0, w, h);
                }
            }
            11 => {
                if let Some(shm) = client.shm.clone() {
                    let w = 1 + i32::from(arg % 16);
                    let h = 1 + i32::from((arg >> 4) % 16);
                    let stride = w * 4;
                    let size = stride * h;
                    if let Ok(fd) = rustix::fs::memfd_create(
                        c"gefach-fuzz-shm",
                        rustix::fs::MemfdFlags::CLOEXEC,
                    ) {
                        if rustix::fs::ftruncate(&fd, size as u64).is_ok() {
                            let pool = shm.create_pool(fd.as_fd(), size, &qh, ());
                            let buffer = pool.create_buffer(
                                0,
                                w,
                                h,
                                stride,
                                wl_shm::Format::Argb8888,
                                &qh,
                                (),
                            );
                            objects.buffers.push(buffer);
                            objects._pools.push(pool);
                        }
                    }
                }
            }
            12 => {
                if let Some(Some(surface)) = objects.surfaces.iter().rev().find(|s| s.is_some()) {
                    let w = 1 + i32::from(arg % 32);
                    let h = 1 + i32::from((arg >> 3) % 32);
                    surface.attach(None, 0, 0);
                    surface.damage(0, 0, w, h);
                    surface.commit();
                }
            }
            _ => {
                if let Some(Some(xdg_surface)) =
                    objects.xdg_surfaces.iter().rev().find(|s| s.is_some())
                {
                    if let Some(Some(toplevel)) =
                        objects.toplevels.iter().rev().find(|t| t.is_some())
                    {
                        if arg & 1 == 0 {
                            toplevel.set_minimized();
                        } else {
                            xdg_surface.set_window_geometry(0, 0, 1, 1);
                        }
                    }
                }
            }
        }
        if !pump(&mut display, &mut state, &conn, &mut eq, &mut client, 1) {
            return;
        }
    }
    let _ = pump(&mut display, &mut state, &conn, &mut eq, &mut client, 2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_client_handles_valid_request_sequences() {
        let mut data = Vec::with_capacity(128);
        for i in 0..64u8 {
            data.push(i);
            data.push(i.wrapping_mul(37).wrapping_add(11));
        }
        pump_client_structured(&data);
    }
}
