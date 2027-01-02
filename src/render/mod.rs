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
//! Backend-agnostic render scene builder (back-to-front order) for GLES2 & Software renderers.

pub mod burn;
pub mod egl;
pub mod gles;
pub mod pool;
pub mod software;
mod splash;

use std::time::Instant;

use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::Layer;
use wayland_server::Resource;
use wayland_server::protocol::wl_shm::Format as ShmFormat;
use wayland_server::protocol::wl_surface::WlSurface;

use crate::state::GefachState;
use crate::theme::color::Rgba;
use crate::types::{Color32F, Logical, PixelBuffer, Point, Rectangle, Size};
use crate::view::View;
use crate::wayland::compositor::SurfaceData;
use crate::wayland::shm::BufferData;

#[derive(Debug, Clone)]
pub enum RenderItem {
    Solid {
        rect: Rectangle<i32, Logical>,
        color: Color32F,
    },
    Pixel {
        buffer: PixelBuffer,
        pos: Point<i32, Logical>,
        size: Size<i32, Logical>,
    },
    Surface {
        surface: WlSurface,
        pos: Point<i32, Logical>,
        size: Size<i32, Logical>,
        clip: Option<Rectangle<i32, Logical>>,
    },
    BurnWindow {
        burn_id: u64,
        owner: std::sync::Weak<()>,
        theme: burn::BurnMyWindowTheme,
        direction: burn::BurnDirection,
        progress: f32,
        seed: f32,
        origin: (f32, f32),
        window_rect: Rectangle<i32, Logical>,
        effect_rect: Rectangle<i32, Logical>,
        live_items: Vec<RenderItem>,
        snapshot: Option<std::sync::Arc<burn::BurnWindowSnapshot>>,
    },
}

#[inline]
fn intersects(a: Rectangle<i32, Logical>, b: Rectangle<i32, Logical>) -> bool {
    a.size.w > 0
        && a.size.h > 0
        && a.loc.x < b.loc.x + b.size.w
        && a.loc.x + a.size.w > b.loc.x
        && a.loc.y < b.loc.y + b.size.h
        && a.loc.y + a.size.h > b.loc.y
}

/// Window whose client buffer is omitted while `<core><disableFloatingRender>` is `yes`.
pub(crate) fn hides_dragged_content(
    enabled: bool,
    moving_id: Option<u64>,
    drag_id: Option<u64>,
    view_id: u64,
) -> bool {
    enabled && (Some(view_id) == moving_id || Some(view_id) == drag_id)
}

fn push_rect_outline(
    items: &mut Vec<RenderItem>,
    viewport: Rectangle<i32, Logical>,
    rect: Rectangle<i32, Logical>,
    thickness: i32,
    color: Color32F,
) {
    let t = thickness.max(1).min(rect.size.w).min(rect.size.h);
    if rect.size.w <= 0 || rect.size.h <= 0 || t <= 0 {
        return;
    }
    let x = rect.loc.x;
    let y = rect.loc.y;
    let w = rect.size.w;
    let h = rect.size.h;
    push_solid_culled(items, viewport, Rectangle::new(Point::new(x, y), Size::new(w, t)), color);
    push_solid_culled(
        items,
        viewport,
        Rectangle::new(Point::new(x, y + h - t), Size::new(w, t)),
        color,
    );
    push_solid_culled(items, viewport, Rectangle::new(Point::new(x, y), Size::new(t, h)), color);
    push_solid_culled(
        items,
        viewport,
        Rectangle::new(Point::new(x + w - t, y), Size::new(t, h)),
        color,
    );
}

#[inline]
fn push_solid_culled(
    items: &mut Vec<RenderItem>,
    viewport: Rectangle<i32, Logical>,
    rect: Rectangle<i32, Logical>,
    color: Color32F,
) {
    if intersects(rect, viewport) {
        items.push(RenderItem::Solid {
            rect,
            color,
        });
    }
}

#[inline]
fn push_pixel_culled(
    items: &mut Vec<RenderItem>,
    viewport: Rectangle<i32, Logical>,
    buffer: PixelBuffer,
    pos: Point<i32, Logical>,
    size: Size<i32, Logical>,
) {
    if intersects(Rectangle::new(pos, size), viewport) {
        items.push(RenderItem::Pixel {
            buffer,
            pos,
            size,
        });
    }
}

pub(crate) fn push_surface_tree(
    items: &mut Vec<RenderItem>,
    surface: &WlSurface,
    origin: Point<i32, Logical>,
) {
    push_surface_tree_culled(items, surface, origin, None, None);
}

