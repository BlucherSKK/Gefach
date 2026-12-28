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
//! Taskbar and window protocols: wlr foreign toplevel, ext-workspace,
//! xdg-dialog, xdg-toplevel-icon, and xdg-foreign v1 and v2.

use std::collections::HashMap;

use wayland_protocols::ext::workspace::v1::server::{
    ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1, GroupCapabilities},
    ext_workspace_handle_v1::{
        self, ExtWorkspaceHandleV1, State as WsState, WorkspaceCapabilities,
    },
    ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
};
use wayland_protocols::xdg::dialog::v1::server::{
    xdg_dialog_v1::{self, XdgDialogV1},
    xdg_wm_dialog_v1::{self, XdgWmDialogV1},
};
use wayland_protocols::xdg::foreign::zv1::server::{
    zxdg_exported_v1::{self, ZxdgExportedV1},
    zxdg_exporter_v1::{self, ZxdgExporterV1},
    zxdg_imported_v1::{self, ZxdgImportedV1},
    zxdg_importer_v1::{self, ZxdgImporterV1},
};
use wayland_protocols::xdg::foreign::zv2::server::{
    zxdg_exported_v2::{self, ZxdgExportedV2},
    zxdg_exporter_v2::{self, ZxdgExporterV2},
    zxdg_imported_v2::{self, ZxdgImportedV2},
    zxdg_importer_v2::{self, ZxdgImporterV2},
};
use wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel;
use wayland_protocols::xdg::toplevel_icon::v1::server::{
    xdg_toplevel_icon_manager_v1::{self, XdgToplevelIconManagerV1},
    xdg_toplevel_icon_v1::{self, XdgToplevelIconV1},
};
use wayland_protocols_wlr::foreign_toplevel::v1::server::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_output::WlOutput;
use wayland_server::protocol::wl_shm::Format as ShmFormat;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::{GefachState, client_is_sandboxed};
use crate::types::next_serial;
use crate::wayland::shm::with_shm_buffer_contents;

struct ForeignClient {
    manager: ZwlrForeignToplevelManagerV1,
    stopped: bool,
    handles: HashMap<u64, ZwlrForeignToplevelHandleV1>,
    sent_title: HashMap<u64, String>,
    sent_app: HashMap<u64, String>,
    sent_state: HashMap<u64, Vec<u8>>,
    sent_outputs: HashMap<u64, Vec<WlOutput>>,
}

struct WsClient {
    manager: ExtWorkspaceManagerV1,
    group: ExtWorkspaceGroupHandleV1,
    spaces: Vec<ExtWorkspaceHandleV1>,
    names: Vec<String>,
    active: Option<usize>,
    stopped: bool,
    pending: Option<usize>,
}

struct Exported {
    handle: String,
    surface: WlSurface,
    v1: Vec<ZxdgExportedV1>,
    v2: Vec<ZxdgExportedV2>,
    imported_v1: Vec<ZxdgImportedV1>,
    imported_v2: Vec<ZxdgImportedV2>,
}

pub struct IconRecord {
    pub name: Option<String>,
    rgba: Option<(u32, u32, Vec<u8>)>,
    assigned: bool,
}

pub struct ShellState {
    foreign: Vec<ForeignClient>,
    workspaces: Vec<WsClient>,
    exports: Vec<Exported>,
    pub icons: HashMap<ObjectId, IconRecord>,
}

impl ShellState {
    pub fn new(display: &DisplayHandle) -> Self {
        let _ = display.create_global::<GefachState, ZwlrForeignToplevelManagerV1, ()>(3, ());
        let _ = display.create_global::<GefachState, ExtWorkspaceManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, XdgWmDialogV1, ()>(1, ());
        let _ = display.create_global::<GefachState, XdgToplevelIconManagerV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ZxdgExporterV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ZxdgImporterV1, ()>(1, ());
        let _ = display.create_global::<GefachState, ZxdgExporterV2, ()>(1, ());
        let _ = display.create_global::<GefachState, ZxdgImporterV2, ()>(1, ());
        Self {
            foreign: Vec::new(),
            workspaces: Vec::new(),
            exports: Vec::new(),
            icons: HashMap::new(),
        }
    }
}

