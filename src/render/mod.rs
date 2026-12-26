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
//! Compositor render element tree for multi-output rendering (GLES + Pixman compatible).

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::{AsRenderElements, Kind};
use smithay::backend::renderer::{ImportAll, ImportMem, Renderer, Texture};
use smithay::desktop::{LayerSurface, layer_map_for_output};
use smithay::output::Output;
use smithay::render_elements;
use smithay::utils::{Logical, Physical, Point, Scale};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::state::GefachState;
use crate::theme::color::Rgba;

render_elements! {
    pub GefachRenderElement<R> where R: ImportAll + ImportMem;
    Surface=WaylandSurfaceRenderElement<R>,
    Memory=MemoryRenderBufferRenderElement<R>,
    Solid=SolidColorRenderElement,
}

/// Build the ordered list of render elements (front-to-back as Smithay expects) for `output`.
pub fn collect_output_elements<R>(
    state: &mut GefachState,
    renderer: &mut R,
    output: &Output,
    show_cursor: bool,
) -> Vec<GefachRenderElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Texture + Clone + Send + 'static,
{
    let mut elements: Vec<GefachRenderElement<R>> = Vec::new();
    let scale = Scale::from(output.current_scale().fractional_scale());
    let output_name = output.name();

    let Some(out_idx) = state.outputs.iter().position(|o| o.name == output_name) else {
        return elements;
    };
    let out_geo = state.outputs[out_idx].logical_geometry();
    let out_loc = out_geo.loc;

    let to_physical = |pt: Point<i32, Logical>| -> Point<i32, Physical> {
        Point::from((pt.x - out_loc.x, pt.y - out_loc.y)).to_physical_precise_round(scale)
    };
    let to_physical_f64 = |pt: Point<f64, Logical>| -> Point<i32, Physical> {
        Point::from((pt.x - out_loc.x as f64, pt.y - out_loc.y as f64))
            .to_physical_precise_round(scale)
    };

    // 1. Software cursor (always topmost so rotated outputs rotate cursor correctly).
    if show_cursor && !state.cursor_hidden {
        let cursor_pos = state.cursor_pos;
        let icon = state.cursor_icon;
        let img = state.cursor_manager.get(icon).clone();
        let draw_pt =
            Point::from((cursor_pos.x - img.hotspot.x as f64, cursor_pos.y - img.hotspot.y as f64));
        if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            to_physical_f64(draw_pt).to_f64(),
            &img.buffer,
            None,
            None,
            None,
            Kind::Cursor,
        ) {
            elements.push(elem.into());
        }
    }

    // 2. Session lock surface (when locked, hides everything else below).
    if state.session_locked {
        if let Some(lock_surface) = state.lock_surfaces.get(&output_name) {
            let loc = Point::from((0, 0));
            let elems: Vec<WaylandSurfaceRenderElement<R>> =
                smithay::backend::renderer::element::surface::render_elements_from_surface_tree(
                    renderer,
                    lock_surface.wl_surface(),
                    loc,
                    scale,
                    1.0,
                    Kind::Unspecified,
                );
            elements.extend(elems.into_iter().map(Into::into));
        }
        return elements;
    }

    // 3. Alt-Tab window cycle OSD (centered on output).
    if let Some(ref cycle) = state.cycle {
        if let Some((ref buf, sz)) = cycle.osd_buffer {
            let pos = Point::from((
                out_geo.loc.x + (out_geo.size.w - sz.w) / 2,
                out_geo.loc.y + (out_geo.size.h - sz.h) / 2,
            ));
            if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                to_physical(pos).to_f64(),
                buf,
                None,
                None,
                None,
                Kind::Unspecified,
            ) {
                elements.push(elem.into());
            }
        }
    }

    // 4. Workspace switcher OSD (centered on output).
    if let Some((ref buf, sz)) = state.workspaces.osd_buffer {
        let pos = Point::from((
            out_geo.loc.x + (out_geo.size.w - sz.w) / 2,
            out_geo.loc.y + (out_geo.size.h - sz.h) / 2,
        ));
        if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            to_physical(pos).to_f64(),
            buf,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            elements.push(elem.into());
        }
    }

    // 5. Active server-side menu popup.
    if let Some(ref menu) = state.open_menu {
        if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            to_physical(menu.position).to_f64(),
            &menu.buffer,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            elements.push(elem.into());
        }
    }

    // Helper for layer-shell surfaces on this output.
    let push_layers =
        |elements: &mut Vec<GefachRenderElement<R>>, renderer: &mut R, target_layer: Layer| {
            let layer_map = layer_map_for_output(output);
            let surfaces: Vec<(&LayerSurface, smithay::utils::Rectangle<i32, Logical>)> = layer_map
                .layers_on(target_layer)
                .rev()
                .filter_map(|ls| {
                    let geo = layer_map.layer_geometry(ls)?;
                    Some((ls, geo))
                })
                .collect();
            for (ls, geo) in surfaces {
                let loc = geo.loc.to_physical_precise_round(scale);
                let elems: Vec<WaylandSurfaceRenderElement<R>> =
                    smithay::backend::renderer::element::surface::render_elements_from_surface_tree(
                        renderer,
                        ls.wl_surface(),
                        loc,
                        scale,
                        1.0,
                        Kind::Unspecified,
                    );
                elements.extend(elems.into_iter().map(Into::into));
            }
        };

    // 6. Layer-shell Overlay
    push_layers(&mut elements, renderer, Layer::Overlay);

    // 7. Snap preview overlay (if configured above windows)
    if state.rc.snap_overlay_on_top {
        push_snap_preview(&mut elements, state, out_loc, scale);
    }

    // 8. Layer-shell Top
    push_layers(&mut elements, renderer, Layer::Top);

    // 9. Views on current workspace (front-to-back: Top -> Normal -> Bottom)
    let active_view_id = state.active_view_id;
    let current_ws = state.workspaces.current;
    let show_desktop = state.workspaces.show_desktop;
    let font = state.font.clone();
    let theme = state.theme.clone();
    let rc = state.rc.clone();

    // Ordered front-to-back indices
    let mut order: Vec<usize> = Vec::new();
    for layer in [
        crate::view::StackingLayer::Top,
        crate::view::StackingLayer::Normal,
        crate::view::StackingLayer::Bottom,
    ] {
        for idx in (0..state.views.len()).rev() {
            let v = &state.views[idx];
            if v.stacking == layer && v.is_visible_on_workspace(current_ws, show_desktop) {
                order.push(idx);
            }
        }
    }

    // First pass: render XDG popups above all views
    for &idx in &order {
        let view = &state.views[idx];
        let geo = view.client_geometry();
        let popup_elems: Vec<WaylandSurfaceRenderElement<R>> =
            smithay::desktop::PopupManager::popups_for_surface(
                view.window.toplevel().unwrap().wl_surface(),
            )
            .flat_map(|(popup, popup_offset)| {
                let loc = to_physical(Point::from((
                    geo.loc.x + popup_offset.x,
                    geo.loc.y + popup_offset.y,
                )));
                smithay::backend::renderer::element::surface::render_elements_from_surface_tree(
                    renderer,
                    popup.wl_surface(),
                    loc,
                    scale,
                    1.0,
                    Kind::Unspecified,
                )
            })
            .collect();
        elements.extend(popup_elems.into_iter().map(Into::into));
    }

    // Second pass: views (client surface + SSD frame)
    for idx in order {
        let view = &mut state.views[idx];
        let is_active = Some(view.id) == active_view_id;
        let view_loc = view.location;
        let shaded = view.shaded;

        // SSD titlebar + borders
        if let Some(ssd) = view.ensure_ssd_cache(is_active, &theme, &rc, &font) {
            if let Some((ref buf, offset, _)) = ssd.titlebar {
                let p = to_physical(Point::from((view_loc.x + offset.x, view_loc.y + offset.y)));
                if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    p.to_f64(),
                    buf,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    elements.push(elem.into());
                }
            }
            if !shaded {
                for part in [&ssd.left_border, &ssd.right_border, &ssd.bottom_border] {
                    if let Some((buf, offset, _)) = part {
                        let p = to_physical(Point::from((
                            view_loc.x + offset.x,
                            view_loc.y + offset.y,
                        )));
                        if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                            renderer,
                            p.to_f64(),
                            buf,
                            None,
                            None,
                            None,
                            Kind::Unspecified,
                        ) {
                            elements.push(elem.into());
                        }
                    }
                }
            }
        }

        // Client surface tree (hidden if shaded)
        if !shaded {
            let win_geo = view.window.geometry();
            let surface_origin =
                Point::from((view_loc.x - win_geo.loc.x, view_loc.y - win_geo.loc.y));
            let loc = to_physical(surface_origin);
            let win_elems: Vec<WaylandSurfaceRenderElement<R>> =
                view.window.render_elements(renderer, loc, scale, 1.0);
            elements.extend(win_elems.into_iter().map(Into::into));
        }
    }

    // 10. Snap preview overlay (if below windows)
    if !state.rc.snap_overlay_on_top {
        push_snap_preview(&mut elements, state, out_loc, scale);
    }

    // 11. Layer-shell Bottom & Background
    push_layers(&mut elements, renderer, Layer::Bottom);
    push_layers(&mut elements, renderer, Layer::Background);

    elements
}

