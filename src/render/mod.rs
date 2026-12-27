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

pub mod egl;
pub mod gles;
pub mod software;

use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::Layer;
use wayland_server::Resource;
use wayland_server::protocol::wl_surface::WlSurface;

use crate::state::GefachState;
use crate::theme::color::Rgba;
use crate::types::{Color32F, Logical, PixelBuffer, Point, Rectangle, Size};
use crate::wayland::compositor::SurfaceData;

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
    },
}

pub(crate) fn push_surface_tree(
    items: &mut Vec<RenderItem>,
    surface: &WlSurface,
    origin: Point<i32, Logical>,
) {
    let Some(sd) = SurfaceData::of(surface) else {
        return;
    };
    let (size, subs) = {
        let st = sd.inner.lock().unwrap();
        let children: Vec<(WlSurface, Point<i32, Logical>)> = st
            .subsurfaces
            .iter()
            .filter_map(|s| {
                let csd = SurfaceData::of(s)?;
                let pos = csd.inner.lock().unwrap().subsurface_pos;
                Some((s.clone(), pos))
            })
            .collect();
        (st.logical_size(), children)
    };
    if size.w > 0 && size.h > 0 {
        items.push(RenderItem::Surface {
            surface: surface.clone(),
            pos: origin,
            size,
        });
    }
    for (sub, offset) in subs {
        push_surface_tree(items, &sub, Point::new(origin.x + offset.x, origin.y + offset.y));
    }
}

/// Surfaces painted in this frame, in back-to-front order.
pub fn presented_surfaces(items: &[RenderItem]) -> Vec<WlSurface> {
    items
        .iter()
        .filter_map(|item| match item {
            RenderItem::Surface {
                surface,
                ..
            } => Some(surface.clone()),
            _ => None,
        })
        .collect()
}