fn push_surface_tree_culled(
    items: &mut Vec<RenderItem>,
    surface: &WlSurface,
    origin: Point<i32, Logical>,
    viewport: Option<Rectangle<i32, Logical>>,
    clip: Option<Rectangle<i32, Logical>>,
) {
    let Some(sd) = SurfaceData::of(surface) else {
        return;
    };
    let (size, below, above) = {
        let st = sd.inner.lock().unwrap();
        let sz = st.logical_size();
        if st.subsurfaces.is_empty() {
            (sz, Vec::new(), Vec::new())
        } else {
            let below_count = st.subsurfaces_below_count.min(st.subsurfaces.len());
            let mut below = Vec::with_capacity(below_count);
            let mut above = Vec::with_capacity(st.subsurfaces.len() - below_count);
            for (idx, s) in st.subsurfaces.iter().enumerate() {
                let Some(csd) = SurfaceData::of(s) else {
                    continue;
                };
                let pos = csd.inner.lock().unwrap().subsurface_pos;
                if idx < below_count {
                    below.push((s.clone(), pos));
                } else {
                    above.push((s.clone(), pos));
                }
            }
            (sz, below, above)
        }
    };
    for (sub, offset) in below {
        push_surface_tree_culled(
            items,
            &sub,
            Point::new(origin.x + offset.x, origin.y + offset.y),
            viewport,
            clip,
        );
    }
    if size.w > 0 && size.h > 0 {
        let rect = Rectangle::new(origin, size);
        let visible = viewport.is_none_or(|vp| intersects(rect, vp))
            && clip.is_none_or(|c| intersects(rect, c));
        if visible {
            items.push(RenderItem::Surface {
                surface: surface.clone(),
                pos: origin,
                size,
                clip,
            });
        }
    }
    for (sub, offset) in above {
        push_surface_tree_culled(
            items,
            &sub,
            Point::new(origin.x + offset.x, origin.y + offset.y),
            viewport,
            clip,
        );
    }
}

fn view_is_opaque_fullscreen_covering(
    view: &View,
    current_ws: usize,
    out_geo: Rectangle<i32, Logical>,
) -> bool {
    if !view.fullscreen || view.shaded || !view.is_visible_on_workspace(current_ws) {
        return false;
    }
    let Some(surface) = view.toplevel.try_wl_surface() else {
        return false;
    };
    let Some(sd) = SurfaceData::of(&surface) else {
        return false;
    };
    let (alpha, buf, surf_size, has_subs, stored_opaque) = {
        let st = sd.inner.lock().unwrap();
        (
            st.alpha,
            st.buffer.clone(),
            st.logical_size(),
            !st.subsurfaces.is_empty(),
            st.buffer_opaque,
        )
    };
    if alpha < 0.999 || has_subs {
        return false;
    }
    let opaque = if let Some(buf) = buf {
        match buf.data::<BufferData>() {
            Some(BufferData::Shm(spec)) => {
                matches!(spec.format, ShmFormat::Xrgb8888 | ShmFormat::Xbgr8888)
            }
            Some(BufferData::SinglePixel {
                a,
                ..
            }) => *a == u32::MAX,
            Some(BufferData::Dmabuf(d)) => {
                d.format == crate::types::Fourcc::XRGB8888.0
                    || d.format == crate::types::Fourcc::XBGR8888.0
            }
            None => false,
        }
    } else {
        stored_opaque
    };
    if !opaque {
        return false;
    }
    let win_geo = view.toplevel.geometry();
    let origin: Point<i32, Logical> =
        Point::new(view.location.x - win_geo.loc.x, view.location.y - win_geo.loc.y);
    origin.x <= out_geo.loc.x
        && origin.y <= out_geo.loc.y
        && origin.x + surf_size.w >= out_geo.loc.x + out_geo.size.w
        && origin.y + surf_size.h >= out_geo.loc.y + out_geo.size.h
}

/// Surfaces painted in this frame, in back-to-front order.
pub fn presented_surfaces(items: &[RenderItem]) -> Vec<WlSurface> {
    let mut out = Vec::new();
    collect_presented_surfaces(items, &mut out);
    out
}

