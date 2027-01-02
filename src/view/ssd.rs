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

use crate::types::{Logical, PixelBuffer, Point, Rectangle, Size};
use tiny_skia::Pixmap;

use crate::config::mousebind::MouseContext;
use crate::config::rcxml::{RcXml, TitlebarButton};
use crate::theme::Theme;
use crate::theme::font::FontRenderer;
use crate::theme::render::{
    draw_titlebar_button_icon, fill_rect, fill_rounded_rect, title_bg_paint,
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

const MAX_TITLEBAR_BUTTONS: usize = 16;

#[derive(Debug, Clone, Copy)]
struct ButtonRect {
    kind: TitlebarButton,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl ButtonRect {
    const EMPTY: Self = Self {
        kind: TitlebarButton::Close,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
}

fn layout_buttons(
    frame_w: i32,
    metrics: SsdMetrics,
    theme: &Theme,
    rc: &RcXml,
) -> ([ButtonRect; MAX_TITLEBAR_BUTTONS], usize) {
    let mut out = [ButtonRect::EMPTY; MAX_TITLEBAR_BUTTONS];
    let mut count = 0usize;
    if metrics.titlebar_height <= 0 {
        return (out, 0);
    }
    let bw = theme.window_button_width;
    let bh = theme.window_button_height.min(metrics.titlebar_height);
    let spacing = theme.window_button_spacing;
    let pad_x = theme.titlebar_padding_width;
    let by = metrics.border_width + ((metrics.titlebar_height - bh) / 2).max(0);

    // Left buttons
    let mut lx = metrics.border_width + pad_x;
    for &btn in &rc.title_buttons_left {
        if count >= MAX_TITLEBAR_BUTTONS {
            break;
        }
        out[count] = ButtonRect {
            kind: btn,
            x: lx,
            y: by,
            w: bw,
            h: bh,
        };
        count += 1;
        lx += bw + spacing;
    }

    // Right buttons (ordered left-to-right from the right edge)
    let mut rx = frame_w - metrics.border_width - pad_x;
    for &btn in rc.title_buttons_right.iter().rev() {
        if count >= MAX_TITLEBAR_BUTTONS {
            break;
        }
        rx -= bw;
        out[count] = ButtonRect {
            kind: btn,
            x: rx,
            y: by,
            w: bw,
            h: bh,
        };
        count += 1;
        rx -= spacing;
    }

    (out, count)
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
    // Height 0 (and any negative height) is an empty y interval, so it needs no extra check.
    let local_x = pt.x - outer.loc.x as f64;
    let local_y = pt.y - outer.loc.y as f64;
    if local_x >= metrics.border_width as f64
        && local_x < (outer.size.w - metrics.border_width) as f64
        && local_y >= metrics.border_width as f64
        && local_y < (metrics.border_width + metrics.titlebar_height) as f64
    {
        let (buttons, count) = layout_buttons(outer.size.w, metrics, theme, rc);
        for b in &buttons[..count] {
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
    pub titlebar: Option<(PixelBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub side_borders: Vec<(PixelBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
}

/// Render the SSD titlebar into a cached zero-copy `PixelBuffer`.
/// Side and bottom borders are emitted as `RenderItem::Solid` quads without GPU textures.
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
    let outer_h = (if shaded {
        0
    } else {
        client_size.h
    } + th
        + bw * 2)
        .max(1);
    let wt = if active {
        &theme.active
    } else {
        &theme.inactive
    };

    // Titlebar buffer (includes top border + titlebar + side border slices alongside titlebar)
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
        match &wt.border {
            crate::theme::border::BorderStyle::Color(c) => {
                let mut border_paint = tiny_skia::Paint::default();
                border_paint.set_color(c.to_tiny_skia());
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
            }
            style => {
                crate::theme::border::paint_border_region(
                    &mut pixmap,
                    style,
                    outer_w,
                    outer_h,
                    bw,
                    0,
                    0,
                    radius,
                    !shaded,
                );
            }
        }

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
                let (sep_x, sep_w) = if wt.border.needs_pixel_sides() {
                    (bw as f32, inner_w)
                } else {
                    (0.0, outer_w as f32)
                };
                fill_rect(
                    &mut pixmap,
                    sep_x,
                    (bw + th - 1) as f32,
                    sep_w,
                    1.0,
                    wt.border.primary_color(),
                );
            }

            // Titlebar buttons
            let (buttons, btn_count) = layout_buttons(outer_w, metrics, theme, rc);
            let mut label_left = bw + theme.titlebar_padding_width + 6;
            let mut label_right = outer_w - bw - theme.titlebar_padding_width - 6;

            for b in &buttons[..btn_count] {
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

        let buf = PixelBuffer::from_pixmap(pixmap);
        Some((buf, Point::from((-bw, -(bw + th))), Size::from((outer_w, tb_h))))
    } else {
        None
    };

    let mut side_borders = Vec::new();
    if !shaded && bw > 0 && client_size.h > 0 && wt.border.needs_pixel_sides() {
        let side_h = client_size.h;
        if let Some(mut left_pm) = Pixmap::new(bw as u32, side_h as u32) {
            crate::theme::border::paint_border_region(
                &mut left_pm,
                &wt.border,
                outer_w,
                outer_h,
                bw,
                0,
                bw + th,
                0.0,
                false,
            );
            side_borders.push((
                PixelBuffer::from_pixmap(left_pm),
                Point::from((-bw, 0)),
                Size::from((bw, side_h)),
            ));
        }
        if let Some(mut right_pm) = Pixmap::new(bw as u32, side_h as u32) {
            crate::theme::border::paint_border_region(
                &mut right_pm,
                &wt.border,
                outer_w,
                outer_h,
                bw,
                outer_w - bw,
                bw + th,
                0.0,
                false,
            );
            side_borders.push((
                PixelBuffer::from_pixmap(right_pm),
                Point::from((client_size.w, 0)),
                Size::from((bw, side_h)),
            ));
        }
        if let Some(mut bot_pm) = Pixmap::new(outer_w as u32, bw as u32) {
            crate::theme::border::paint_border_region(
                &mut bot_pm,
                &wt.border,
                outer_w,
                outer_h,
                bw,
                0,
                outer_h - bw,
                0.0,
                false,
            );
            side_borders.push((
                PixelBuffer::from_pixmap(bot_pm),
                Point::from((-bw, client_size.h)),
                Size::from((outer_w, bw)),
            ));
        }
    }

    CachedSsd {
        titlebar,
        side_borders,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::GradientKind;
    use crate::theme::color::Rgba;
    use crate::theme::font::Justification;

    fn pixel_at(buf: &PixelBuffer, x: i32, y: i32) -> [u8; 4] {
        let idx = ((y * buf.width + x) * 4) as usize;
        let pixels = buf.bytes.lock();
        [pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3]]
    }

    fn test_metrics() -> SsdMetrics {
        SsdMetrics {
            border_width: 5,
            titlebar_height: 30,
            hit_margin: 9,
            corner_range: 18,
        }
    }

    fn high_contrast_theme() -> Theme {
        let mut theme = Theme::default();
        theme.border_width = 5;
        theme.titlebar_height = 30;
        theme.window_button_width = 16;
        theme.window_button_height = 15;
        theme.window_button_spacing = 6;
        theme.titlebar_padding_width = 9;
        theme.window_button_hover_bg_color = Rgba::rgb(255, 255, 0);
        theme.window_button_hover_bg_corner_radius = 2;

        theme.active.border = crate::theme::border::BorderStyle::Color(Rgba::rgb(255, 0, 0));
        theme.active.title_bg.gradient = GradientKind::Solid;
        theme.active.title_bg.color = Rgba::rgb(0, 0, 255);
        theme.active.label_text_color = Rgba::rgb(255, 255, 255);
        theme.active.button_unpressed_color = Rgba::rgb(0, 255, 0);
        theme.active.button_colors.clear();

        theme.inactive.border = crate::theme::border::BorderStyle::Color(Rgba::rgb(120, 40, 40));
        theme.inactive.title_bg.gradient = GradientKind::Solid;
        theme.inactive.title_bg.color = Rgba::rgb(40, 40, 120);
        theme.inactive.label_text_color = Rgba::rgb(200, 200, 200);
        theme.inactive.button_unpressed_color = Rgba::rgb(0, 128, 0);
        theme.inactive.button_colors.clear();
        theme
    }

    fn test_rc() -> RcXml {
        let mut rc = RcXml::default();
        rc.corner_radius = 10;
        rc.show_title = true;
        rc.resize_minimum_area = 9;
        rc.resize_corner_range = None;
        rc.title_buttons_left = vec![TitlebarButton::WindowMenu];
        rc.title_buttons_right =
            vec![TitlebarButton::Iconify, TitlebarButton::Maximize, TitlebarButton::Close];
        rc
    }

    #[test]
    fn resize_edge_and_ssd_part_predicates_and_contexts() {
        let cases = [
            (ResizeEdge::None, MouseContext::Border, (false, false, false, false)),
            (ResizeEdge::Top, MouseContext::Top, (false, false, true, false)),
            (ResizeEdge::Bottom, MouseContext::Bottom, (false, false, false, true)),
            (ResizeEdge::Left, MouseContext::Left, (true, false, false, false)),
            (ResizeEdge::Right, MouseContext::Right, (false, true, false, false)),
            (ResizeEdge::TopLeft, MouseContext::TLCorner, (true, false, true, false)),
            (ResizeEdge::TopRight, MouseContext::TRCorner, (false, true, true, false)),
            (ResizeEdge::BottomLeft, MouseContext::BLCorner, (true, false, false, true)),
            (ResizeEdge::BottomRight, MouseContext::BRCorner, (false, true, false, true)),
        ];
        for (edge, ctx, flags) in cases {
            assert_eq!(edge.to_mouse_context(), ctx, "{edge:?}");
            assert_eq!(
                (edge.has_left(), edge.has_right(), edge.has_top(), edge.has_bottom()),
                flags,
                "{edge:?}"
            );
            assert_eq!(SsdPart::Border(edge).to_mouse_context(), ctx, "{edge:?}");
        }

        assert_eq!(SsdPart::Client.to_mouse_context(), MouseContext::Client);
        assert_eq!(SsdPart::Title.to_mouse_context(), MouseContext::Title);
        assert_eq!(SsdPart::Titlebar.to_mouse_context(), MouseContext::Titlebar);
        assert_eq!(SsdPart::Button(TitlebarButton::Close).to_mouse_context(), MouseContext::Close);
        assert_eq!(
            SsdPart::Button(TitlebarButton::Maximize).to_mouse_context(),
            MouseContext::Maximize
        );
        assert_eq!(
            SsdPart::Button(TitlebarButton::Iconify).to_mouse_context(),
            MouseContext::Iconify
        );
        assert_eq!(
            SsdPart::Button(TitlebarButton::WindowMenu).to_mouse_context(),
            MouseContext::WindowMenu
        );
        assert_eq!(SsdPart::Button(TitlebarButton::Shade).to_mouse_context(), MouseContext::Shade);
        assert_eq!(
            SsdPart::Button(TitlebarButton::AllDesktops).to_mouse_context(),
            MouseContext::AllDesktops
        );
    }

    #[test]
    fn ssd_metrics_compute_outer_and_hit_rect() {
        let mut theme = high_contrast_theme();
        let mut rc = test_rc();

        let off = SsdMetrics::compute(false, true, &theme, &rc);
        assert_eq!(
            (off.border_width, off.titlebar_height, off.hit_margin, off.corner_range),
            (0, 0, 0, 0)
        );

        let no_tb = SsdMetrics::compute(true, false, &theme, &rc);
        assert_eq!(
            (no_tb.border_width, no_tb.titlebar_height, no_tb.hit_margin, no_tb.corner_range),
            (5, 0, 9, 12)
        );

        // titlebar_height = 40 -> 40 / 2 = 20 (> 12), killing / -> % and / -> *
        theme.titlebar_height = 40;
        let tall = SsdMetrics::compute(true, true, &theme, &rc);
        assert_eq!(
            (tall.border_width, tall.titlebar_height, tall.hit_margin, tall.corner_range),
            (5, 40, 9, 20)
        );

        // titlebar_height = 10 -> 10 / 2 = 5 clamped to min 12
        theme.titlebar_height = 10;
        let short = SsdMetrics::compute(true, true, &theme, &rc);
        assert_eq!(short.corner_range, 12);

        // resize_minimum_area < border_width clamps hit_margin up to border_width
        rc.resize_minimum_area = 2;
        rc.resize_corner_range = Some(15);
        let explicit = SsdMetrics::compute(true, true, &theme, &rc);
        assert_eq!((explicit.hit_margin, explicit.corner_range), (5, 15));

        // negative border_width clamps to 0
        theme.border_width = -3;
        let neg_bw = SsdMetrics::compute(true, true, &theme, &rc);
        assert_eq!(neg_bw.border_width, 0);
        assert_eq!(neg_bw.hit_margin, 2);

        // outer_rect uses bw = 5 so bw * 2 != bw + 2
        let client = Rectangle::new(Point::from((100, 200)), Size::from((300, 150)));
        let metrics = SsdMetrics {
            border_width: 5,
            titlebar_height: 30,
            hit_margin: 9,
            corner_range: 18,
        };
        assert_eq!(
            metrics.outer_rect(client),
            Rectangle::new(Point::from((95, 165)), Size::from((310, 190)))
        );

        // hit_rect takes max(hit_margin, border_width)
        let m_pad_hit = SsdMetrics {
            border_width: 3,
            titlebar_height: 30,
            hit_margin: 7,
            corner_range: 12,
        };
        let m_pad_bw = SsdMetrics {
            border_width: 7,
            titlebar_height: 30,
            hit_margin: 3,
            corner_range: 12,
        };
        let expected_hit = Rectangle::new(Point::from((93, 163)), Size::from((314, 194)));
        assert_eq!(m_pad_hit.hit_rect(client), expected_hit);
        assert_eq!(m_pad_bw.hit_rect(client), expected_hit);
    }

    #[test]
    fn layout_buttons_positions_and_cap() {
        let mut theme = high_contrast_theme();
        theme.titlebar_height = 35;
        let mut rc = test_rc();
        rc.title_buttons_left =
            vec![TitlebarButton::WindowMenu, TitlebarButton::Shade, TitlebarButton::AllDesktops];
        rc.title_buttons_right =
            vec![TitlebarButton::Iconify, TitlebarButton::Maximize, TitlebarButton::Close];

        let zero_th = SsdMetrics {
            border_width: 5,
            titlebar_height: 0,
            hit_margin: 9,
            corner_range: 12,
        };
        let (_, count) = layout_buttons(400, zero_th, &theme, &rc);
        assert_eq!(count, 0);

        let metrics = SsdMetrics {
            border_width: 5,
            titlebar_height: 35,
            hit_margin: 9,
            corner_range: 17,
        };
        let (btns, count) = layout_buttons(400, metrics, &theme, &rc);
        assert_eq!(count, 6);
        let got: Vec<_> = btns[..count].iter().map(|b| (b.kind, b.x, b.y, b.w, b.h)).collect();
        // by = 5 + (35 - 15) / 2 = 15
        // left: 5 + 9 = 14, +22 = 36, +22 = 58
        // right (reversed): 400 - 5 - 9 = 386 -> Close 370, Max 348, Iconify 326
        assert_eq!(
            got,
            vec![
                (TitlebarButton::WindowMenu, 14, 15, 16, 15),
                (TitlebarButton::Shade, 36, 15, 16, 15),
                (TitlebarButton::AllDesktops, 58, 15, 16, 15),
                (TitlebarButton::Close, 370, 15, 16, 15),
                (TitlebarButton::Maximize, 348, 15, 16, 15),
                (TitlebarButton::Iconify, 326, 15, 16, 15),
            ]
        );

        // Button height is clamped to titlebar_height when taller
        theme.window_button_height = 50;
        let (clamped, cc) = layout_buttons(400, metrics, &theme, &rc);
        assert_eq!(cc, 6);
        assert_eq!((clamped[0].y, clamped[0].h), (5, 35));

        // Cap at MAX_TITLEBAR_BUTTONS for combined left+right and left-only
        rc.title_buttons_left = vec![TitlebarButton::Shade; 10];
        rc.title_buttons_right = vec![TitlebarButton::Close; 10];
        let (_, count_both) = layout_buttons(800, metrics, &theme, &rc);
        assert_eq!(count_both, MAX_TITLEBAR_BUTTONS);

        rc.title_buttons_left = vec![TitlebarButton::Shade; 20];
        rc.title_buttons_right.clear();
        let (_, count_left) = layout_buttons(800, metrics, &theme, &rc);
        assert_eq!(count_left, MAX_TITLEBAR_BUTTONS);
    }

    #[test]
    fn hit_test_ssd_all_regions_corners_and_exact_boundaries() {
        let theme = high_contrast_theme();
        let rc = test_rc();
        let metrics = test_metrics();
        // client = (100, 200, 300, 150) right=400 bottom=350
        // outer  = (95, 165, 310, 190)  right=405 bottom=355
        // hit    = (91, 161, 318, 198)  right=409 bottom=359
        // corner = 18 -> left < 113, right >= 387, top < 183, bottom >= 337
        let client = Rectangle::new(Point::from((100, 200)), Size::from((300, 150)));
        let hit_at = |x: f64, y: f64, shaded: bool| {
            hit_test_ssd(Point::from((x, y)), client, shaded, metrics, &theme, &rc)
        };

        // Outside hit rect & exact boundaries on all 4 sides
        assert_eq!(hit_at(90.5, 250.0, false), None);
        assert_eq!(hit_at(91.0, 250.0, false), Some(SsdPart::Border(ResizeEdge::Left)));
        assert_eq!(hit_at(250.0, 160.5, false), None);
        assert_eq!(hit_at(250.0, 161.0, false), Some(SsdPart::Border(ResizeEdge::Top)));
        assert_eq!(hit_at(409.0, 250.0, false), None);
        assert_eq!(hit_at(408.5, 250.0, false), Some(SsdPart::Border(ResizeEdge::Right)));
        assert_eq!(hit_at(250.0, 359.0, false), None);
        assert_eq!(hit_at(250.0, 358.5, false), Some(SsdPart::Border(ResizeEdge::Bottom)));

        // Client interior & exact 4 edges
        assert_eq!(hit_at(100.0, 200.0, false), Some(SsdPart::Client));
        assert_eq!(hit_at(399.5, 349.5, false), Some(SsdPart::Client));
        assert_eq!(hit_at(400.0, 250.0, false), Some(SsdPart::Border(ResizeEdge::Right)));
        assert_eq!(hit_at(250.0, 350.0, false), Some(SsdPart::Border(ResizeEdge::Bottom)));
        assert_eq!(hit_at(99.5, 250.0, false), Some(SsdPart::Border(ResizeEdge::Left)));
        assert_eq!(hit_at(250.0, 199.5, false), Some(SsdPart::Title));

        // Shaded: effective client height = 0, hit bottom = 200 + 9 = 209
        assert_eq!(hit_at(250.0, 200.0, true), Some(SsdPart::Border(ResizeEdge::Bottom)));
        assert_eq!(hit_at(250.0, 208.5, true), Some(SsdPart::Border(ResizeEdge::Bottom)));
        assert_eq!(hit_at(250.0, 209.0, true), None);

        // Titlebar boundaries & titlebar_height == 0
        assert_eq!(hit_at(100.0, 170.0, false), Some(SsdPart::Title));
        assert_eq!(hit_at(99.5, 185.0, false), Some(SsdPart::Border(ResizeEdge::Left)));
        assert_eq!(hit_at(400.0, 185.0, false), Some(SsdPart::Border(ResizeEdge::Right)));
        assert_eq!(hit_at(250.0, 169.5, false), Some(SsdPart::Border(ResizeEdge::Top)));
        assert_eq!(hit_at(250.0, 199.5, false), Some(SsdPart::Title));

        let no_tb = SsdMetrics {
            titlebar_height: 0,
            ..metrics
        };
        assert_eq!(
            hit_test_ssd(Point::from((250.0, 199.5)), client, false, no_tb, &theme, &rc),
            Some(SsdPart::Border(ResizeEdge::Top))
        );

        // Button exact 4 edges (both a left and a right button)
        let outer = metrics.outer_rect(client);
        let (btns, count) = layout_buttons(outer.size.w, metrics, &theme, &rc);
        let left_btn = btns[..count].iter().find(|b| b.kind == TitlebarButton::WindowMenu).unwrap();
        let right_btn = btns[..count].iter().find(|b| b.kind == TitlebarButton::Close).unwrap();
        for btn in [left_btn, right_btn] {
            let bx = (outer.loc.x + btn.x) as f64;
            let by = (outer.loc.y + btn.y) as f64;
            let bw = btn.w as f64;
            let bh = btn.h as f64;
            assert_eq!(hit_at(bx, by, false), Some(SsdPart::Button(btn.kind)));
            assert_eq!(
                hit_at(bx + bw - 0.5, by + bh - 0.5, false),
                Some(SsdPart::Button(btn.kind))
            );
            assert_eq!(hit_at(bx - 0.5, by + 1.0, false), Some(SsdPart::Title));
            assert_eq!(hit_at(bx + bw, by + 1.0, false), Some(SsdPart::Title));
            assert_eq!(hit_at(bx + 1.0, by - 0.5, false), Some(SsdPart::Title));
            assert_eq!(hit_at(bx + 1.0, by + bh, false), Some(SsdPart::Title));
        }

        // All 4 corners from BOTH sides + 0.5px past corner_range -> straight edge
        // TopLeft: left < 113, top < 183
        assert_eq!(hit_at(95.0, 182.5, false), Some(SsdPart::Border(ResizeEdge::TopLeft)));
        assert_eq!(hit_at(95.0, 183.0, false), Some(SsdPart::Border(ResizeEdge::Left)));
        assert_eq!(hit_at(112.5, 165.0, false), Some(SsdPart::Border(ResizeEdge::TopLeft)));
        assert_eq!(hit_at(113.0, 165.0, false), Some(SsdPart::Border(ResizeEdge::Top)));

        // TopRight: right >= 387, top < 183
        assert_eq!(hit_at(404.0, 182.5, false), Some(SsdPart::Border(ResizeEdge::TopRight)));
        assert_eq!(hit_at(404.0, 183.0, false), Some(SsdPart::Border(ResizeEdge::Right)));
        assert_eq!(hit_at(387.0, 165.0, false), Some(SsdPart::Border(ResizeEdge::TopRight)));
        assert_eq!(hit_at(386.5, 165.0, false), Some(SsdPart::Border(ResizeEdge::Top)));

        // BottomLeft: left < 113, bottom >= 337
        assert_eq!(hit_at(95.0, 337.0, false), Some(SsdPart::Border(ResizeEdge::BottomLeft)));
        assert_eq!(hit_at(95.0, 336.5, false), Some(SsdPart::Border(ResizeEdge::Left)));
        assert_eq!(hit_at(112.5, 354.0, false), Some(SsdPart::Border(ResizeEdge::BottomLeft)));
        assert_eq!(hit_at(113.0, 354.0, false), Some(SsdPart::Border(ResizeEdge::Bottom)));

        // BottomRight: right >= 387, bottom >= 337
        assert_eq!(hit_at(404.0, 337.0, false), Some(SsdPart::Border(ResizeEdge::BottomRight)));
        assert_eq!(hit_at(404.0, 336.5, false), Some(SsdPart::Border(ResizeEdge::Right)));
        assert_eq!(hit_at(387.0, 354.0, false), Some(SsdPart::Border(ResizeEdge::BottomRight)));
        assert_eq!(hit_at(386.5, 354.0, false), Some(SsdPart::Border(ResizeEdge::Bottom)));

        // Small corner_range + shaded hits exact on_left and on_top boundaries
        let small_cr = SsdMetrics {
            corner_range: 3,
            ..metrics
        };
        assert_eq!(
            hit_test_ssd(Point::from((100.0, 200.0)), client, true, small_cr, &theme, &rc),
            Some(SsdPart::Border(ResizeEdge::Bottom))
        );
        let small_cr_no_tb = SsdMetrics {
            titlebar_height: 0,
            corner_range: 3,
            ..metrics
        };
        assert_eq!(
            hit_test_ssd(Point::from((250.0, 200.0)), client, true, small_cr_no_tb, &theme, &rc),
            Some(SsdPart::Border(ResizeEdge::Bottom))
        );
    }

    #[test]
    fn render_ssd_geometry_borders_corners_hover_and_title() {
        let mut theme = high_contrast_theme();
        let mut rc = test_rc();
        let font = FontRenderer::load(None);
        let client_sz = Size::from((300, 150));

        // th = 0, bw = 0 -> None
        let none_m = SsdMetrics {
            border_width: 0,
            titlebar_height: 0,
            hit_margin: 0,
            corner_range: 0,
        };
        assert!(
            render_ssd(client_sz, "", true, false, false, None, none_m, &theme, &rc, &font)
                .titlebar
                .is_none()
        );

        // th = 0, bw = 5 -> thin border strip (taller when shaded)
        let bw_only = SsdMetrics {
            border_width: 5,
            titlebar_height: 0,
            hit_margin: 5,
            corner_range: 12,
        };
        let (_, loc, sz) =
            render_ssd(client_sz, "", true, false, false, None, bw_only, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!((loc, sz), (Point::from((-5, -5)), Size::from((310, 5))));
        let (_, loc_s, sz_s) =
            render_ssd(client_sz, "", true, false, true, None, bw_only, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!((loc_s, sz_s), (Point::from((-5, -5)), Size::from((310, 10))));

        // th = 30, bw = 0 -> borderless titlebar
        let th_only = SsdMetrics {
            border_width: 0,
            titlebar_height: 30,
            hit_margin: 0,
            corner_range: 15,
        };
        let (_, loc_t, sz_t) =
            render_ssd(client_sz, "", true, false, false, None, th_only, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!((loc_t, sz_t), (Point::from((0, -30)), Size::from((300, 30))));

        // Full high-contrast render
        let metrics = test_metrics();
        let (buf, loc, sz) =
            render_ssd(client_sz, "", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!((loc, sz), (Point::from((-5, -35)), Size::from((310, 35))));
        assert_eq!(pixel_at(&buf, 2, 15), [255, 0, 0, 255]); // red border
        assert_eq!(pixel_at(&buf, 150, 15), [0, 0, 255, 255]); // blue titlebar
        assert_eq!(pixel_at(&buf, 150, 34), [255, 0, 0, 255]); // red bottom separator
        // Corner rounding: top-left transparent, bottom-left opaque when unshaded
        assert_eq!(pixel_at(&buf, 0, 0)[3], 0);
        assert_eq!(pixel_at(&buf, 0, 34)[3], 255);

        // Shaded: height 40, bottom-left rounded (alpha 0)
        let (shaded_buf, _, shaded_sz) =
            render_ssd(client_sz, "", true, false, true, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!(shaded_sz, Size::from((310, 40)));
        assert_eq!(pixel_at(&shaded_buf, 0, 39)[3], 0);

        // Maximized: no rounding -> top-left opaque
        let (max_buf, _, _) =
            render_ssd(client_sz, "", true, true, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!(pixel_at(&max_buf, 0, 0)[3], 255);

        // Hover state changes Close button pixels
        let (hover_buf, _, _) = render_ssd(
            client_sz,
            "",
            true,
            false,
            false,
            Some(TitlebarButton::Close),
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        let (btns, count) = layout_buttons(310, metrics, &theme, &rc);
        let close = btns[..count].iter().find(|b| b.kind == TitlebarButton::Close).unwrap();
        let mut hover_diff = false;
        for y in close.y..close.y + close.h {
            for x in close.x..close.x + close.w {
                if pixel_at(&buf, x, y) != pixel_at(&hover_buf, x, y) {
                    hover_diff = true;
                }
            }
        }
        assert!(hover_diff, "hovered Close button should differ from unhovered");

        // Active vs inactive colors differ
        let (inactive_buf, _, _) =
            render_ssd(client_sz, "", false, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_ne!(pixel_at(&buf, 2, 15), pixel_at(&inactive_buf, 2, 15));
        assert_ne!(pixel_at(&buf, 150, 15), pixel_at(&inactive_buf, 150, 15));

        // Title rendering: drawn between left/right buttons, hidden when show_title=false or narrow
        let mut label_left = metrics.border_width + theme.titlebar_padding_width + 6;
        let mut label_right = 310 - metrics.border_width - theme.titlebar_padding_width - 6;
        for b in &btns[..count] {
            if b.x < 155 {
                label_left = label_left.max(b.x + b.w + 4);
            } else {
                label_right = label_right.min(b.x - 4);
            }
        }
        let has_bright_text = |b: &PixelBuffer, x0: i32, x1: i32| {
            let mut found = false;
            for y in metrics.border_width..metrics.border_width + metrics.titlebar_height - 1 {
                for x in x0..x1 {
                    let p = pixel_at(b, x, y);
                    if p[0] > 100 && p[1] > 100 && p[2] > 100 {
                        found = true;
                    }
                }
            }
            found
        };

        let (title_buf, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert!(has_bright_text(&title_buf, label_left, label_right));
        assert!(!has_bright_text(&title_buf, 0, label_left - 4));
        assert!(!has_bright_text(&title_buf, label_right + 4, 310));

        // show_title = false suppresses text
        rc.show_title = false;
        let (no_title_buf, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert!(!has_bright_text(&no_title_buf, label_left, label_right));

        // Narrow window suppresses text (label_right <= label_left + 8)
        rc.show_title = true;
        let narrow_buf = render_ssd(
            Size::from((100, 150)),
            "MMMMM",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap()
        .0;
        assert!(!has_bright_text(&narrow_buf, 5, 105));

        // Distinct active vs inactive font sizes produce distinct buffers when colors match
        theme.inactive = theme.active.clone();
        rc.font_active_window.size = 18.0;
        rc.font_inactive_window.size = 8.0;
        let (big_font, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let (small_font, _, _) =
            render_ssd(client_sz, "MMMMM", false, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_ne!(big_font.bytes, small_font.bytes);
    }

    #[test]
    fn render_ssd_gradients_inner_corners_labels_and_font_size() {
        let mut theme = high_contrast_theme();
        let mut rc = test_rc();
        rc.corner_radius = 12;
        rc.title_buttons_left.clear();
        rc.title_buttons_right.clear();
        let font = FontRenderer::load(None);
        let client_sz = Size::from((300, 150));
        let metrics = test_metrics(); // bw=5, th=30 -> outer_w=310, inner_r=7.0

        // Right border / interior check (inner_w = outer_w - bw * 2)
        let (buf, _, _) =
            render_ssd(client_sz, "", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!(pixel_at(&buf, 306, 15), [255, 0, 0, 255]);
        assert_eq!(pixel_at(&buf, 304, 15), [0, 0, 255, 255]);

        // Inner corner rounding: top-left & bottom-left shaded vs unshaded
        let p_tl_outer = pixel_at(&buf, 6, 6);
        assert!(
            p_tl_outer[0] > 200 && p_tl_outer[2] < 50,
            "expected red at (6,6), got {p_tl_outer:?}"
        );
        let p_tl_inner = pixel_at(&buf, 8, 8);
        assert!(
            p_tl_inner[2] > 200 && p_tl_inner[0] < 50,
            "expected blue at (8,8), got {p_tl_inner:?}"
        );
        let p_bl_unshaded = pixel_at(&buf, 6, 33);
        assert!(
            p_bl_unshaded[2] > 200 && p_bl_unshaded[0] < 50,
            "unshaded bottom-left should be square"
        );

        let (shaded_buf, _, _) =
            render_ssd(client_sz, "", true, false, true, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let p_bl_shaded = pixel_at(&shaded_buf, 6, 33);
        assert!(
            p_bl_shaded[0] > 200 && p_bl_shaded[2] < 50,
            "shaded bottom-left should be rounded"
        );
        // No bottom separator when shaded
        let p_sep_shaded = pixel_at(&shaded_buf, 150, 34);
        assert!(p_sep_shaded[2] > 200 && p_sep_shaded[0] < 50, "no separator when shaded");

        // No bottom separator when bw == 0
        let th_only = SsdMetrics {
            border_width: 0,
            titlebar_height: 30,
            hit_margin: 0,
            corner_range: 15,
        };
        let (th_only_buf, _, _) =
            render_ssd(client_sz, "", true, false, false, None, th_only, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let p_sep_nobw = pixel_at(&th_only_buf, 150, 29);
        assert!(p_sep_nobw[2] > 200 && p_sep_nobw[0] < 50, "no separator when bw == 0");

        // Vertical gradient midpoint check (bw=5..bw+th=35 -> y=20 is halfway)
        let mut grad_theme = theme.clone();
        grad_theme.active.title_bg.gradient = GradientKind::Vertical;
        grad_theme.active.title_bg.color = Rgba::rgb(0, 0, 255);
        grad_theme.active.title_bg.color_to = Some(Rgba::rgb(0, 255, 0));
        let (grad_buf, _, _) =
            render_ssd(client_sz, "", true, false, false, None, metrics, &grad_theme, &rc, &font)
                .titlebar
                .unwrap();
        let mid = pixel_at(&grad_buf, 150, 20);
        assert!((100..=160).contains(&mid[1]) && (100..=160).contains(&mid[2]), "mid={mid:?}");

        // Hover yellow only inside hovered button
        rc.title_buttons_left = vec![TitlebarButton::WindowMenu];
        rc.title_buttons_right = vec![TitlebarButton::Close];
        let (hover_buf, _, _) = render_ssd(
            client_sz,
            "",
            true,
            false,
            false,
            Some(TitlebarButton::Close),
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        let (no_hover_buf, _, _) =
            render_ssd(client_sz, "", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let (btns, count) = layout_buttons(310, metrics, &theme, &rc);
        let has_yellow = |b: &PixelBuffer, kind: TitlebarButton| {
            let btn = btns[..count].iter().find(|x| x.kind == kind).unwrap();
            let mut found = false;
            for y in btn.y..btn.y + btn.h {
                for x in btn.x..btn.x + btn.w {
                    let p = pixel_at(b, x, y);
                    if p[0] > 200 && p[1] > 200 && p[2] < 50 {
                        found = true;
                    }
                }
            }
            found
        };
        assert!(has_yellow(&hover_buf, TitlebarButton::Close));
        assert!(!has_yellow(&no_hover_buf, TitlebarButton::Close));
        assert!(!has_yellow(&hover_buf, TitlebarButton::WindowMenu));

        let white_x_span = |b: &PixelBuffer, bw: i32, th: i32| -> Option<(i32, i32)> {
            let mut min_x = i32::MAX;
            let mut max_x = i32::MIN;
            for y in bw..bw + th - 1 {
                for x in 0..b.width {
                    let p = pixel_at(b, x, y);
                    if p[0] > 100 && p[1] > 100 && p[2] > 100 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            (min_x <= max_x).then_some((min_x, max_x))
        };

        // th == 0 draws no title text
        let bw_only = SsdMetrics {
            border_width: 5,
            titlebar_height: 0,
            hit_margin: 5,
            corner_range: 12,
        };
        let (no_tb_buf, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, true, None, bw_only, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_eq!(white_x_span(&no_tb_buf, 0, 10), None);

        // Label bounds without buttons: label_left = 20, label_right = 290
        rc.title_buttons_left.clear();
        rc.title_buttons_right.clear();
        rc.corner_radius = 0;
        theme.window_label_text_justify = Justification::Left;
        let (lbl_l, _, _) = render_ssd(
            client_sz,
            "MMMMMMMMMMMMMMMMMMMM",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        let (min_x, _) = white_x_span(&lbl_l, 5, 30).unwrap();
        assert!((20..=24).contains(&min_x), "left min_x={min_x}");

        theme.window_label_text_justify = Justification::Right;
        let (lbl_r, _, _) = render_ssd(
            client_sz,
            "MMMMMMMMMMMMMMMMMMMM",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        let (_, max_x) = white_x_span(&lbl_r, 5, 30).unwrap();
        assert!((284..=290).contains(&max_x), "right max_x={max_x}");

        // Label bounds with buttons: WindowMenu at 14..30 (label_left=34), Close at 280..296 (label_right=276)
        rc.title_buttons_left = vec![TitlebarButton::WindowMenu];
        rc.title_buttons_right = vec![TitlebarButton::Close];
        theme.window_label_text_justify = Justification::Left;
        let (btn_l, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let (min_bx, _) = white_x_span(&btn_l, 5, 30).unwrap();
        assert!((34..=38).contains(&min_bx), "btn left min_x={min_bx}");

        theme.window_label_text_justify = Justification::Right;
        let (btn_r, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, metrics, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let (_, max_bx) = white_x_span(&btn_r, 5, 30).unwrap();
        assert!((270..=276).contains(&max_bx), "btn right max_x={max_bx}");

        // Midpoint button boundary: outer_w = 140, outer_w / 2 = 70, Iconify.x == 70
        theme.titlebar_padding_width = 5;
        rc.title_buttons_left.clear();
        rc.title_buttons_right =
            vec![TitlebarButton::Iconify, TitlebarButton::Maximize, TitlebarButton::Close];
        theme.window_label_text_justify = Justification::Left;
        let (mid_buf, _, _) = render_ssd(
            Size::from((130, 150)),
            "MMM",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        let (mid_min, mid_max) = white_x_span(&mid_buf, 5, 30).expect("midpoint title should draw");
        assert!(mid_min >= 16 && mid_max < 70, "mid span=({mid_min},{mid_max})");

        // Exact narrow-width threshold: label_left = 16, label_right = outer_w - 16
        rc.title_buttons_right.clear();
        let (nar_eq, _, _) = render_ssd(
            Size::from((30, 150)),
            "I",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        assert_eq!(white_x_span(&nar_eq, 5, 30), None);
        let (nar_gt, _, _) = render_ssd(
            Size::from((31, 150)),
            "I",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        )
        .titlebar
        .unwrap();
        assert!(white_x_span(&nar_gt, 5, 30).is_some());

        // Font size + 2.0 check (kills + -> - and + -> *)
        let tall_m = SsdMetrics {
            titlebar_height: 35,
            ..metrics
        };
        rc.font_active_window.size = 10.0;
        let (f10, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, tall_m, &theme, &rc, &font)
                .titlebar
                .unwrap();
        rc.font_active_window.size = 12.0;
        let (f12, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, tall_m, &theme, &rc, &font)
                .titlebar
                .unwrap();
        assert_ne!(f10.bytes, f12.bytes);

        rc.font_active_window.size = 14.0;
        let (f14, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, tall_m, &theme, &rc, &font)
                .titlebar
                .unwrap();
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        for y in 5..39 {
            for x in 0..f14.width {
                let p = pixel_at(&f14, x, y);
                if p[0] > 100 && p[1] > 100 && p[2] > 100 {
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        assert!(max_y >= min_y && max_y - min_y < 20, "vertical span = {}", max_y - min_y);

        // Bitmap fallback makes `+ 2.0` vs `* 2.0` differ in glyph height.
        // Size 10 becomes 12 (cell ≈ 10px). `* 2` becomes 20 (cell ≈ 17px).
        // Inactive size stays unused so the active arm is the one measured.
        let bitmap = FontRenderer::without_system_font();
        rc.title_buttons_left.clear();
        rc.title_buttons_right.clear();
        rc.corner_radius = 0;
        rc.show_title = true;
        rc.font_active_window.size = 10.0;
        rc.font_inactive_window.size = 40.0;
        theme.titlebar_padding_width = 9;
        theme.window_label_text_justify = Justification::Left;
        let (plus_buf, _, _) =
            render_ssd(client_sz, "MMMMM", true, false, false, None, metrics, &theme, &rc, &bitmap)
                .titlebar
                .unwrap();
        let mut ink_top = i32::MAX;
        let mut ink_bot = i32::MIN;
        let mut ink_left = i32::MAX;
        let mut ink_right = i32::MIN;
        for y in 0..plus_buf.height {
            for x in 0..plus_buf.width {
                let p = pixel_at(&plus_buf, x, y);
                if p[0] > 100 && p[1] > 100 && p[2] > 100 {
                    ink_top = ink_top.min(y);
                    ink_bot = ink_bot.max(y);
                    ink_left = ink_left.min(x);
                    ink_right = ink_right.max(x);
                }
            }
        }
        let ink_h = ink_bot - ink_top;
        let ink_w = ink_right - ink_left;
        assert!(
            (7..=12).contains(&ink_h),
            "font size 10 + 2 bitmap height {ink_h} (top {ink_top} bot {ink_bot})"
        );
        assert!(
            (30..=48).contains(&ink_w),
            "font size 10 + 2 bitmap width {ink_w} (left {ink_left} right {ink_right})"
        );

        // Inactive arm uses font_inactive_window, not the active size.
        rc.font_active_window.size = 40.0;
        rc.font_inactive_window.size = 8.0;
        let (inactive_buf, _, _) = render_ssd(
            client_sz, "MMMMM", false, false, false, None, metrics, &theme, &rc, &bitmap,
        )
        .titlebar
        .unwrap();
        let mut in_top = i32::MAX;
        let mut in_bot = i32::MIN;
        for y in 0..inactive_buf.height {
            for x in 0..inactive_buf.width {
                let p = pixel_at(&inactive_buf, x, y);
                if p[0] > 100 && p[1] > 100 && p[2] > 100 {
                    in_top = in_top.min(y);
                    in_bot = in_bot.max(y);
                }
            }
        }
        let in_h = in_bot - in_top;
        assert!((6..=11).contains(&in_h), "inactive size 8 + 2 clamps to 10px, height {in_h}");
    }
    #[test]
    fn render_ssd_side_borders_colors_locations_and_side_color_mask() {
        use crate::theme::border::BorderStyle;

        let mut theme = high_contrast_theme();
        let side = BorderStyle::SideColor {
            up: Rgba::rgb(255, 0, 0),
            down: Rgba::rgb(0, 255, 0),
            left: Rgba::rgb(0, 0, 255),
            right: Rgba::rgb(255, 255, 0),
        };
        theme.active.border = side.clone();
        theme.inactive.border = side.clone();
        let mut rc = test_rc();
        rc.corner_radius = 0;
        rc.title_buttons_left.clear();
        rc.title_buttons_right.clear();
        rc.show_title = false;
        let font = FontRenderer::load(None);
        let metrics = test_metrics(); // bw=5, th=30
        let client_sz = Size::from((300, 150));

        let ssd = render_ssd(client_sz, "", true, false, false, None, metrics, &theme, &rc, &font);
        assert_eq!(ssd.side_borders.len(), 3);
        let (left, right, bottom) =
            (&ssd.side_borders[0], &ssd.side_borders[1], &ssd.side_borders[2]);
        assert_eq!(left.1, Point::from((-5, 0)));
        assert_eq!(left.2, Size::from((5, 150)));
        assert_eq!(right.1, Point::from((300, 0)));
        assert_eq!(right.2, Size::from((5, 150)));
        assert_eq!(bottom.1, Point::from((-5, 150)));
        assert_eq!(bottom.2, Size::from((310, 5)));

        // Left border is blue for its full height; top rows must not become
        // the top color and lower rows must not turn into the bottom color.
        assert_eq!(pixel_at(&left.0, 0, 0), [0, 0, 255, 255]);
        assert_eq!(pixel_at(&left.0, 0, 40), [0, 0, 255, 255]);
        assert_eq!(pixel_at(&left.0, 0, 149), [0, 0, 255, 255]);
        // Right border is yellow for its full height.
        assert_eq!(pixel_at(&right.0, 0, 0), [255, 255, 0, 255]);
        assert_eq!(pixel_at(&right.0, 0, 40), [255, 255, 0, 255]);
        assert_eq!(pixel_at(&right.0, 0, 149), [255, 255, 0, 255]);
        // Bottom border: left corner keeps left color at top row, far-right keeps
        // right color at top row, and the middle row uses the bottom color.
        assert_eq!(pixel_at(&bottom.0, 0, 0), [0, 0, 255, 255]);
        assert_eq!(pixel_at(&bottom.0, 100, 0), [0, 255, 0, 255]);
        let right_top = pixel_at(&bottom.0, 309, 0);
        assert_eq!(right_top, [255, 255, 0, 255]);

        // A zero-height client has no side or bottom borders.
        let zero_h = render_ssd(
            Size::from((300, 0)),
            "",
            true,
            false,
            false,
            None,
            metrics,
            &theme,
            &rc,
            &font,
        );
        assert!(zero_h.side_borders.is_empty());

        // Texture border right side: sub_x must vary the sampled texture column;
        // shifting sub_x past outer_w clamps every pixel to the last column.
        let mut pixels = Vec::with_capacity(32 * 32 * 4);
        for y in 0..32u32 {
            for x in 0..32u32 {
                pixels.extend_from_slice(&[x as u8, y as u8, ((x * 7 + y * 13) & 0xff) as u8, 255]);
            }
        }
        let texture = crate::theme::border::BorderTexture::from_rgba(32, 32, pixels).unwrap();
        theme.active.border = BorderStyle::Texture {
            texture: std::sync::Arc::new(texture),
            fallback: Rgba::rgb(1, 2, 3),
        };
        let textured =
            render_ssd(client_sz, "", true, false, false, None, metrics, &theme, &rc, &font);
        let right_tex = &textured.side_borders[1].0;
        let mut columns_differ = false;
        for x in 1..5 {
            if pixel_at(right_tex, 0, 0) != pixel_at(right_tex, x, 0) {
                columns_differ = true;
            }
        }
        assert!(columns_differ, "textured right border must sample different columns");
        theme.active.border = side;

        // Unshaded rounded top border gets the rounded mask on top corners only;
        // bottom corners of the titlebar strip stay square.
        rc.corner_radius = 10;
        let rounded =
            render_ssd(client_sz, "", true, false, false, None, metrics, &theme, &rc, &font);
        let (tb, _, _) = rounded.titlebar.unwrap();
        assert_eq!(pixel_at(&tb, 0, 34), [0, 0, 255, 255]);
        assert_eq!(pixel_at(&tb, 0, 0)[3], 0);
    }
}