fn state_bytes(maximized: bool, minimized: bool, activated: bool, fullscreen: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut push = |v: u32| bytes.extend_from_slice(&v.to_ne_bytes());
    if maximized {
        push(0);
    }
    if minimized {
        push(1);
    }
    if activated {
        push(2);
    }
    if fullscreen {
        push(3);
    }
    bytes
}

fn new_handle() -> String {
    format!("{:08x}{:08x}", next_serial(), next_serial())
}

fn set_parent(state: &mut GefachState, child: &WlSurface, parent: &WlSurface) {
    if let Some(idx) = state.view_index_by_surface(child) {
        state.views[idx].toplevel.inner.lock().unwrap().parent = Some(parent.clone());
    }
}

/// Push taskbar and workspace state to bound clients.
pub fn publish_desktop(state: &mut GefachState) {
    reap_exports(state);
    publish_foreign(state);
    publish_workspaces(state);
}

fn reap_exports(state: &mut GefachState) {
    let dead: Vec<usize> = state
        .labwc
        .shell
        .exports
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.surface.is_alive())
        .map(|(i, _)| i)
        .collect();
    for idx in dead.into_iter().rev() {
        let exp = state.labwc.shell.exports.remove(idx);
        for imported in exp.imported_v1 {
            if imported.is_alive() {
                imported.destroyed();
            }
        }
        for imported in exp.imported_v2 {
            if imported.is_alive() {
                imported.destroyed();
            }
        }
    }
}

fn publish_foreign(state: &mut GefachState) {
    let views: Vec<(u64, String, String, bool, bool, bool, bool)> = state
        .views
        .iter()
        .filter(|v| !v.skip_taskbar)
        .map(|v| {
            (
                v.id,
                v.title(),
                v.app_id(),
                v.maximized.is_both(),
                v.minimized,
                Some(v.id) == state.active_view_id,
                v.fullscreen,
            )
        })
        .collect();
    let outputs: Vec<(String, crate::wayland::output::OutputHandle)> =
        state.outputs.iter().map(|o| (o.name.clone(), o.output.clone())).collect();
    let view_outputs: Vec<(u64, Vec<usize>)> = state
        .views
        .iter()
        .map(|v| {
            let rect = v.client_geometry();
            let hits = state
                .outputs
                .iter()
                .enumerate()
                .filter(|(_, o)| {
                    let g = o.logical_geometry();
                    rect.loc.x < g.loc.x + g.size.w
                        && rect.loc.x + rect.size.w > g.loc.x
                        && rect.loc.y < g.loc.y + g.size.h
                        && rect.loc.y + rect.size.h > g.loc.y
                })
                .map(|(i, _)| i)
                .collect();
            (v.id, hits)
        })
        .collect();

    for client in &mut state.labwc.shell.foreign {
        if client.stopped || !client.manager.is_alive() {
            continue;
        }
        let Some(wl_client) = client.manager.client() else {
            continue;
        };
        let live: Vec<u64> = views.iter().map(|v| v.0).collect();
        let gone: Vec<u64> =
            client.handles.keys().copied().filter(|id| !live.contains(id)).collect();
        for id in gone {
            if let Some(handle) = client.handles.remove(&id) {
                if handle.is_alive() {
                    handle.closed();
                }
            }
            client.sent_title.remove(&id);
            client.sent_app.remove(&id);
            client.sent_state.remove(&id);
            client.sent_outputs.remove(&id);
        }
        for (id, title, app, max, min, active, fs) in &views {
            let handle = if let Some(existing) = client.handles.get(id).filter(|h| h.is_alive()) {
                existing.clone()
            } else {
                let Ok(handle) = wl_client
                    .create_resource::<ZwlrForeignToplevelHandleV1, u64, GefachState>(
                        &state.display_handle,
                        client.manager.version(),
                        *id,
                    )
                else {
                    continue;
                };
                client.manager.toplevel(&handle);
                client.handles.insert(*id, handle.clone());
                handle
            };
            let mut changed = !client.sent_title.contains_key(id);
            if client.sent_title.get(id) != Some(title) {
                handle.title(title.clone());
                client.sent_title.insert(*id, title.clone());
                changed = true;
            }
            if client.sent_app.get(id) != Some(app) {
                handle.app_id(app.clone());
                client.sent_app.insert(*id, app.clone());
                changed = true;
            }
            let bytes = state_bytes(*max, *min, *active, *fs);
            if client.sent_state.get(id) != Some(&bytes) {
                handle.state(bytes.clone());
                client.sent_state.insert(*id, bytes);
                changed = true;
            }
            let want: Vec<WlOutput> = view_outputs
                .iter()
                .find(|(vid, _)| vid == id)
                .map(|(_, idxs)| {
                    idxs.iter()
                        .filter_map(|i| outputs.get(*i))
                        .filter_map(|(_, out)| out.resource_for_client(&wl_client))
                        .collect()
                })
                .unwrap_or_default();
            let prev = client.sent_outputs.get(id).cloned().unwrap_or_default();
            for left in prev.iter().filter(|old| !want.iter().any(|w| w == *old)) {
                if left.is_alive() {
                    handle.output_leave(left);
                }
            }
            for entered in want.iter().filter(|w| !prev.iter().any(|old| old == *w)) {
                handle.output_enter(entered);
                changed = true;
            }
            if prev.iter().any(|old| !want.iter().any(|w| w == old)) {
                changed = true;
            }
            if changed {
                handle.done();
            }
            client.sent_outputs.insert(*id, want);
        }
    }
    state.labwc.shell.foreign.retain(|c| c.manager.is_alive());
}