/// Build an ordered back-to-front list of `RenderItem`s in output-local logical coordinates.
pub fn collect_output_render_items(
    state: &mut GefachState,
    output_name: &str,
    show_cursor: bool,
) -> Vec<RenderItem> {
    crate::protocols::shell::publish_desktop(state);
    crate::xwayland::sync_views(state);
    let mut items = Vec::new();
    let Some(out_idx) = state.outputs.iter().position(|o| o.name == output_name) else {
        return items;
    };
    let out_geo = state.outputs[out_idx].logical_geometry();
    let out_loc = out_geo.loc;

    let to_local = |pt: Point<i32, Logical>| -> Point<i32, Logical> {
        Point::new(pt.x - out_loc.x, pt.y - out_loc.y)
    };

    // 1. Session lock screen replaces everything below when active.
    if state.session_locked {
        if let Some(lock_surface) = state.lock_surfaces.get(output_name) {
            push_surface_tree(&mut items, lock_surface.wl_surface(), Point::new(0, 0));
        }
        if show_cursor && !state.cursor_hidden {
            push_cursor(&mut items, state, out_loc);
        }
        return items;
    }

    let push_layers = |items: &mut Vec<RenderItem>, target: Layer| {
        let layers = state.outputs[out_idx].layer_map.layers_on(target);
        for (ls, geo) in layers {
            push_surface_tree(items, &ls.wl_surface(), geo.loc);
        }
    };

    // 2. Background & Bottom layer-shell surfaces
    push_layers(&mut items, Layer::Background);
    push_layers(&mut items, Layer::Bottom);

    // 3. Snap preview overlay (below windows if configured)
    if !state.rc.snap_overlay_on_top {
        push_snap_preview(&mut items, state, out_loc);
    }

    // 4. Views (back-to-front: Bottom -> Normal -> Top)
    let active_view_id = state.active_view_id;
    let current_ws = state.workspaces.current;
    let font = state.font.clone();
    let theme = state.theme.clone();
    let rc = state.rc.clone();

    let mut order = Vec::new();
    for layer in [
        crate::view::StackingLayer::Bottom,
        crate::view::StackingLayer::Normal,
        crate::view::StackingLayer::Top,
    ] {
        for idx in 0..state.views.len() {
            let v = &state.views[idx];
            if v.stacking == layer && v.is_visible_on_workspace(current_ws) {
                order.push(idx);
            }
        }
    }

    for &idx in &order {
        let view = &mut state.views[idx];
        let is_active = Some(view.id) == active_view_id;
        let view_loc = view.location;
        let shaded = view.shaded;

        if let Some(ssd) = view.ensure_ssd_cache(is_active, &theme, &rc, &font) {
            if let Some((ref buf, offset, sz)) = ssd.titlebar {
                items.push(RenderItem::Pixel {
                    buffer: buf.clone(),
                    pos: to_local(Point::new(view_loc.x + offset.x, view_loc.y + offset.y)),
                    size: sz,
                });
            }
            if !shaded {
                for part in [&ssd.left_border, &ssd.right_border, &ssd.bottom_border] {
                    if let Some((buf, offset, sz)) = part {
                        items.push(RenderItem::Pixel {
                            buffer: buf.clone(),
                            pos: to_local(Point::new(view_loc.x + offset.x, view_loc.y + offset.y)),
                            size: *sz,
                        });
                    }
                }
            }
        }

        if !shaded {
            if let Some(surface) = view.toplevel.try_wl_surface() {
                let win_geo = view.toplevel.geometry();
                let origin =
                    to_local(Point::new(view_loc.x - win_geo.loc.x, view_loc.y - win_geo.loc.y));
                push_surface_tree(&mut items, &surface, origin);
            }
        }
    }

    // 5. XDG popups above all views (supports nested popups and xdg_surface geometry offsets)
    for popup in &state.xdg_shell_state.popups {
        if !popup.wl_surface.is_alive() {
            continue;
        }
        if let Some((_, surf_origin)) = state.popup_surface_origin(popup) {
            push_surface_tree(&mut items, &popup.wl_surface, to_local(surf_origin));
        }
    }

    // 6. Top layer-shell surfaces (e.g. Waybar)
    push_layers(&mut items, Layer::Top);

    // Override-redirect X windows (menus, tooltips) sit above panels.
    crate::xwayland::push_unmanaged(&mut items, state, out_loc);

    // 7. Snap preview overlay (above windows if configured)
    if state.rc.snap_overlay_on_top {
        push_snap_preview(&mut items, state, out_loc);
    }

    // 8. Overlay layer-shell surfaces
    push_layers(&mut items, Layer::Overlay);

    // 9. Active server-side menu popup
    if let Some(ref menu) = state.open_menu {
        items.push(RenderItem::Pixel {
            buffer: menu.buffer.clone(),
            pos: to_local(menu.position),
            size: menu.size,
        });
    }

    // 10. Workspace switcher OSD
    if let Some((ref buf, sz)) = state.workspaces.osd_buffer {
        let pos = Point::new((out_geo.size.w - sz.w) / 2, (out_geo.size.h - sz.h) / 2);
        items.push(RenderItem::Pixel {
            buffer: buf.clone(),
            pos,
            size: sz,
        });
    }

    // 11. Window-switcher outline on every output the selected window intersects.
    push_switcher_outline(&mut items, state, out_loc, out_geo.size);

    // 12. Alt-Tab cycle OSD, then live thumbnails in the wells of style="thumbnail".
    if state.should_show_switcher_osd_on_output(out_idx) {
        let osd = state.cycle.as_ref().and_then(|cycle| {
            cycle.osd_buffer.as_ref().map(|(buf, sz)| {
                let pos = Point::new((out_geo.size.w - sz.w) / 2, (out_geo.size.h - sz.h) / 2);
                (buf.clone(), pos, *sz, cycle.thumbs.clone())
            })
        });
        if let Some((buf, pos, sz, thumbs)) = osd {
            items.push(RenderItem::Pixel {
                buffer: buf,
                pos,
                size: sz,
            });
            for slot in thumbs {
                push_switcher_thumbnail(&mut items, state, slot.view_id, pos, slot.rect);
            }
        }
    }

    // 13. Drag-and-drop icon, then the software cursor above it.
    if let Some(icon) = state.data_device_state.drag_icon() {
        let (ox, oy) = SurfaceData::of(&icon)
            .map(|data| data.inner.lock().unwrap().buffer_origin)
            .unwrap_or((0, 0));
        let pos = Point::new(
            state.cursor_pos.x.round() as i32 + ox - out_loc.x,
            state.cursor_pos.y.round() as i32 + oy - out_loc.y,
        );
        push_surface_tree(&mut items, &icon, pos);
    }
    if show_cursor && !state.cursor_hidden {
        push_cursor(&mut items, state, out_loc);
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

fn push_cursor(items: &mut Vec<RenderItem>, state: &mut GefachState, out_loc: Point<i32, Logical>) {
    let cursor_pos = state.cursor_pos;
    let icon = state.cursor_icon;
    let img = state.cursor_manager.get(icon).clone();
    let draw_pt = Point::new(
        (cursor_pos.x - img.hotspot.x as f64).round() as i32 - out_loc.x,
        (cursor_pos.y - img.hotspot.y as f64).round() as i32 - out_loc.y,
    );
    items.push(RenderItem::Pixel {
        buffer: img.buffer,
        pos: draw_pt,
        size: img.size,
    });
}

fn push_snap_preview(
    items: &mut Vec<RenderItem>,
    state: &GefachState,
    out_loc: Point<i32, Logical>,
) {
    let Some(rect) = state.snap_preview else {
        return;
    };
    let bw = state.theme.snap_overlay_region_border_width.max(1);
    let border_col = state.theme.snap_overlay_region_border_color.to_color32f();
    let fill_col = Rgba::new(0x5e, 0x81, 0xac, 0x55).to_color32f();

    let rx = rect.loc.x - out_loc.x;
    let ry = rect.loc.y - out_loc.y;
    let rw = rect.size.w.max(1);
    let rh = rect.size.h.max(1);

    items.push(RenderItem::Solid {
        rect: Rectangle::new(Point::new(rx, ry), Size::new(rw, rh)),
        color: fill_col,
    });
    for b in [
        Rectangle::new(Point::new(rx, ry), Size::new(rw, bw)),
        Rectangle::new(Point::new(rx, ry + rh - bw), Size::new(rw, bw)),
        Rectangle::new(Point::new(rx, ry), Size::new(bw, rh)),
        Rectangle::new(Point::new(rx + rw - bw, ry), Size::new(bw, rh)),
    ] {
        items.push(RenderItem::Solid {
            rect: b,
            color: border_col,
        });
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