fn collect_presented_surfaces(items: &[RenderItem], out: &mut Vec<WlSurface>) {
    for item in items {
        match item {
            RenderItem::Surface {
                surface,
                ..
            } => out.push(surface.clone()),
            RenderItem::BurnWindow {
                live_items,
                ..
            } => collect_presented_surfaces(live_items, out),
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_view_items(
    items: &mut Vec<RenderItem>,
    origin_offset: Point<i32, Logical>,
    viewport: Rectangle<i32, Logical>,
    view: &mut View,
    is_active: bool,
    hide_content: bool,
    pzdc: bool,
    theme: &crate::theme::Theme,
    rc: &crate::config::rcxml::RcXml,
    font: &crate::theme::font::FontRenderer,
) {
    let to_local = |pt: Point<i32, Logical>| -> Point<i32, Logical> {
        Point::new(pt.x - origin_offset.x, pt.y - origin_offset.y)
    };
    let view_loc = view.location;
    let shaded = view.shaded;
    let metrics = view.ssd_metrics(theme, rc);
    let mut client_clip_local: Option<Rectangle<i32, Logical>> = None;
    if let Some(bounds) = view.constrained_outer {
        let bounds_local = Rectangle::new(to_local(bounds.loc), bounds.size);
        if bounds_local.intersection(viewport).is_none() {
            return;
        }
        let client_clip_global = crate::view::snap::outer_to_client_rect(bounds, metrics);
        client_clip_local =
            Rectangle::new(to_local(client_clip_global.loc), client_clip_global.size)
                .intersection(viewport);
    }
    let client_size = view.display_client_size(theme, rc);
    let mut drew_frame = false;

    if pzdc {
        // PZDCguard degraded decorations: solid border + solid titlebar, no
        // shadows, rounded corners, gradients or per-window SSD textures.
        if metrics.border_width > 0 || metrics.titlebar_height > 0 {
            drew_frame = true;
            let outer = view.outer_geometry(theme, rc);
            let bw = metrics.border_width.max(0);
            let th = metrics.titlebar_height.max(0);
            let pzdc_wt = if is_active {
                &theme.active
            } else {
                &theme.inactive
            };
            let outer_local = Rectangle::new(to_local(outer.loc), outer.size);
            if bw > 0 {
                push_solid_culled(
                    items,
                    viewport,
                    outer_local,
                    pzdc_wt.border.primary_color().to_color32f(),
                );
            }
            if th > 0 {
                let title_rect = Rectangle::new(
                    Point::new(outer_local.loc.x + bw, outer_local.loc.y + bw),
                    Size::new((outer_local.size.w - bw * 2).max(1), th),
                );
                push_solid_culled(
                    items,
                    viewport,
                    title_rect,
                    pzdc_wt.title_bg.color.to_color32f(),
                );
            }
        }
    } else if let Some(ssd) = view.ensure_ssd_cache(is_active, theme, rc, font) {
        if let Some((ref buf, offset, sz)) = ssd.titlebar {
            drew_frame = true;
            push_pixel_culled(
                items,
                viewport,
                buf.clone(),
                to_local(Point::new(view_loc.x + offset.x, view_loc.y + offset.y)),
                sz,
            );
        }
        if !ssd.side_borders.is_empty() {
            drew_frame = true;
            for (buf, offset, sz) in &ssd.side_borders {
                push_pixel_culled(
                    items,
                    viewport,
                    buf.clone(),
                    to_local(Point::new(view_loc.x + offset.x, view_loc.y + offset.y)),
                    *sz,
                );
            }
        }
    }

    // Side and bottom borders are emitted as zero-texture Solid quads for plain colors.
    let wt = if is_active {
        &theme.active
    } else {
        &theme.inactive
    };
    if !pzdc
        && !shaded
        && metrics.border_width > 0
        && client_size.h > 0
        && !wt.border.needs_pixel_sides()
    {
        drew_frame = true;
        let bw = metrics.border_width;
        let outer_w = (client_size.w + bw * 2).max(1);
        let border_color = wt.border.primary_color().to_color32f();
        push_solid_culled(
            items,
            viewport,
            Rectangle::new(
                to_local(Point::new(view_loc.x - bw, view_loc.y)),
                Size::new(bw, client_size.h),
            ),
            border_color,
        );
        push_solid_culled(
            items,
            viewport,
            Rectangle::new(
                to_local(Point::new(view_loc.x + client_size.w, view_loc.y)),
                Size::new(bw, client_size.h),
            ),
            border_color,
        );
        push_solid_culled(
            items,
            viewport,
            Rectangle::new(
                to_local(Point::new(view_loc.x - bw, view_loc.y + client_size.h)),
                Size::new(outer_w, bw),
            ),
            border_color,
        );
    }

    // No server frame (client decorations or none): keep a hollow outline
    // so the dragged window does not disappear with its buffer.
    if hide_content && !drew_frame && !shaded && client_size.w > 0 && client_size.h > 0 {
        let color = wt.border.primary_color().to_color32f();
        push_rect_outline(
            items,
            viewport,
            Rectangle::new(to_local(view_loc), client_size),
            theme.border_width.max(1),
            color,
        );
    }

    if !shaded && !hide_content {
        if let Some(surface) = view.toplevel.try_wl_surface() {
            let win_geo = view.toplevel.geometry();
            let origin =
                to_local(Point::new(view_loc.x - win_geo.loc.x, view_loc.y - win_geo.loc.y));
            if view.constrained_outer.is_some() {
                if let Some(clip_rect) = client_clip_local {
                    push_surface_tree_culled(
                        items,
                        &surface,
                        origin,
                        Some(viewport),
                        Some(clip_rect),
                    );
                }
            } else {
                push_surface_tree_culled(items, &surface, origin, Some(viewport), None);
            }
        }
    }
}

fn push_dock_panels(
    items: &mut Vec<RenderItem>,
    state: &crate::state::GefachState,
    out_idx: usize,
    out_loc: Point<i32, Logical>,
    viewport: Rectangle<i32, Logical>,
    above_windows: bool,
) {
    let to_local = |pt: Point<i32, Logical>| Point::new(pt.x - out_loc.x, pt.y - out_loc.y);
    for (dock_idx, panel) in state.dockapps.panels.iter().enumerate() {
        if !panel.is_visible() {
            continue;
        }
        let drag = state.dock_drag.filter(|d| d.dock_idx == dock_idx);
        let draws_above = drag.is_some() || state.dock_draws_above(dock_idx);
        if draws_above != above_windows {
            continue;
        }
        let drag_offset = drag.map(|d| {
            let cur_x = state.cursor_pos.x.round() as i32;
            let cur_y = state.cursor_pos.y.round() as i32;
            (cur_x - d.start_cursor.x.round() as i32, cur_y - d.start_cursor.y.round() as i32)
        });
        for (buf, tile_rect) in panel.tile_buffers() {
            let draw_loc = match drag_offset {
                Some((dx, dy)) => Point::new(tile_rect.loc.x + dx, tile_rect.loc.y + dy),
                None if panel.output_index == out_idx => tile_rect.loc,
                None => continue,
            };
            push_pixel_culled(items, viewport, buf.clone(), to_local(draw_loc), tile_rect.size);
        }
    }
}

/// Build an ordered back-to-front list of `RenderItem`s in output-local logical coordinates.
pub fn collect_output_render_items(
    state: &mut GefachState,
    output_name: &str,
    show_cursor: bool,
) -> Vec<RenderItem> {
    if state.desktop_state_dirty {
        state.desktop_state_dirty = false;
        crate::protocols::shell::publish_desktop(state);
    }
    state.sync_pzdc_guard_request();
    if state.xwayland_sync_dirty {
        state.xwayland_sync_dirty = false;
        crate::xwayland::sync_views(state);
    }
    let mut items = Vec::new();
    let Some(out_idx) = state.outputs.iter().position(|o| o.name == output_name) else {
        return items;
    };
    let out_geo = state.outputs[out_idx].logical_geometry();
    let out_loc = out_geo.loc;
    let viewport = Rectangle::new(Point::new(0, 0), out_geo.size);

    let to_local = |pt: Point<i32, Logical>| -> Point<i32, Logical> {
        Point::new(pt.x - out_loc.x, pt.y - out_loc.y)
    };

    // 1. Session lock screen replaces everything below when active.
    if state.session_locked {
        if let Some(lock_surface) = state.lock_surfaces.get(output_name) {
            push_surface_tree_culled(
                &mut items,
                lock_surface.wl_surface(),
                Point::new(0, 0),
                Some(viewport),
                None,
            );
        }
        push_boot_splash(&mut items, state, viewport, out_geo.size);
        if show_cursor && !state.cursor_hidden {
            push_cursor(&mut items, state, out_loc, viewport);
        }
        return items;
    }

    let now = Instant::now();
    let current_ws = state.workspaces.current;
    let pzdc = state.pzdc_guard_active();
    let hide_floating = state.rc.disable_floating_render || pzdc;
    let moving_id = state.interactive_move.as_ref().map(|mv| mv.view_id);
    let drag_id = state.toplevel_drag_view;

    // Check if an opaque fullscreen view completely covers this output so occluded
    // background layers and views underneath can be skipped. A window drawn as a
    // frame only or currently playing an open burn animation does not cover what is behind it.
    let mut occluding: Option<(crate::view::StackingLayer, usize)> = None;
    for layer in [
        crate::view::StackingLayer::Top,
        crate::view::StackingLayer::Normal,
        crate::view::StackingLayer::Bottom,
    ] {
        if let Some(idx) = state
            .views
            .iter()
            .enumerate()
            .rev()
            .find(|(_, v)| {
                v.stacking == layer
                    && !hides_dragged_content(hide_floating, moving_id, drag_id, v.id)
                    && !state.has_live_burn_for_view(v.id, now)
                    && view_is_opaque_fullscreen_covering(v, current_ws, out_geo)
            })
            .map(|(i, _)| i)
        {
            occluding = Some((layer, idx));
            break;
        }
    }

    let push_layers = |items: &mut Vec<RenderItem>, target: Layer| {
        let layers = state.outputs[out_idx].layer_map.layers_on(target);
        for (ls, geo) in layers {
            push_surface_tree_culled(items, &ls.wl_surface(), geo.loc, Some(viewport), None);
        }
    };

    // 2. Background & Bottom layer-shell surfaces (skipped if covered by opaque fullscreen)
    if occluding.is_none() {
        push_layers(&mut items, Layer::Background);
        push_layers(&mut items, Layer::Bottom);
    }

    // 3. Snap preview overlay (below windows if configured)
    if !state.rc.snap_overlay_on_top {
        push_snap_preview(
            &mut items,
            &mut state.snap_preview,
            &state.rc,
            &state.theme,
            out_loc,
            viewport,
        );
    }

    // Dockapps under windows (below, or fullscreen-suppressed modes). A drag still paints above.
    if occluding.is_none() {
        push_dock_panels(&mut items, state, out_idx, out_loc, viewport, false);
    }

    // 4. Views (back-to-front: Bottom -> Normal -> Top) using split borrows (zero config clones!)
    let active_view_id = state.active_view_id;
    {
        let GefachState {
            views,
            burn_animations,
            theme,
            rc,
            font,
            ..
        } = state;
        for (layer_rank, layer) in [
            crate::view::StackingLayer::Bottom,
            crate::view::StackingLayer::Normal,
            crate::view::StackingLayer::Top,
        ]
        .into_iter()
        .enumerate()
        {
            let occ_rank = occluding.map(|(l, _)| match l {
                crate::view::StackingLayer::Bottom => 0,
                crate::view::StackingLayer::Normal => 1,
                crate::view::StackingLayer::Top => 2,
            });
            if let Some(or) = occ_rank {
                if layer_rank < or {
                    continue;
                }
            }
            for (idx, view) in views.iter_mut().enumerate() {
                if view.stacking != layer || !view.is_visible_on_workspace(current_ws) {
                    continue;
                }
                if let Some((occ_layer, occ_idx)) = occluding {
                    if layer == occ_layer && idx < occ_idx {
                        continue;
                    }
                }
                let is_active = Some(view.id) == active_view_id;
                let hide_content =
                    hides_dragged_content(hide_floating, moving_id, drag_id, view.id);
                let live_burn = if pzdc {
                    None
                } else {
                    burn_animations.iter_mut().find(|anim| {
                        matches!(anim.source, burn::BurnSource::LiveView(id) if id == view.id)
                            && !anim.is_finished(now)
                    })
                };
                if let Some(anim) = live_burn {
                    let capture_rect = view.damage_bounds(theme, rc);
                    if capture_rect.size.w > 0 && capture_rect.size.h > 0 {
                        anim.rect = capture_rect;
                        let padded_global = anim.padded_rect();
                        let window_rect =
                            Rectangle::new(to_local(capture_rect.loc), capture_rect.size);
                        let effect_rect =
                            Rectangle::new(to_local(padded_global.loc), padded_global.size);
                        if intersects(effect_rect, viewport) {
                            let mut live_items = Vec::new();
                            let cap_vp = Rectangle::new(Point::new(0, 0), capture_rect.size);
                            emit_view_items(
                                &mut live_items,
                                capture_rect.loc,
                                cap_vp,
                                view,
                                is_active,
                                hide_content,
                                pzdc,
                                theme,
                                rc,
                                font,
                            );
                            items.push(RenderItem::BurnWindow {
                                burn_id: anim.id,
                                owner: anim.owner_token(),
                                theme: anim.theme,
                                direction: anim.direction,
                                progress: anim.progress_at(now),
                                seed: anim.seed,
                                origin: anim.origin,
                                window_rect,
                                effect_rect,
                                live_items,
                                snapshot: None,
                            });
                        }
                        continue;
                    }
                }
                emit_view_items(
                    &mut items,
                    out_loc,
                    viewport,
                    view,
                    is_active,
                    hide_content,
                    pzdc,
                    theme,
                    rc,
                    font,
                );
            }

            // Closing burn-my-window animations stay on the layer where the window lived.
            for anim in burn_animations.iter() {
                if pzdc {
                    continue;
                }
                let burn::BurnSource::ClosedSnapshot(ref snap) = anim.source else {
                    continue;
                };
                if anim.stacking != layer
                    || !anim.is_visible_on_workspace(current_ws)
                    || anim.is_finished(now)
                {
                    continue;
                }
                let padded_global = anim.padded_rect();
                let window_rect = Rectangle::new(to_local(anim.rect.loc), anim.rect.size);
                let effect_rect = Rectangle::new(to_local(padded_global.loc), padded_global.size);
                if !intersects(effect_rect, viewport) {
                    continue;
                }
                items.push(RenderItem::BurnWindow {
                    burn_id: anim.id,
                    owner: anim.owner_token(),
                    theme: anim.theme,
                    direction: anim.direction,
                    progress: anim.progress_at(now),
                    seed: anim.seed,
                    origin: anim.origin,
                    window_rect,
                    effect_rect,
                    live_items: Vec::new(),
                    snapshot: Some(snap.clone()),
                });
            }
        }
    }

    // 5. XDG popups above all views (supports nested popups and xdg_surface geometry offsets)
    for popup in &state.xdg_shell_state.popups {
        if !popup.wl_surface.is_alive() {
            continue;
        }
        if let Some((_, surf_origin)) = state.popup_surface_origin(popup) {
            push_surface_tree_culled(
                &mut items,
                &popup.wl_surface,
                to_local(surf_origin),
                Some(viewport),
                None,
            );
        }
    }

    // 6. Top layer-shell surfaces (e.g. Waybar)
    push_layers(&mut items, Layer::Top);

    // 6b. Dockapps above windows (reserve, above, or unfocused fullscreen when scoped to focus).
    // Not gated by `occluding.is_none()` so focus-scoped docks remain above unfocused opaque fullscreen.
    push_dock_panels(&mut items, state, out_idx, out_loc, viewport, true);

    // Override-redirect X windows (menus, tooltips) sit above panels.
    crate::xwayland::push_unmanaged(&mut items, state, out_loc);

    // 7. Snap preview overlay (above windows if configured)
    if state.rc.snap_overlay_on_top {
        push_snap_preview(
            &mut items,
            &mut state.snap_preview,
            &state.rc,
            &state.theme,
            out_loc,
            viewport,
        );
    }

    // 8. Overlay layer-shell surfaces
    push_layers(&mut items, Layer::Overlay);

    // 9. Active server-side menu popup
    if let Some(ref menu) = state.open_menu {
        push_pixel_culled(
            &mut items,
            viewport,
            menu.buffer.clone(),
            to_local(menu.position),
            menu.size,
        );
    }

    // 10. Workspace switcher OSD
    if !pzdc {
        if let Some((ref buf, sz)) = state.workspaces.osd_buffer {
            let pos = Point::new((out_geo.size.w - sz.w) / 2, (out_geo.size.h - sz.h) / 2);
            push_pixel_culled(&mut items, viewport, buf.clone(), pos, sz);
        }
    }

    // 11. Window-switcher outline on every output the selected window intersects.
    push_switcher_outline(&mut items, state, out_loc, out_geo.size);

    // 12. Alt-Tab cycle OSD, then live thumbnails in the wells of style="thumbnail".
    if state.should_show_switcher_osd_on_output(out_idx) {
        let osd = state.cycle.as_ref().and_then(|cycle| {
            cycle.osd_buffer.as_ref().map(|(buf, sz)| {
                let pos = Point::new((out_geo.size.w - sz.w) / 2, (out_geo.size.h - sz.h) / 2);
                (
                    buf.clone(),
                    pos,
                    *sz,
                    if pzdc {
                        &[][..]
                    } else {
                        cycle.thumbs.as_slice()
                    },
                )
            })
        });
        if let Some((buf, pos, sz, thumbs)) = osd {
            push_pixel_culled(&mut items, viewport, buf, pos, sz);
            for slot in thumbs {
                push_switcher_thumbnail(&mut items, state, slot.view_id, pos, slot.rect);
            }
        }
    }

    // 13. ASCII donut until the first client buffer, then the drag icon and cursor.
    push_boot_splash(&mut items, state, viewport, out_geo.size);

    // 14. Drag-and-drop icon, then the software cursor above it.
    if let Some(icon) = state.data_device_state.drag_icon() {
        let (ox, oy) = SurfaceData::of(&icon)
            .map(|data| data.inner.lock().unwrap().buffer_origin)
            .unwrap_or((0, 0));
        let pos = Point::new(
            state.cursor_pos.x.round() as i32 + ox - out_loc.x,
            state.cursor_pos.y.round() as i32 + oy - out_loc.y,
        );
        push_surface_tree_culled(&mut items, &icon, pos, Some(viewport), None);
    }
    if show_cursor && !state.cursor_hidden {
        push_cursor(&mut items, state, out_loc, viewport);
    }
    if state.sync_pzdc_guard_request() {
        // An allocation failed while building this frame: enter PZDCguard and
        // schedule a redraw so the degraded scene is painted immediately.
        state.mark_all_outputs_dirty();
    }

    items
}

fn push_switcher_thumbnail(
    items: &mut Vec<RenderItem>,
    state: &GefachState,
    view_id: u64,
    osd_origin: Point<i32, Logical>,
    well: Rectangle<i32, Logical>,
) {
    let Some(view) = state.views.iter().find(|v| v.id == view_id) else {
        return;
    };
    let Some(surface) = view.toplevel.try_wl_surface() else {
        return;
    };
    let src = SurfaceData::logical_size(&surface);
    if src.w <= 0 || src.h <= 0 || well.size.w <= 0 || well.size.h <= 0 {
        return;
    }
    let fitted = fit_inside(
        src,
        Rectangle::new(Point::new(osd_origin.x + well.loc.x, osd_origin.y + well.loc.y), well.size),
    );
    items.push(RenderItem::Surface {
        surface,
        pos: fitted.loc,
        size: fitted.size,
        clip: None,
    });
}

fn fit_inside(src: Size<i32, Logical>, dst: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let scale = (dst.size.w as f64 / src.w as f64).min(dst.size.h as f64 / src.h as f64);
    let w = ((src.w as f64) * scale).round().max(1.0) as i32;
    let h = ((src.h as f64) * scale).round().max(1.0) as i32;
    Rectangle::new(
        Point::new(dst.loc.x + (dst.size.w - w) / 2, dst.loc.y + (dst.size.h - h) / 2),
        Size::new(w.min(dst.size.w).max(1), h.min(dst.size.h).max(1)),
    )
}

fn push_switcher_outline(
    items: &mut Vec<RenderItem>,
    state: &GefachState,
    out_loc: Point<i32, Logical>,
    out_size: Size<i32, Logical>,
) {
    if !state.rc.switcher_outlines {
        return;
    }
    let Some(cycle) = state.cycle.as_ref() else {
        return;
    };
    let Some(vid) = cycle.selected_view_id() else {
        return;
    };
    let Some(view) = state.views.iter().find(|v| v.id == vid && !v.minimized) else {
        return;
    };
    let outer = view.outer_geometry(&state.theme, &state.rc);
    let out_rect = Rectangle::new(out_loc, out_size);
    let Some(hit) = outer.intersection(out_rect) else {
        return;
    };
    let x = hit.loc.x - out_loc.x;
    let y = hit.loc.y - out_loc.y;
    let w = hit.size.w;
    let h = hit.size.h;
    if w <= 0 || h <= 0 {
        return;
    }
    let t = state.theme.osd_border_width.max(3).min(w).min(h);
    let color = state.theme.osd_border_color.to_color32f();
    items.push(RenderItem::Solid {
        rect: Rectangle::new(Point::new(x, y), Size::new(w, t)),
        color,
    });
    items.push(RenderItem::Solid {
        rect: Rectangle::new(Point::new(x, y + h - t), Size::new(w, t)),
        color,
    });
    items.push(RenderItem::Solid {
        rect: Rectangle::new(Point::new(x, y), Size::new(t, h)),
        color,
    });
    items.push(RenderItem::Solid {
        rect: Rectangle::new(Point::new(x + w - t, y), Size::new(t, h)),
        color,
    });
}

fn scene_has_client_buffer(items: &[RenderItem]) -> bool {
    items.iter().any(|item| match item {
        RenderItem::Surface {
            ..
        } => true,
        RenderItem::BurnWindow {
            live_items,
            ..
        } => scene_has_client_buffer(live_items),
        _ => false,
    })
}

/// Keep the spinning donut on the empty desktop. The first committed client
/// buffer (window, layer-shell, or lock surface) retires it for the session.
fn push_boot_splash(
    items: &mut Vec<RenderItem>,
    state: &mut GefachState,
    viewport: Rectangle<i32, Logical>,
    out_size: Size<i32, Logical>,
) {
    if !state.boot_splash || state.pzdc_guard_active() {
        return;
    }
    if scene_has_client_buffer(items) {
        state.boot_splash = false;
        crate::runtime::trim_heap();
        return;
    }
    let Some((buffer, pos, size)) =
        splash::donut_frame(&state.font, out_size.w, out_size.h, state.splash_a, state.splash_b)
    else {
        return;
    };
    push_pixel_culled(items, viewport, buffer, pos, size);
}

fn push_cursor(
    items: &mut Vec<RenderItem>,
    state: &mut GefachState,
    out_loc: Point<i32, Logical>,
    viewport: Rectangle<i32, Logical>,
) {
    let cursor_pos = state.cursor_pos;
    if state.cursor_from_client {
        match state.seat.pointer.client_cursor.clone() {
            crate::wayland::seat::ClientCursor::Hidden => return,
            crate::wayland::seat::ClientCursor::Surface {
                surface,
                hotspot_x,
                hotspot_y,
            } if surface.is_alive() => {
                let size = SurfaceData::logical_size(&surface);
                if size.w > 0 && size.h > 0 {
                    let pos = Point::new(
                        (cursor_pos.x - hotspot_x as f64).round() as i32 - out_loc.x,
                        (cursor_pos.y - hotspot_y as f64).round() as i32 - out_loc.y,
                    );
                    push_surface_tree_culled(items, &surface, pos, Some(viewport), None);
                }
                return;
            }
            crate::wayland::seat::ClientCursor::Icon(icon) => {
                push_theme_cursor(items, state, out_loc, viewport, cursor_pos, icon);
                return;
            }
            crate::wayland::seat::ClientCursor::Default
            | crate::wayland::seat::ClientCursor::Surface {
                ..
            } => {}
        }
    }
    push_theme_cursor(items, state, out_loc, viewport, cursor_pos, state.cursor_icon);
}

fn push_theme_cursor(
    items: &mut Vec<RenderItem>,
    state: &mut GefachState,
    out_loc: Point<i32, Logical>,
    viewport: Rectangle<i32, Logical>,
    cursor_pos: Point<f64, Logical>,
    icon: crate::types::CursorIcon,
) {
    let img = state.cursor_manager.get(icon);
    let draw_pt = Point::new(
        (cursor_pos.x - img.hotspot.x as f64).round() as i32 - out_loc.x,
        (cursor_pos.y - img.hotspot.y as f64).round() as i32 - out_loc.y,
    );
    push_pixel_culled(items, viewport, img.buffer.clone(), draw_pt, img.size);
}

fn push_snap_preview(
    items: &mut Vec<RenderItem>,
    snap_preview: &mut Option<crate::view::snap::SnapPreview>,
    rc: &crate::config::rcxml::RcXml,
    theme: &crate::theme::Theme,
    out_loc: Point<i32, Logical>,
    viewport: Rectangle<i32, Logical>,
) {
    let Some(preview) = *snap_preview else {
        return;
    };
    let (rect, alpha, animating) = preview.frame_at(Instant::now(), rc);
    let local_rect =
        Rectangle::new(Point::new(rect.loc.x - out_loc.x, rect.loc.y - out_loc.y), rect.size);
    if !intersects(local_rect, viewport) {
        return;
    }
    if !animating {
        if let Some(p) = snap_preview.as_mut() {
            p.animation_done = true;
        }
    }
    if alpha <= 0.001 {
        return;
    }
    let scale_color =
        |c: Color32F| Color32F::new(c.r * alpha, c.g * alpha, c.b * alpha, c.a * alpha);
    let border_col = scale_color(theme.snap_overlay_region_border_color.to_color32f());
    let fill_col = scale_color(Rgba::new(0x5e, 0x81, 0xac, 0x55).to_color32f());

    let rx = local_rect.loc.x;
    let ry = local_rect.loc.y;
    let rw = local_rect.size.w.max(1);
    let rh = local_rect.size.h.max(1);
    let bw = theme.snap_overlay_region_border_width.max(1).min(rw).min(rh);

    push_solid_culled(
        items,
        viewport,
        Rectangle::new(Point::new(rx, ry), Size::new(rw, rh)),
        fill_col,
    );
    push_solid_culled(
        items,
        viewport,
        Rectangle::new(Point::new(rx, ry), Size::new(rw, bw)),
        border_col,
    );
    if rh > bw {
        push_solid_culled(
            items,
            viewport,
            Rectangle::new(Point::new(rx, ry + rh - bw), Size::new(rw, bw)),
            border_col,
        );
    }
    let inner_h = (rh - bw * 2).max(0);
    if inner_h > 0 {
        push_solid_culled(
            items,
            viewport,
            Rectangle::new(Point::new(rx, ry + bw), Size::new(bw, inner_h)),
            border_col,
        );
        if rw > bw {
            push_solid_culled(
                items,
                viewport,
                Rectangle::new(Point::new(rx + rw - bw, ry + bw), Size::new(bw, inner_h)),
                border_col,
            );
        }
    }
}

/// Distinct, pleasant background color per monitor so multi-monitor layout is instantly obvious.
pub fn backdrop_color(output_index: usize) -> [f32; 4] {
    match output_index {
        0 => [0.16, 0.21, 0.29, 1.0],
        1 => [0.19, 0.16, 0.28, 1.0],
        2 => [0.14, 0.24, 0.22, 1.0],
        _ => [0.18, 0.20, 0.24, 1.0],
    }
}

#[cfg(test)]
mod tests {
    use super::hides_dragged_content;

    #[test]
    fn only_the_pointer_dragged_window_hides_its_buffer() {
        assert!(!hides_dragged_content(false, Some(1), Some(2), 1));
        assert!(hides_dragged_content(true, Some(1), None, 1));
        assert!(hides_dragged_content(true, None, Some(2), 2));
        assert!(!hides_dragged_content(true, Some(1), Some(2), 3));
        assert!(!hides_dragged_content(true, None, None, 1));
    }
}