fn push_snap_preview<R>(
    elements: &mut Vec<GefachRenderElement<R>>,
    state: &GefachState,
    out_loc: Point<i32, Logical>,
    scale: Scale<f64>,
) where
    R: Renderer + ImportAll + ImportMem,
{
    if let Some(rect) = state.snap_preview {
        let loc = Point::from((rect.loc.x - out_loc.x, rect.loc.y - out_loc.y))
            .to_physical_precise_round(scale);
        let size = rect.size.to_physical_precise_round(scale);
        let color = state.theme.snap_overlay_edge_bg_color.to_color32f();
        let elem = SolidColorRenderElement::new(
            smithay::backend::renderer::element::Id::new(),
            smithay::utils::Rectangle::new(loc, size),
            0,
            color,
            Kind::Unspecified,
        );
        elements.push(elem.into());
    }
}

/// Default backdrop clear color for an output (subtle slate tones distinguish outputs visually).
pub fn backdrop_color(output_index: usize) -> [f32; 4] {
    let rgba = match output_index % 3 {
        0 => Rgba::rgb(0x28, 0x33, 0x42), // Primary: deep slate blue
        1 => Rgba::rgb(0x24, 0x38, 0x34), // Left: deep teal-slate
        _ => Rgba::rgb(0x36, 0x2c, 0x40), // Right: deep plum-slate
    };
    let c = rgba.to_color32f();
    [c.r(), c.g(), c.b(), 1.0]
}