fn publish_workspaces(state: &mut GefachState) {
    let names = state.workspaces.names.clone();
    let current = state.workspaces.current;
    let outputs: Vec<_> = state.outputs.iter().map(|o| o.output.clone()).collect();
    for client in &mut state.labwc.shell.workspaces {
        if client.stopped || !client.manager.is_alive() {
            continue;
        }
        let Some(wl_client) = client.manager.client() else {
            continue;
        };
        if client.names != names {
            for space in client.spaces.drain(..) {
                if space.is_alive() {
                    client.group.workspace_leave(&space);
                    space.removed();
                }
            }
            client.names = names.clone();
            client.active = None;
            for (idx, name) in names.iter().enumerate() {
                let Ok(space) = wl_client
                    .create_resource::<ExtWorkspaceHandleV1, usize, GefachState>(
                        &state.display_handle,
                        1,
                        idx,
                    )
                else {
                    continue;
                };
                client.manager.workspace(&space);
                space.id(format!("gefach-ws-{idx}"));
                space.name(name.clone());
                let coord = (idx as i32).to_ne_bytes().to_vec();
                space.coordinates(coord);
                let caps = WorkspaceCapabilities::Activate;
                space.capabilities(caps);
                let st = if idx == current {
                    WsState::Active
                } else {
                    WsState::empty()
                };
                space.state(st);
                client.group.workspace_enter(&space);
                client.spaces.push(space);
            }
            client.active = Some(current);
            client.manager.done();
        } else if client.active != Some(current) {
            for (idx, space) in client.spaces.iter().enumerate() {
                if space.is_alive() {
                    let st = if idx == current {
                        WsState::Active
                    } else {
                        WsState::empty()
                    };
                    space.state(st);
                }
            }
            client.active = Some(current);
            client.manager.done();
        }
        for out in &outputs {
            if let Some(wl) = out.resource_for_client(&wl_client) {
                let _ = wl;
            }
        }
    }
    state.labwc.shell.workspaces.retain(|c| c.manager.is_alive());
}

