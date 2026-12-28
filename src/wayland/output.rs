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
//! Direct `wl_output` (v4) and `zxdg_output_manager_v1` (v3) implementation.

use std::sync::{Arc, Mutex};

use wayland_protocols::xdg::xdg_output::zv1::server::{
    zxdg_output_manager_v1::{self, ZxdgOutputManagerV1},
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_output::{self, Mode as WlMode, WlOutput};
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
};

use crate::state::GefachState;
use crate::types::{Point, Size, Subpixel, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputMode {
    pub size: Size<i32, crate::types::Physical>,
    pub refresh: i32,
}

#[derive(Debug, Clone)]
pub struct OutputInner {
    pub name: String,
    pub make: String,
    pub model: String,
    pub physical_size: (i32, i32),
    pub subpixel: Subpixel,
    pub modes: Vec<OutputMode>,
    pub preferred_mode: Option<OutputMode>,
    pub current_mode: Option<OutputMode>,
    pub transform: Transform,
    pub scale: f64,
    pub location: Point<i32, crate::types::Logical>,
    pub resources: Vec<Weak<WlOutput>>,
    pub xdg_outputs: Vec<Weak<ZxdgOutputV1>>,
}

#[derive(Clone)]
pub struct OutputHandle {
    inner: Arc<Mutex<OutputInner>>,
    global: Arc<Mutex<Option<GlobalId>>>,
}

impl OutputHandle {
    pub fn new(
        name: String,
        make: String,
        model: String,
        physical_size: (i32, i32),
        subpixel: Subpixel,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(OutputInner {
                name,
                make,
                model,
                physical_size,
                subpixel,
                modes: Vec::new(),
                preferred_mode: None,
                current_mode: None,
                transform: Transform::Normal,
                scale: 1.0,
                location: Point::new(0, 0),
                resources: Vec::new(),
                xdg_outputs: Vec::new(),
            })),
            global: Arc::new(Mutex::new(None)),
        }
    }

    pub fn create_global(&self, display: &DisplayHandle) {
        let mut guard = self.global.lock().unwrap();
        if guard.is_none() {
            let gid = display.create_global::<GefachState, WlOutput, OutputHandle>(4, self.clone());
            *guard = Some(gid);
        }
    }

    pub fn name(&self) -> String {
        self.inner.lock().unwrap().name.clone()
    }

    /// A `wl_output` bound by `client`, if that client has seen this output.
    pub fn resource_for_client(&self, client: &wayland_server::Client) -> Option<WlOutput> {
        self.inner
            .lock()
            .unwrap()
            .resources
            .iter()
            .filter_map(|w| w.upgrade().ok())
            .find(|r| r.client().as_ref() == Some(client))
    }

    pub fn scale(&self) -> f64 {
        self.inner.lock().unwrap().scale
    }

    pub fn add_mode(&self, mode: OutputMode) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.modes.contains(&mode) {
            inner.modes.push(mode);
        }
    }

    pub fn set_preferred(&self, mode: OutputMode) {
        self.inner.lock().unwrap().preferred_mode = Some(mode);
    }

    pub fn change_current_state(
        &self,
        mode: Option<OutputMode>,
        transform: Option<Transform>,
        scale: Option<f64>,
        location: Option<Point<i32, crate::types::Logical>>,
    ) {
        let mut inner = self.inner.lock().unwrap();
        let mut changed = false;
        if let Some(m) = mode {
            if inner.current_mode != Some(m) {
                inner.current_mode = Some(m);
                changed = true;
            }
            if !inner.modes.contains(&m) {
                inner.modes.push(m);
                changed = true;
            }
        }
        if let Some(t) = transform {
            if inner.transform != t {
                inner.transform = t;
                changed = true;
            }
        }
        if let Some(s) = scale {
            let s = s.max(0.1);
            if (inner.scale - s).abs() > f64::EPSILON {
                inner.scale = s;
                changed = true;
            }
        }
        if let Some(l) = location {
            if inner.location != l {
                inner.location = l;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let snapshot = inner.clone();
        drop(inner);
        Self::broadcast(&snapshot);
    }

    pub fn owns_resource(&self, res: &WlOutput) -> bool {
        self.inner.lock().unwrap().resources.iter().any(|r| r == res)
    }

    pub fn from_resource(res: &WlOutput) -> Option<Self> {
        res.data::<OutputHandle>().cloned()
    }

    pub fn client_outputs(&self, client: &Client) -> Vec<WlOutput> {
        self.inner
            .lock()
            .unwrap()
            .resources
            .iter()
            .filter_map(|w| w.upgrade().ok())
            .filter(|r| r.client().as_ref() == Some(client))
            .collect()
    }

    fn logical_size(inner: &OutputInner) -> (i32, i32) {
        let Some(m) = inner.current_mode else {
            return (1, 1);
        };
        let (tw, th) = inner.transform.transform_size(m.size.w, m.size.h);
        let s = inner.scale.max(0.1);
        (((tw as f64) / s).round().max(1.0) as i32, ((th as f64) / s).round().max(1.0) as i32)
    }

    fn send_to_wl_output(inner: &OutputInner, res: &WlOutput, initial: bool) {
        if !res.is_alive() {
            return;
        }
        res.geometry(
            inner.location.x,
            inner.location.y,
            inner.physical_size.0,
            inner.physical_size.1,
            inner.subpixel.to_wl_subpixel(),
            inner.make.clone(),
            inner.model.clone(),
            inner.transform.to_wl_transform(),
        );
        for m in &inner.modes {
            let mut flags = WlMode::empty();
            if inner.current_mode == Some(*m) {
                flags |= WlMode::Current;
            }
            if inner.preferred_mode == Some(*m) {
                flags |= WlMode::Preferred;
            }
            res.mode(flags, m.size.w, m.size.h, m.refresh);
        }
        if res.version() >= 2 {
            res.scale(inner.scale.round().max(1.0) as i32);
        }
        if initial && res.version() >= 4 {
            res.name(inner.name.clone());
            res.description(format!("{} {}", inner.make, inner.model));
        }
        if res.version() >= 2 {
            res.done();
        }
    }

    fn send_to_xdg_output(inner: &OutputInner, res: &ZxdgOutputV1, initial: bool) {
        if !res.is_alive() {
            return;
        }
        let (lw, lh) = Self::logical_size(inner);
        res.logical_position(inner.location.x, inner.location.y);
        res.logical_size(lw, lh);
        if initial && res.version() >= 2 {
            res.name(inner.name.clone());
            res.description(format!("{} {}", inner.make, inner.model));
        }
        if res.version() < 3 {
            res.done();
        }
    }

    fn broadcast(inner: &OutputInner) {
        for xr in &inner.xdg_outputs {
            if let Ok(xr) = xr.upgrade() {
                Self::send_to_xdg_output(inner, &xr, false);
            }
        }
        for r in &inner.resources {
            if let Ok(r) = r.upgrade() {
                Self::send_to_wl_output(inner, &r, false);
            }
        }
    }
}

pub struct OutputManagerState {
    _xdg_output_global: GlobalId,
}

impl OutputManagerState {
    pub fn new_with_xdg_output(display: &DisplayHandle) -> Self {
        let gid = display.create_global::<GefachState, ZxdgOutputManagerV1, ()>(3, ());
        Self {
            _xdg_output_global: gid,
        }
    }
}

impl GlobalDispatch<WlOutput, OutputHandle> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WlOutput>,
        output: &OutputHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let wl = data_init.init(resource, output.clone());
        let mut inner = output.inner.lock().unwrap();
        inner.resources.retain(Weak::is_alive);
        inner.resources.push(wl.downgrade());
        let snap = inner.clone();
        drop(inner);
        OutputHandle::send_to_wl_output(&snap, &wl, true);
    }
}

