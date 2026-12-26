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
//! Server-side window decorations (SSD): geometry, hit-testing, and `tiny-skia` rendering.

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::{Logical, Point, Rectangle, Size, Transform};
use tiny_skia::Pixmap;

use crate::config::mousebind::MouseContext;
use crate::config::rcxml::{RcXml, TitlebarButton};
use crate::theme::Theme;
use crate::theme::font::FontRenderer;
use crate::theme::render::{
    draw_titlebar_button_icon, fill_rect, fill_rounded_rect, pixmap_to_argb8888, stroke_rect,
    title_bg_paint,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    None,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl ResizeEdge {
    pub fn to_mouse_context(self) -> MouseContext {
        match self {
            Self::Top => MouseContext::Top,
            Self::Bottom => MouseContext::Bottom,
            Self::Left => MouseContext::Left,
            Self::Right => MouseContext::Right,
            Self::TopLeft => MouseContext::TLCorner,
            Self::TopRight => MouseContext::TRCorner,
            Self::BottomLeft => MouseContext::BLCorner,
            Self::BottomRight => MouseContext::BRCorner,
            Self::None => MouseContext::Border,
        }
    }

    pub fn has_left(self) -> bool {
        matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft)
    }

    pub fn has_right(self) -> bool {
        matches!(self, Self::Right | Self::TopRight | Self::BottomRight)
    }

    pub fn has_top(self) -> bool {
        matches!(self, Self::Top | Self::TopLeft | Self::TopRight)
    }

    pub fn has_bottom(self) -> bool {
        matches!(self, Self::Bottom | Self::BottomLeft | Self::BottomRight)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SsdPart {
    Client,
    Title,
    Titlebar,
    Button(TitlebarButton),
    Border(ResizeEdge),
}

impl SsdPart {
    pub fn to_mouse_context(self) -> MouseContext {
        match self {
            Self::Client => MouseContext::Client,
            Self::Title => MouseContext::Title,
            Self::Titlebar => MouseContext::Titlebar,
            Self::Button(TitlebarButton::Close) => MouseContext::Close,
            Self::Button(TitlebarButton::Maximize) => MouseContext::Maximize,
            Self::Button(TitlebarButton::Iconify) => MouseContext::Iconify,
            Self::Button(TitlebarButton::WindowMenu) => MouseContext::WindowMenu,
            Self::Button(TitlebarButton::Shade) => MouseContext::Shade,
            Self::Button(TitlebarButton::AllDesktops) => MouseContext::AllDesktops,
            Self::Border(edge) => edge.to_mouse_context(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SsdMetrics {
    pub border_width: i32,
    pub titlebar_height: i32,
    pub hit_margin: i32,
    pub corner_range: i32,
}

impl SsdMetrics {
    pub fn compute(ssd_enabled: bool, show_titlebar: bool, theme: &Theme, rc: &RcXml) -> Self {
        if !ssd_enabled {
            return Self {
                border_width: 0,
                titlebar_height: 0,
                hit_margin: 0,
                corner_range: 0,
            };
        }
        let border_width = theme.border_width.max(0);
        let titlebar_height = if show_titlebar {
            theme.titlebar_height
        } else {
            0
        };
        let hit_margin = rc.resize_minimum_area.max(border_width);
        let corner_range = rc.resize_corner_range.unwrap_or((titlebar_height / 2).max(12));
        Self {
            border_width,
            titlebar_height,
            hit_margin,
            corner_range,
        }
    }

    /// Convert a client-content geometry rectangle into the outer frame rectangle.
    pub fn outer_rect(&self, client: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        Rectangle::new(
            Point::from((
                client.loc.x - self.border_width,
                client.loc.y - self.border_width - self.titlebar_height,
            )),
            Size::from((
                client.size.w + self.border_width * 2,
                client.size.h + self.border_width * 2 + self.titlebar_height,
            )),
        )
    }

    /// Convert an outer frame rectangle (including invisible resize margin) for hit-testing.
    pub fn hit_rect(&self, client: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        let pad = self.hit_margin.max(self.border_width);
        Rectangle::new(
            Point::from((client.loc.x - pad, client.loc.y - pad - self.titlebar_height)),
            Size::from((client.size.w + pad * 2, client.size.h + pad * 2 + self.titlebar_height)),
        )
    }
}

#[derive(Debug, Clone)]
struct ButtonRect {
    kind: TitlebarButton,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

fn layout_buttons(frame_w: i32, metrics: SsdMetrics, theme: &Theme, rc: &RcXml) -> Vec<ButtonRect> {
    if metrics.titlebar_height <= 0 {
        return Vec::new();
    }
    let bw = theme.window_button_width;
    let bh = theme.window_button_height.min(metrics.titlebar_height);
    let spacing = theme.window_button_spacing;
    let pad_x = theme.titlebar_padding_width;
    let by = metrics.border_width + ((metrics.titlebar_height - bh) / 2).max(0);

    let mut out = Vec::new();

    // Left buttons
    let mut lx = metrics.border_width + pad_x;
    for &btn in &rc.title_buttons_left {
        out.push(ButtonRect {
            kind: btn,
            x: lx,
            y: by,
            w: bw,
            h: bh,
        });
        lx += bw + spacing;
    }

    // Right buttons (ordered left-to-right from the right edge)
    let mut rx = frame_w - metrics.border_width - pad_x;
    for &btn in rc.title_buttons_right.iter().rev() {
        rx -= bw;
        out.push(ButtonRect {
            kind: btn,
            x: rx,
            y: by,
            w: bw,
            h: bh,
        });
        rx -= spacing;
    }

    out
}

/// Hit-test a logical point against a decorated view's client geometry.
pub fn hit_test_ssd(
    pt: Point<f64, Logical>,
    client: Rectangle<i32, Logical>,
    shaded: bool,
    metrics: SsdMetrics,
    theme: &Theme,
    rc: &RcXml,
) -> Option<SsdPart> {
    let client_h = if shaded {
        0
    } else {
        client.size.h
    };
    let effective_client = Rectangle::new(client.loc, Size::from((client.size.w, client_h)));
    let outer = metrics.outer_rect(effective_client);
    let hit = metrics.hit_rect(effective_client);

    if pt.x < hit.loc.x as f64
        || pt.y < hit.loc.y as f64
        || pt.x >= (hit.loc.x + hit.size.w) as f64
        || pt.y >= (hit.loc.y + hit.size.h) as f64
    {
        return None;
    }

    // Inside client content area?
    if !shaded
        && pt.x >= effective_client.loc.x as f64
        && pt.y >= effective_client.loc.y as f64
        && pt.x < (effective_client.loc.x + effective_client.size.w) as f64
        && pt.y < (effective_client.loc.y + effective_client.size.h) as f64
    {
        return Some(SsdPart::Client);
    }

    // Inside titlebar region (below outer top border, above client)?
    let local_x = pt.x - outer.loc.x as f64;
    let local_y = pt.y - outer.loc.y as f64;
    if metrics.titlebar_height > 0
        && local_x >= metrics.border_width as f64
        && local_x < (outer.size.w - metrics.border_width) as f64
        && local_y >= metrics.border_width as f64
        && local_y < (metrics.border_width + metrics.titlebar_height) as f64
    {
        let buttons = layout_buttons(outer.size.w, metrics, theme, rc);
        for b in &buttons {
            if local_x >= b.x as f64
                && local_x < (b.x + b.w) as f64
                && local_y >= b.y as f64
                && local_y < (b.y + b.h) as f64
            {
                return Some(SsdPart::Button(b.kind));
            }
        }
        return Some(SsdPart::Title);
    }

    // Otherwise it's a border / invisible resize margin.
    let near_left = pt.x < (outer.loc.x + metrics.corner_range) as f64;
    let near_right = pt.x >= (outer.loc.x + outer.size.w - metrics.corner_range) as f64;
    let near_top = pt.y < (outer.loc.y + metrics.corner_range) as f64;
    let near_bottom = pt.y >= (outer.loc.y + outer.size.h - metrics.corner_range) as f64;

    let on_left = pt.x < effective_client.loc.x as f64;
    let on_right = pt.x >= (effective_client.loc.x + effective_client.size.w) as f64;
    let on_top = pt.y < (outer.loc.y + metrics.border_width) as f64;
    let on_bottom = pt.y >= (effective_client.loc.y + effective_client.size.h) as f64;

    let edge = if (on_left && near_top) || (on_top && near_left) {
        ResizeEdge::TopLeft
    } else if (on_right && near_top) || (on_top && near_right) {
        ResizeEdge::TopRight
    } else if (on_left && near_bottom) || (on_bottom && near_left) {
        ResizeEdge::BottomLeft
    } else if (on_right && near_bottom) || (on_bottom && near_right) {
        ResizeEdge::BottomRight
    } else if on_left {
        ResizeEdge::Left
    } else if on_right {
        ResizeEdge::Right
    } else if on_top {
        ResizeEdge::Top
    } else if on_bottom {
        ResizeEdge::Bottom
    } else {
        ResizeEdge::None
    };

    Some(SsdPart::Border(edge))
}

#[derive(Clone)]
pub struct CachedSsd {
    pub titlebar: Option<(MemoryRenderBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub left_border: Option<(MemoryRenderBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub right_border: Option<(MemoryRenderBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub bottom_border: Option<(MemoryRenderBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
}

/// Render all SSD parts (titlebar + left/right/bottom borders) into cached `MemoryRenderBuffer`s.
#[allow(clippy::too_many_arguments)]
pub fn render_ssd(
    client_size: Size<i32, Logical>,
    title: &str,
    active: bool,
    maximized: bool,
    shaded: bool,
    hovered_button: Option<TitlebarButton>,
    metrics: SsdMetrics,
    theme: &Theme,
    rc: &RcXml,
    font: &FontRenderer,
) -> CachedSsd {
    let bw = metrics.border_width;
    let th = metrics.titlebar_height;
    let outer_w = (client_size.w + bw * 2).max(1);
    let wt = if active {
        &theme.active
    } else {
        &theme.inactive
    };

    // 1. Titlebar buffer (includes top border + titlebar + side border slices alongside titlebar)
    let titlebar = if th > 0 || bw > 0 {
        let tb_h = (th
            + bw
            + if shaded {
                bw
            } else {
                0
            })
        .max(1);
        let mut pixmap = Pixmap::new(outer_w as u32, tb_h as u32).expect("titlebar pixmap");

        let radius = if maximized {
            0.0
        } else {
            rc.corner_radius.max(0) as f32
        };

        // Border background fill
        let mut border_paint = tiny_skia::Paint::default();
        border_paint.set_color(wt.border_color.to_tiny_skia());
        border_paint.anti_alias = true;
        fill_rounded_rect(
            &mut pixmap,
            0.0,
            0.0,
            outer_w as f32,
            tb_h as f32,
            radius,
            !shaded,
            &border_paint,
        );

        if th > 0 {
            let inner_w = (outer_w - bw * 2).max(1) as f32;
            let bg_paint = title_bg_paint(&wt.title_bg, bw as f32, (bw + th) as f32);
            let inner_r = (radius - bw as f32).max(0.0);
            fill_rounded_rect(
                &mut pixmap,
                bw as f32,
                bw as f32,
                inner_w,
                th as f32,
                inner_r,
                !shaded,
                &bg_paint,
            );

            // Subtle bottom separator line below titlebar
            if !shaded && bw > 0 {
                fill_rect(
                    &mut pixmap,
                    0.0,
                    (bw + th - 1) as f32,
                    outer_w as f32,
                    1.0,
                    wt.border_color,
                );
            }

            // Titlebar buttons
            let buttons = layout_buttons(outer_w, metrics, theme, rc);
            let mut label_left = bw + theme.titlebar_padding_width + 6;
            let mut label_right = outer_w - bw - theme.titlebar_padding_width - 6;

            for b in &buttons {
                if b.x < outer_w / 2 {
                    label_left = label_left.max(b.x + b.w + 4);
                } else {
                    label_right = label_right.min(b.x - 4);
                }
                let btn_color = theme.button_color(active, b.kind);
                draw_titlebar_button_icon(
                    &mut pixmap,
                    b.kind,
                    b.x as f32,
                    b.y as f32,
                    b.w as f32,
                    b.h as f32,
                    btn_color,
                    maximized,
                    shaded,
                    hovered_button == Some(b.kind),
                    theme.window_button_hover_bg_color,
                    theme.window_button_hover_bg_corner_radius as f32,
                );
            }

            // Window title text
            if rc.show_title && label_right > label_left + 8 {
                let font_size = if active {
                    rc.font_active_window.size
                } else {
                    rc.font_inactive_window.size
                } + 2.0;
                font.draw_text(
                    &mut pixmap,
                    title,
                    label_left as f32,
                    bw as f32,
                    (label_right - label_left) as f32,
                    th as f32,
                    font_size.max(10.0),
                    wt.label_text_color,
                    theme.window_label_text_justify,
                );
            }
        }

        let bytes = pixmap_to_argb8888(&pixmap);
        let buf = MemoryRenderBuffer::from_slice(
            &bytes,
            Fourcc::Argb8888,
            (outer_w, tb_h),
            1,
            Transform::Normal,
            None,
        );
        Some((buf, Point::from((-bw, -(bw + th))), Size::from((outer_w, tb_h))))
    } else {
        None
    };

    // 2. Side & bottom borders (only when not shaded and border_width > 0)
    let (left_border, right_border, bottom_border) = if !shaded && bw > 0 && client_size.h > 0 {
        let side_h = client_size.h.max(1);
        let mut side_pm = Pixmap::new(bw as u32, side_h as u32).expect("side border pixmap");
        fill_rect(&mut side_pm, 0.0, 0.0, bw as f32, side_h as f32, wt.border_color);
        let side_bytes = pixmap_to_argb8888(&side_pm);
        let left_buf = MemoryRenderBuffer::from_slice(
            &side_bytes,
            Fourcc::Argb8888,
            (bw, side_h),
            1,
            Transform::Normal,
            None,
        );
        let right_buf = MemoryRenderBuffer::from_slice(
            &side_bytes,
            Fourcc::Argb8888,
            (bw, side_h),
            1,
            Transform::Normal,
            None,
        );

        let mut bot_pm = Pixmap::new(outer_w as u32, bw as u32).expect("bottom border pixmap");
        fill_rect(&mut bot_pm, 0.0, 0.0, outer_w as f32, bw as f32, wt.border_color);
        if bw > 1 {
            stroke_rect(&mut bot_pm, 0.0, 0.0, outer_w as f32, bw as f32, 1.0, wt.border_color);
        }
        let bot_bytes = pixmap_to_argb8888(&bot_pm);
        let bot_buf = MemoryRenderBuffer::from_slice(
            &bot_bytes,
            Fourcc::Argb8888,
            (outer_w, bw),
            1,
            Transform::Normal,
            None,
        );

        (
            Some((left_buf, Point::from((-bw, 0)), Size::from((bw, side_h)))),
            Some((right_buf, Point::from((client_size.w, 0)), Size::from((bw, side_h)))),
            Some((bot_buf, Point::from((-bw, client_size.h)), Size::from((outer_w, bw)))),
        )
    } else {
        (None, None, None)
    };

    CachedSsd {
        titlebar,
        left_border,
        right_border,
        bottom_border,
    }
}