fn sandbox_can_view(client: Client) -> bool {
    !client_is_sandboxed(&client)
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        state.labwc.shell.foreign.push(ForeignClient {
            manager,
            stopped: false,
            handles: HashMap::new(),
            sent_title: HashMap::new(),
            sent_app: HashMap::new(),
            sent_state: HashMap::new(),
            sent_outputs: HashMap::new(),
        });
        publish_foreign(state);
    }

    fn can_view(client: Client, _: &()) -> bool {
        sandbox_can_view(client)
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            if let Some(client) =
                state.labwc.shell.foreign.iter_mut().find(|c| c.manager == *resource)
            {
                client.stopped = true;
            }
            resource.finished();
        }
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, u64> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        view_id: &u64,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let id = *view_id;
        match request {
            zwlr_foreign_toplevel_handle_v1::Request::Destroy => {
                for client in &mut state.labwc.shell.foreign {
                    client.handles.retain(|_, h| h != resource);
                }
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetMaximized => {
                state.set_view_maximized(id, true, true);
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetMaximized => {
                state.set_view_maximized(id, false, false);
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetMinimized => {
                state.execute_action(&crate::actions::Action::Iconify, Some(id));
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetMinimized => {
                if let Some(idx) = state.view_index_by_id(id) {
                    state.views[idx].minimized = false;
                    state.views[idx].mark_ssd_dirty();
                }
                state.activate_view(id);
            }
            zwlr_foreign_toplevel_handle_v1::Request::Activate {
                ..
            } => state.activate_view(id),
            zwlr_foreign_toplevel_handle_v1::Request::Close => {
                state.request_close(id, false);
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetFullscreen {
                ..
            } => {
                state.set_view_fullscreen(id, true);
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetFullscreen => {
                state.set_view_fullscreen(id, false);
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetRectangle {
                ..
            } => {}
            _ => {}
        }
        publish_foreign(state);
    }
}

impl GlobalDispatch<ExtWorkspaceManagerV1, ()> for GefachState {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        client: &Client,
        resource: New<ExtWorkspaceManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        let Ok(group) = client.create_resource::<ExtWorkspaceGroupHandleV1, (), GefachState>(
            &state.display_handle,
            1,
            (),
        ) else {
            return;
        };
        manager.workspace_group(&group);
        group.capabilities(GroupCapabilities::empty());
        for output in &state.outputs {
            if let Some(wl) = output.output.resource_for_client(client) {
                group.output_enter(&wl);
            }
        }
        let mut spaces = Vec::new();
        let names = state.workspaces.names.clone();
        let current = state.workspaces.current;
        for (idx, name) in names.iter().enumerate() {
            let Ok(space) = client.create_resource::<ExtWorkspaceHandleV1, usize, GefachState>(
                &state.display_handle,
                1,
                idx,
            ) else {
                continue;
            };
            manager.workspace(&space);
            space.id(format!("gefach-ws-{idx}"));
            space.name(name.clone());
            space.coordinates((idx as i32).to_ne_bytes().to_vec());
            space.capabilities(WorkspaceCapabilities::Activate);
            let st = if idx == current {
                WsState::Active
            } else {
                WsState::empty()
            };
            space.state(st);
            group.workspace_enter(&space);
            spaces.push(space);
        }
        manager.done();
        state.labwc.shell.workspaces.push(WsClient {
            manager,
            group,
            spaces,
            names,
            active: Some(current),
            stopped: false,
            pending: None,
        });
    }

    fn can_view(client: Client, _: &()) -> bool {
        sandbox_can_view(client)
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ExtWorkspaceManagerV1,
        request: ext_workspace_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_workspace_manager_v1::Request::Commit => {
                let pending = state
                    .labwc
                    .shell
                    .workspaces
                    .iter_mut()
                    .find(|c| c.manager == *resource)
                    .and_then(|c| c.pending.take());
                if let Some(idx) = pending {
                    let popup = state.rc.workspace_popup_time_ms;
                    let font_size = state.rc.font_osd.size + 2.0;
                    state.workspaces.switch_to(idx, popup, &state.theme, &state.font, font_size);
                    publish_workspaces(state);
                }
            }
            ext_workspace_manager_v1::Request::Stop => {
                if let Some(client) =
                    state.labwc.shell.workspaces.iter_mut().find(|c| c.manager == *resource)
                {
                    client.stopped = true;
                }
                resource.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ExtWorkspaceGroupHandleV1,
        _: ext_workspace_group_handle_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ExtWorkspaceHandleV1, usize> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ExtWorkspaceHandleV1,
        request: ext_workspace_handle_v1::Request,
        index: &usize,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let ext_workspace_handle_v1::Request::Activate = request {
            for client in &mut state.labwc.shell.workspaces {
                if client.spaces.iter().any(|s| s == resource) {
                    client.pending = Some(*index);
                }
            }
        }
    }
}

impl GlobalDispatch<XdgWmDialogV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgWmDialogV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgWmDialogV1, ()> for GefachState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &XdgWmDialogV1,
        request: xdg_wm_dialog_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let xdg_wm_dialog_v1::Request::GetXdgDialog {
            id,
            toplevel,
        } = request
        {
            data_init.init(id, toplevel);
        }
    }
}

impl Dispatch<XdgDialogV1, XdgToplevel> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgDialogV1,
        request: xdg_dialog_v1::Request,
        toplevel: &XdgToplevel,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let modal = matches!(request, xdg_dialog_v1::Request::SetModal);
        let Some(surface) = toplevel
            .data::<crate::wayland::xdg_shell::ToplevelHandle>()
            .and_then(|h| h.try_wl_surface())
        else {
            return;
        };
        if let Some(idx) = state.view_index_by_surface(&surface) {
            state.views[idx].modal = modal;
        }
    }
}

fn decode_icon(buffer: &WlBuffer) -> Option<(u32, u32, Vec<u8>)> {
    with_shm_buffer_contents(buffer, |bytes, spec| {
        if spec.width != spec.height || spec.width <= 0 {
            return None;
        }
        let w = spec.width as u32;
        let h = spec.height as u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * spec.stride as usize + x * 4;
                if i + 3 >= bytes.len() {
                    return None;
                }
                let (r, g, b, a) = match spec.format {
                    ShmFormat::Argb8888 => (bytes[i + 2], bytes[i + 1], bytes[i], bytes[i + 3]),
                    ShmFormat::Abgr8888 => (bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]),
                    ShmFormat::Xrgb8888 => (bytes[i + 2], bytes[i + 1], bytes[i], 255),
                    ShmFormat::Xbgr8888 => (bytes[i], bytes[i + 1], bytes[i + 2], 255),
                    _ => return None,
                };
                let af = u32::from(a);
                rgba.push(((u32::from(r) * af) / 255) as u8);
                rgba.push(((u32::from(g) * af) / 255) as u8);
                rgba.push(((u32::from(b) * af) / 255) as u8);
                rgba.push(a);
            }
        }
        Some(downscale_square(rgba, w, 64))
    })?
}