impl Dispatch<WlOutput, OutputHandle> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &WlOutput,
        request: wl_output::Request,
        data: &OutputHandle,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_output::Request::Release = request {
            data.inner.lock().unwrap().resources.retain(|r| r != resource && r.is_alive());
        }
    }

    fn destroyed(
        _state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &WlOutput,
        data: &OutputHandle,
    ) {
        data.inner.lock().unwrap().resources.retain(|r| r != resource && r.is_alive());
    }
}

impl GlobalDispatch<ZxdgOutputManagerV1, ()> for GefachState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZxdgOutputManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &ZxdgOutputManagerV1,
        request: zxdg_output_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_output_manager_v1::Request::GetXdgOutput {
            id,
            output,
        } = request
        {
            let Some(handle) = OutputHandle::from_resource(&output) else {
                let _ = data_init.init(id, None);
                return;
            };
            let xo = data_init.init(id, Some(handle.clone()));
            let mut inner = handle.inner.lock().unwrap();
            inner.xdg_outputs.retain(Weak::is_alive);
            inner.xdg_outputs.push(xo.downgrade());
            let snap = inner.clone();
            drop(inner);
            OutputHandle::send_to_xdg_output(&snap, &xo, true);
            if xo.version() >= 3 && output.version() >= 2 && output.is_alive() {
                output.done();
            }
        }
    }
}