fn downscale_square(rgba: Vec<u8>, side: u32, cap: u32) -> (u32, u32, Vec<u8>) {
    if side <= cap || cap == 0 {
        return (side, side, rgba);
    }
    let mut out = vec![0u8; (cap * cap * 4) as usize];
    for y in 0..cap {
        let sy = (u64::from(y) * u64::from(side) / u64::from(cap)) as u32;
        for x in 0..cap {
            let sx = (u64::from(x) * u64::from(side) / u64::from(cap)) as u32;
            let si = ((sy * side + sx) * 4) as usize;
            let di = ((y * cap + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
        }
    }
    (cap, cap, out)
}

fn apply_icon(state: &mut GefachState, toplevel: &XdgToplevel, icon_id: Option<ObjectId>) {
    let Some(surface) = toplevel
        .data::<crate::wayland::xdg_shell::ToplevelHandle>()
        .and_then(|h| h.try_wl_surface())
    else {
        return;
    };
    let Some(idx) = state.view_index_by_surface(&surface) else {
        return;
    };
    let copied = icon_id.and_then(|id| {
        let record = state.labwc.shell.icons.get_mut(&id)?;
        record.assigned = true;
        Some((record.name.clone(), record.rgba.clone()))
    });
    if let Some((name, rgba)) = copied {
        state.views[idx].client_icon_name = name;
        state.views[idx].client_icon_rgba = rgba;
    } else {
        state.views[idx].client_icon_name = None;
        state.views[idx].client_icon_rgba = None;
    }
}

impl GlobalDispatch<XdgToplevelIconManagerV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgToplevelIconManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let mgr = data_init.init(resource, ());
        for size in [16, 24, 32, 48, 64] {
            mgr.icon_size(size);
        }
        mgr.done();
    }
}