impl Dispatch<ZxdgOutputV1, Option<OutputHandle>> for GefachState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &ZxdgOutputV1,
        request: zxdg_output_v1::Request,
        data: &Option<OutputHandle>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_output_v1::Request::Destroy = request {
            if let Some(h) = data {
                h.inner.lock().unwrap().xdg_outputs.retain(|r| r != resource && r.is_alive());
            }
        }
    }

    fn destroyed(
        _state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &ZxdgOutputV1,
        data: &Option<OutputHandle>,
    ) {
        if let Some(h) = data {
            h.inner.lock().unwrap().xdg_outputs.retain(|r| r != resource && r.is_alive());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch as ClientDispatch, QueueHandle};
    use wayland_server::Display;

    use crate::output::{OutputModeInfo, OutputState};
    use crate::state::GefachClientState;

    #[derive(Default)]
    struct OutputClient {
        wl_out: Option<wayland_client::protocol::wl_output::WlOutput>,
        xdg_mgr: Option<
            wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1,
        >,
        xdg_out: Option<
            wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::ZxdgOutputV1,
        >,
        wl_names: usize,
        wl_descriptions: usize,
        wl_dones: usize,
        wl_positions: Vec<(i32, i32)>,
        xdg_names: usize,
        xdg_descriptions: usize,
        xdg_positions: Vec<(i32, i32)>,
    }

    impl ClientDispatch<wl_registry::WlRegistry, ()> for OutputClient {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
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
                    "wl_output" if state.wl_out.is_none() => {
                        state.wl_out = Some(reg.bind(name, version.min(4), qh, ()));
                    }
                    "zxdg_output_manager_v1" if state.xdg_mgr.is_none() => {
                        state.xdg_mgr = Some(reg.bind(name, version.min(3), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    macro_rules! ignore_events {
        ($($iface:ty),* $(,)?) => {$(
            impl ClientDispatch<$iface, ()> for OutputClient {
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

    ignore_events!(
        wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1,
    );

    impl ClientDispatch<wayland_client::protocol::wl_output::WlOutput, ()> for OutputClient {
        fn event(
            state: &mut Self,
            _: &wayland_client::protocol::wl_output::WlOutput,
            event: wayland_client::protocol::wl_output::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wayland_client::protocol::wl_output::Event;
            match event {
                Event::Geometry {
                    x,
                    y,
                    ..
                } => state.wl_positions.push((x, y)),
                Event::Name {
                    ..
                } => state.wl_names += 1,
                Event::Description {
                    ..
                } => state.wl_descriptions += 1,
                Event::Done => state.wl_dones += 1,
                _ => {}
            }
        }
    }

    impl
        ClientDispatch<
            wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::ZxdgOutputV1,
            (),
        > for OutputClient
    {
        fn event(
            state: &mut Self,
            _: &wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::ZxdgOutputV1,
            event: wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event;
            match event {
                Event::LogicalPosition {
                    x,
                    y,
                } => state.xdg_positions.push((x, y)),
                Event::Name {
                    ..
                } => state.xdg_names += 1,
                Event::Description {
                    ..
                } => state.xdg_descriptions += 1,
                _ => {}
            }
        }
    }

    #[test]
    fn dropping_display_with_bound_outputs_releases_output_inner() {
        let tmp = tempfile::tempdir().unwrap();
        let mut display: Display<GefachState> = Display::new().unwrap();
        let mut dh = display.handle();
        let mut state = GefachState::new(
            dh.clone(),
            "output-cycle".into(),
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
        let weak_inner = Arc::downgrade(&state.outputs[0].output.inner);

        let (server, client) = UnixStream::pair().unwrap();
        dh.insert_client(server, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let mut eq = conn.new_event_queue::<OutputClient>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut cli = OutputClient::default();

        for _ in 0..4 {
            let _ = conn.flush();
            display.dispatch_clients(&mut state).unwrap();
            let _ = display.flush_clients();
            eq.dispatch_pending(&mut cli).unwrap();
            if let Some(g) = eq.prepare_read() {
                let _ = g.read();
            }
            eq.dispatch_pending(&mut cli).unwrap();
        }
        let wl_out = cli.wl_out.clone().expect("wl_output");
        cli.xdg_out = Some(cli.xdg_mgr.as_ref().unwrap().get_xdg_output(&wl_out, &qh, ()));
        for _ in 0..4 {
            let _ = conn.flush();
            display.dispatch_clients(&mut state).unwrap();
            let _ = display.flush_clients();
            eq.dispatch_pending(&mut cli).unwrap();
            if let Some(g) = eq.prepare_read() {
                let _ = g.read();
            }
            eq.dispatch_pending(&mut cli).unwrap();
        }

        // Drop client, state, and display without dispatching client disconnect.
        drop(wl_out);
        drop(cli);
        drop(qh);
        drop(eq);
        drop(conn);
        drop(dh);
        drop(state);
        drop(display);

        assert_eq!(weak_inner.strong_count(), 0);
    }

    #[test]
    fn output_state_updates_skip_unchanged_and_never_resend_name() {
        let tmp = tempfile::tempdir().unwrap();
        let mut display: Display<GefachState> = Display::new().unwrap();
        let mut dh = display.handle();
        let mut state = GefachState::new(
            dh.clone(),
            "output-dedup".into(),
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
            "TEST-1".into(),
            "test1".into(),
            (200, 150),
            Subpixel::Unknown,
            vec![mode],
            mode,
            Point::new(0, 0),
            Transform::Normal,
            1.0,
            true,
        ));

        let (server, client) = UnixStream::pair().unwrap();
        dh.insert_client(server, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let mut eq = conn.new_event_queue::<OutputClient>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut cli = OutputClient::default();

        let pump = |display: &mut Display<GefachState>,
                    state: &mut GefachState,
                    conn: &Connection,
                    eq: &mut wayland_client::EventQueue<OutputClient>,
                    cli: &mut OutputClient| {
            for _ in 0..4 {
                let _ = conn.flush();
                display.dispatch_clients(state).unwrap();
                let _ = display.flush_clients();
                eq.dispatch_pending(cli).unwrap();
                if let Some(g) = eq.prepare_read() {
                    let _ = g.read();
                }
                eq.dispatch_pending(cli).unwrap();
            }
        };

        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        let wl_out = cli.wl_out.clone().expect("wl_output");
        cli.xdg_out = Some(cli.xdg_mgr.as_ref().unwrap().get_xdg_output(&wl_out, &qh, ()));
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);

        assert_eq!(cli.wl_names, 1);
        assert_eq!(cli.wl_descriptions, 1);
        assert_eq!(cli.xdg_names, 1);
        assert_eq!(cli.xdg_descriptions, 1);
        let dones_after_bind = cli.wl_dones;
        let wl_pos_after_bind = cli.wl_positions.len();
        let xdg_pos_after_bind = cli.xdg_positions.len();

        // Identical state update must not broadcast anything.
        state.outputs[0].apply_state_to_wayland();
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.wl_dones, dones_after_bind);
        assert_eq!(cli.wl_positions.len(), wl_pos_after_bind);
        assert_eq!(cli.xdg_positions.len(), xdg_pos_after_bind);
        assert_eq!(cli.wl_names, 1);
        assert_eq!(cli.wl_descriptions, 1);
        assert_eq!(cli.xdg_names, 1);
        assert_eq!(cli.xdg_descriptions, 1);

        // Changing location broadcasts position + done, never name/description.
        state.outputs[0].position = Point::new(100, 200);
        state.outputs[0].apply_state_to_wayland();
        pump(&mut display, &mut state, &conn, &mut eq, &mut cli);
        assert_eq!(cli.wl_dones, dones_after_bind + 1);
        assert_eq!(cli.wl_positions.last().copied(), Some((100, 200)));
        assert_eq!(cli.xdg_positions.last().copied(), Some((100, 200)));
        assert_eq!(cli.wl_names, 1);
        assert_eq!(cli.wl_descriptions, 1);
        assert_eq!(cli.xdg_names, 1);
        assert_eq!(cli.xdg_descriptions, 1);

        drop(wl_out);
        drop(cli);
        drop(qh);
        drop(eq);
        drop(conn);
        drop(dh);
        drop(state);
        drop(display);
    }
}