impl Dispatch<XdgToplevelIconManagerV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgToplevelIconManagerV1,
        request: xdg_toplevel_icon_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_toplevel_icon_manager_v1::Request::Destroy => {}
            xdg_toplevel_icon_manager_v1::Request::CreateIcon {
                id,
            } => {
                let icon = data_init.init(id, ());
                state.labwc.shell.icons.insert(
                    icon.id(),
                    IconRecord {
                        name: None,
                        rgba: None,
                        assigned: false,
                    },
                );
            }
            xdg_toplevel_icon_manager_v1::Request::SetIcon {
                toplevel,
                icon,
            } => {
                let icon_id = icon.as_ref().map(|ic| ic.id());
                apply_icon(state, &toplevel, icon_id);
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgToplevelIconV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &XdgToplevelIconV1,
        request: xdg_toplevel_icon_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let id = resource.id();
        match request {
            xdg_toplevel_icon_v1::Request::Destroy => {
                state.labwc.shell.icons.remove(&id);
            }
            xdg_toplevel_icon_v1::Request::SetName {
                icon_name,
            } => {
                let Some(slot) = state.labwc.shell.icons.get_mut(&id) else {
                    return;
                };
                if slot.assigned {
                    resource.post_error(xdg_toplevel_icon_v1::Error::Immutable, "icon already set");
                    return;
                }
                slot.name = Some(icon_name);
            }
            xdg_toplevel_icon_v1::Request::AddBuffer {
                buffer,
                ..
            } => {
                let assigned = state.labwc.shell.icons.get(&id).is_some_and(|s| s.assigned);
                if assigned {
                    resource.post_error(xdg_toplevel_icon_v1::Error::Immutable, "icon already set");
                    return;
                }
                let Some(decoded) = decode_icon(&buffer) else {
                    resource.post_error(
                        xdg_toplevel_icon_v1::Error::InvalidBuffer,
                        "icon buffer must be a square shm image",
                    );
                    return;
                };
                if let Some(slot) = state.labwc.shell.icons.get_mut(&id) {
                    let replace = slot.rgba.as_ref().is_none_or(|prev| decoded.0 >= prev.0);
                    if replace {
                        slot.rgba = Some(decoded);
                    }
                }
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: wayland_server::backend::ClientId,
        resource: &XdgToplevelIconV1,
        _: &(),
    ) {
        state.labwc.shell.icons.remove(&resource.id());
    }
}

fn remember_export(state: &mut GefachState, surface: WlSurface, handle: String) -> usize {
    state.labwc.shell.exports.push(Exported {
        handle,
        surface,
        v1: Vec::new(),
        v2: Vec::new(),
        imported_v1: Vec::new(),
        imported_v2: Vec::new(),
    });
    state.labwc.shell.exports.len() - 1
}

impl GlobalDispatch<ZxdgExporterV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgExporterV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgExporterV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgExporterV1,
        request: zxdg_exporter_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_exporter_v1::Request::Destroy => {}
            zxdg_exporter_v1::Request::Export {
                id,
                surface,
            } => {
                let exported = data_init.init(id, ());
                let handle = new_handle();
                exported.handle(handle.clone());
                let idx = remember_export(state, surface, handle);
                state.labwc.shell.exports[idx].v1.push(exported);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgExportedV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgExportedV1,
        _: zxdg_exported_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        for exp in &mut state.labwc.shell.exports {
            exp.v1.retain(|e| e != resource);
        }
    }
}

impl GlobalDispatch<ZxdgImporterV1, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgImporterV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgImporterV1, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgImporterV1,
        request: zxdg_importer_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_importer_v1::Request::Destroy => {}
            zxdg_importer_v1::Request::Import {
                id,
                handle,
            } => {
                let imported = data_init.init(id, handle.clone());
                if let Some(exp) = state.labwc.shell.exports.iter_mut().find(|e| e.handle == handle)
                {
                    exp.imported_v1.push(imported);
                } else {
                    imported.destroyed();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgImportedV1, String> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgImportedV1,
        request: zxdg_imported_v1::Request,
        handle: &String,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_imported_v1::Request::Destroy => {
                for exp in &mut state.labwc.shell.exports {
                    exp.imported_v1.retain(|i| i != resource);
                }
            }
            zxdg_imported_v1::Request::SetParentOf {
                surface,
            } => {
                if let Some(parent) = state
                    .labwc
                    .shell
                    .exports
                    .iter()
                    .find(|e| &e.handle == handle)
                    .map(|e| e.surface.clone())
                {
                    set_parent(state, &surface, &parent);
                }
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<ZxdgExporterV2, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgExporterV2>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgExporterV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgExporterV2,
        request: zxdg_exporter_v2::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_exporter_v2::Request::Destroy => {}
            zxdg_exporter_v2::Request::ExportToplevel {
                id,
                surface,
            } => {
                let exported = data_init.init(id, ());
                let handle = new_handle();
                exported.handle(handle.clone());
                let idx = remember_export(state, surface, handle);
                state.labwc.shell.exports[idx].v2.push(exported);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgExportedV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgExportedV2,
        _: zxdg_exported_v2::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        for exp in &mut state.labwc.shell.exports {
            exp.v2.retain(|e| e != resource);
        }
    }
}

impl GlobalDispatch<ZxdgImporterV2, ()> for GefachState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgImporterV2>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgImporterV2, ()> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgImporterV2,
        request: zxdg_importer_v2::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_importer_v2::Request::Destroy => {}
            zxdg_importer_v2::Request::ImportToplevel {
                id,
                handle,
            } => {
                let imported = data_init.init(id, handle.clone());
                if let Some(exp) = state.labwc.shell.exports.iter_mut().find(|e| e.handle == handle)
                {
                    exp.imported_v2.push(imported);
                } else {
                    imported.destroyed();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgImportedV2, String> for GefachState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgImportedV2,
        request: zxdg_imported_v2::Request,
        handle: &String,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            zxdg_imported_v2::Request::Destroy => {
                for exp in &mut state.labwc.shell.exports {
                    exp.imported_v2.retain(|i| i != resource);
                }
            }
            zxdg_imported_v2::Request::SetParentOf {
                surface,
            } => {
                if let Some(parent) = state
                    .labwc
                    .shell
                    .exports
                    .iter()
                    .find(|e| &e.handle == handle)
                    .map(|e| e.surface.clone())
                {
                    set_parent(state, &surface, &parent);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod icon_cap_tests {
    use super::downscale_square;

    #[test]
    fn a_client_icon_above_64_is_stored_at_64() {
        let side = 128u32;
        let rgba = vec![9u8; (side * side * 4) as usize];
        let (w, h, out) = downscale_square(rgba, side, 64);
        assert_eq!((w, h, out.len()), (64, 64, 64 * 64 * 4));
        assert!(out.iter().all(|byte| *byte == 9));
    }
}
