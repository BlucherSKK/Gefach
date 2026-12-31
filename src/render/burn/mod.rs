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
//! Burn-my-window animation types, GLSL ES 1.00 shaders, and CPU fallbacks.

mod cpu;
mod shaders;

pub use cpu::{
    eval_aperture_panels_pixel, eval_apparition_pixel, eval_broken_glass_pixel, eval_burn_pixel,
    eval_fire_pixel, eval_glide_pixel, eval_incinerate_pixel, eval_matrix_pixel,
    eval_rgbwarp_pixel,
};
pub use shaders::{
    APERTURE_PANELS_FRAG_SRC, APPARITION_FRAG_SRC, BROKEN_GLASS_FRAG_SRC, FIRE_FRAG_SRC,
    GLIDE_FRAG_SRC, INCINERATE_FRAG_SRC, MATRIX_FRAG_SRC, RGBWARP_FRAG_SRC,
};

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use wayland_server::backend::ObjectId;

use crate::types::{Color32F, Logical, PixelBuffer, Point, Rectangle, Size};
use crate::view::StackingLayer;

pub const DEFAULT_BURN_DURATION_MS: u64 = 600;
pub const MAX_BURN_DURATION_MS: u64 = 10_000;

static NEXT_BURN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BurnMyWindowTheme {
    #[default]
    Fire,
    DoomFire,
    RgbWarp,
    Incinerate,
    Matrix,
    Glide,
    BrokenGlass,
    Apparition,
    AperturePanels,
}

impl BurnMyWindowTheme {
    pub const ALL: [Self; 9] = [
        Self::Fire,
        Self::DoomFire,
        Self::RgbWarp,
        Self::Incinerate,
        Self::Matrix,
        Self::Glide,
        Self::BrokenGlass,
        Self::Apparition,
        Self::AperturePanels,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fire" => Some(Self::Fire),
            "doom-fire" | "doom_fire" | "doomfire" => Some(Self::DoomFire),
            "rgbwarp" | "rgb-warp" | "rgb_warp" => Some(Self::RgbWarp),
            "incinerate" => Some(Self::Incinerate),
            "matrix" => Some(Self::Matrix),
            "glide" => Some(Self::Glide),
            "broken-glass" | "broken_glass" | "brokenglass" => Some(Self::BrokenGlass),
            "apparition" => Some(Self::Apparition),
            "aperture-panels" | "aperture_panels" | "aperturepanels" => Some(Self::AperturePanels),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fire => "fire",
            Self::DoomFire => "doom-fire",
            Self::RgbWarp => "rgbwarp",
            Self::Incinerate => "incinerate",
            Self::Matrix => "matrix",
            Self::Glide => "glide",
            Self::BrokenGlass => "broken-glass",
            Self::Apparition => "apparition",
            Self::AperturePanels => "aperture-panels",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BurnDirection {
    Open,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurnPadding {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl BurnPadding {
    pub fn for_window(theme: BurnMyWindowTheme, size: Size<i32, Logical>) -> Self {
        match theme {
            BurnMyWindowTheme::Fire | BurnMyWindowTheme::DoomFire => {
                let top = (size.h / 5).clamp(24, 80);
                let side = (size.w / 24).clamp(8, 24);
                Self {
                    left: side,
                    top,
                    right: side,
                    bottom: 8,
                }
            }
            BurnMyWindowTheme::RgbWarp => Self {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            BurnMyWindowTheme::Incinerate => {
                let pad = (size.w.min(size.h) / 14).clamp(16, 40);
                Self {
                    left: pad,
                    top: pad,
                    right: pad,
                    bottom: pad,
                }
            }
            BurnMyWindowTheme::Matrix => Self {
                left: 4,
                top: (size.h / 16).clamp(12, 28),
                right: 4,
                bottom: (size.h / 8).clamp(24, 64),
            },
            BurnMyWindowTheme::Glide => {
                let sx = (size.w / 16).clamp(8, 32);
                let sy = (size.h / 16).clamp(8, 32);
                Self {
                    left: sx,
                    top: sy,
                    right: sx,
                    bottom: sy,
                }
            }
            BurnMyWindowTheme::BrokenGlass => {
                let side = (size.w / 6).clamp(32, 120);
                let top = (size.h / 10).clamp(20, 64);
                let bottom = (size.h / 4).clamp(48, 160);
                Self {
                    left: side,
                    top,
                    right: side,
                    bottom,
                }
            }
            BurnMyWindowTheme::Apparition => {
                let sx = (size.w / 10).clamp(16, 48);
                let sy = (size.h / 10).clamp(16, 48);
                Self {
                    left: sx,
                    top: sy,
                    right: sx,
                    bottom: sy,
                }
            }
            BurnMyWindowTheme::AperturePanels => {
                let side = (size.w / 24).clamp(8, 24);
                let vert = (size.h / 6).clamp(24, 96);
                Self {
                    left: side,
                    top: vert,
                    right: side,
                    bottom: vert,
                }
            }
        }
    }

    pub fn expand(self, rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        Rectangle::new(
            Point::new(rect.loc.x - self.left, rect.loc.y - self.top),
            Size::new(
                rect.size.w.saturating_add(self.left).saturating_add(self.right).max(1),
                rect.size.h.saturating_add(self.top).saturating_add(self.bottom).max(1),
            ),
        )
    }
}

/// Map a cursor position onto normalized window coordinates `[0.05, 0.95]`.
/// Falls back to center `(0.5, 0.5)` when the cursor is well outside the window.
pub fn normalized_origin(rect: Rectangle<i32, Logical>, cursor: Point<f64, Logical>) -> (f32, f32) {
    if rect.size.w <= 0 || rect.size.h <= 0 {
        return (0.5, 0.5);
    }
    let nx = (cursor.x as f32 - rect.loc.x as f32) / rect.size.w as f32;
    let ny = (cursor.y as f32 - rect.loc.y as f32) / rect.size.h as f32;
    if (-0.05..=1.05).contains(&nx) && (-0.05..=1.05).contains(&ny) {
        (nx.clamp(0.05, 0.95), ny.clamp(0.05, 0.95))
    } else {
        (0.5, 0.5)
    }
}

#[derive(Debug, Clone)]
pub struct BurnSurfacePart {
    pub surface_id: ObjectId,
    pub commit_serial: u64,
    pub pos: Point<i32, Logical>,
    pub size: Size<i32, Logical>,
    pub uv: [(f32, f32); 4],
    pub alpha: f32,
    pub clip: Option<Rectangle<i32, Logical>>,
    pub single_pixel: Option<Color32F>,
    pub shm_fallback: Option<PixelBuffer>,
}

#[derive(Debug, Clone)]
pub struct BurnWindowSnapshot {
    pub outer_rect: Rectangle<i32, Logical>,
    pub workspace: usize,
    pub omnipresent: bool,
    pub stacking: StackingLayer,
    pub ssd_titlebar: Option<(PixelBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub ssd_borders: Vec<(Rectangle<i32, Logical>, Color32F)>,
    pub ssd_border_pixels: Vec<(PixelBuffer, Point<i32, Logical>, Size<i32, Logical>)>,
    pub surfaces: Vec<BurnSurfacePart>,
}

#[derive(Debug, Clone)]
pub enum BurnSource {
    LiveView(u64),
    ClosedSnapshot(Arc<BurnWindowSnapshot>),
}

#[derive(Debug, Clone)]
pub struct BurnAnimation {
    pub id: u64,
    pub theme: BurnMyWindowTheme,
    pub direction: BurnDirection,
    pub started_at: Instant,
    pub duration_ms: u64,
    pub seed: f32,
    pub origin: (f32, f32),
    pub source: BurnSource,
    pub rect: Rectangle<i32, Logical>,
    pub workspace: usize,
    pub omnipresent: bool,
    pub stacking: StackingLayer,
    live: Arc<()>,
}

impl BurnAnimation {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        view_id: u64,
        theme: BurnMyWindowTheme,
        duration_ms: u64,
        rect: Rectangle<i32, Logical>,
        workspace: usize,
        omnipresent: bool,
        stacking: StackingLayer,
        now: Instant,
    ) -> Self {
        let id = NEXT_BURN_ID.fetch_add(1, Ordering::Relaxed);
        let seed = ((id % 997) as f32) * 0.73 + 1.17;
        Self {
            id,
            theme,
            direction: BurnDirection::Open,
            started_at: now,
            duration_ms,
            seed,
            origin: (0.5, 0.5),
            source: BurnSource::LiveView(view_id),
            rect,
            workspace,
            omnipresent,
            stacking,
            live: Arc::new(()),
        }
    }

    pub fn close(
        theme: BurnMyWindowTheme,
        duration_ms: u64,
        snapshot: BurnWindowSnapshot,
        now: Instant,
    ) -> Self {
        let id = NEXT_BURN_ID.fetch_add(1, Ordering::Relaxed);
        let seed = ((id % 997) as f32) * 0.73 + 1.17;
        let rect = snapshot.outer_rect;
        let workspace = snapshot.workspace;
        let omnipresent = snapshot.omnipresent;
        let stacking = snapshot.stacking;
        Self {
            id,
            theme,
            direction: BurnDirection::Close,
            started_at: now,
            duration_ms,
            seed,
            origin: (0.5, 0.5),
            source: BurnSource::ClosedSnapshot(Arc::new(snapshot)),
            rect,
            workspace,
            omnipresent,
            stacking,
            live: Arc::new(()),
        }
    }

    pub fn with_origin(mut self, origin: (f32, f32)) -> Self {
        self.origin = origin;
        self
    }

    pub fn owner_token(&self) -> Weak<()> {
        Arc::downgrade(&self.live)
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        if self.duration_ms == 0 {
            return 1.0;
        }
        let elapsed = now.saturating_duration_since(self.started_at);
        let dur = Duration::from_millis(self.duration_ms);
        (elapsed.as_secs_f32() / dur.as_secs_f32()).clamp(0.0, 1.0)
    }

    pub fn is_finished(&self, now: Instant) -> bool {
        self.duration_ms == 0
            || now.saturating_duration_since(self.started_at)
                >= Duration::from_millis(self.duration_ms)
    }

    pub fn padded_rect(&self) -> Rectangle<i32, Logical> {
        BurnPadding::for_window(self.theme, self.rect.size).expand(self.rect)
    }

    pub fn is_visible_on_workspace(&self, ws: usize) -> bool {
        self.omnipresent || self.workspace == ws
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_parse_and_padding() {
        assert_eq!(BurnMyWindowTheme::default(), BurnMyWindowTheme::Fire);
        assert_eq!(BurnMyWindowTheme::ALL.len(), 9);
        assert_eq!(BurnMyWindowTheme::parse("fire"), Some(BurnMyWindowTheme::Fire));
        assert_eq!(BurnMyWindowTheme::parse(" FIRE "), Some(BurnMyWindowTheme::Fire));
        assert_eq!(BurnMyWindowTheme::parse("doom-fire"), Some(BurnMyWindowTheme::DoomFire));
        assert_eq!(BurnMyWindowTheme::parse("  DOOM_FIRE "), Some(BurnMyWindowTheme::DoomFire));
        assert_eq!(BurnMyWindowTheme::parse("doomfire"), Some(BurnMyWindowTheme::DoomFire));
        assert_eq!(BurnMyWindowTheme::parse("rgbwarp"), Some(BurnMyWindowTheme::RgbWarp));
        assert_eq!(BurnMyWindowTheme::parse("rgb-warp"), Some(BurnMyWindowTheme::RgbWarp));
        assert_eq!(BurnMyWindowTheme::parse("RGB_WARP"), Some(BurnMyWindowTheme::RgbWarp));
        assert_eq!(BurnMyWindowTheme::parse("incinerate"), Some(BurnMyWindowTheme::Incinerate));
        assert_eq!(BurnMyWindowTheme::parse("matrix"), Some(BurnMyWindowTheme::Matrix));
        assert_eq!(BurnMyWindowTheme::parse("glide"), Some(BurnMyWindowTheme::Glide));
        assert_eq!(BurnMyWindowTheme::parse("broken-glass"), Some(BurnMyWindowTheme::BrokenGlass));
        assert_eq!(BurnMyWindowTheme::parse("broken_glass"), Some(BurnMyWindowTheme::BrokenGlass));
        assert_eq!(BurnMyWindowTheme::parse("brokenglass"), Some(BurnMyWindowTheme::BrokenGlass));
        assert_eq!(BurnMyWindowTheme::parse("apparition"), Some(BurnMyWindowTheme::Apparition));
        assert_eq!(
            BurnMyWindowTheme::parse("aperture-panels"),
            Some(BurnMyWindowTheme::AperturePanels)
        );
        assert_eq!(
            BurnMyWindowTheme::parse("aperture_panels"),
            Some(BurnMyWindowTheme::AperturePanels)
        );
        assert_eq!(
            BurnMyWindowTheme::parse("aperturepanels"),
            Some(BurnMyWindowTheme::AperturePanels)
        );
        assert_eq!(BurnMyWindowTheme::parse("burn"), None);
        assert_eq!(BurnMyWindowTheme::parse(""), None);

        for theme in BurnMyWindowTheme::ALL {
            assert_eq!(BurnMyWindowTheme::parse(theme.as_str()), Some(theme));
            let pad = BurnPadding::for_window(theme, Size::new(240, 200));
            assert!(pad.left >= 0 && pad.top >= 0 && pad.right >= 0 && pad.bottom >= 0);
        }

        for theme in [BurnMyWindowTheme::Fire, BurnMyWindowTheme::DoomFire] {
            let pad = BurnPadding::for_window(theme, Size::new(240, 200));
            assert_eq!(pad.left, 10);
            assert_eq!(pad.right, 10);
            assert_eq!(pad.top, 40);
            assert_eq!(pad.bottom, 8);
            let expanded = pad.expand(Rectangle::new(Point::new(100, 100), Size::new(240, 200)));
            assert_eq!(expanded, Rectangle::new(Point::new(90, 60), Size::new(260, 248)));

            let tiny = BurnPadding::for_window(theme, Size::new(20, 20));
            assert_eq!((tiny.left, tiny.top, tiny.right, tiny.bottom), (8, 24, 8, 8));
        }

        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::RgbWarp, Size::new(240, 200)),
            BurnPadding {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            }
        );
        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::Incinerate, Size::new(280, 280)),
            BurnPadding {
                left: 20,
                top: 20,
                right: 20,
                bottom: 20,
            }
        );
        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::Matrix, Size::new(240, 320)),
            BurnPadding {
                left: 4,
                top: 20,
                right: 4,
                bottom: 40,
            }
        );
        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::Glide, Size::new(320, 160)),
            BurnPadding {
                left: 20,
                top: 10,
                right: 20,
                bottom: 10,
            }
        );
        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::BrokenGlass, Size::new(300, 240)),
            BurnPadding {
                left: 50,
                top: 24,
                right: 50,
                bottom: 60,
            }
        );
        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::Apparition, Size::new(200, 300)),
            BurnPadding {
                left: 20,
                top: 30,
                right: 20,
                bottom: 30,
            }
        );
        assert_eq!(
            BurnPadding::for_window(BurnMyWindowTheme::AperturePanels, Size::new(240, 240)),
            BurnPadding {
                left: 10,
                top: 40,
                right: 10,
                bottom: 40,
            }
        );
    }

    #[test]
    fn normalized_origin_clamps_inside_and_defaults_outside() {
        let rect = Rectangle::new(Point::new(100, 200), Size::new(200, 100));
        assert_eq!(normalized_origin(rect, Point::from((200.0, 250.0))), (0.5, 0.5));
        assert_eq!(normalized_origin(rect, Point::from((100.0, 200.0))), (0.05, 0.05));
        assert_eq!(normalized_origin(rect, Point::from((300.0, 300.0))), (0.95, 0.95));
        assert_eq!(normalized_origin(rect, Point::from((92.0, 210.0))), (0.05, 0.1));
        assert_eq!(normalized_origin(rect, Point::from((0.0, 0.0))), (0.5, 0.5));
        assert_eq!(normalized_origin(rect, Point::from((200.0, 500.0))), (0.5, 0.5));
        let empty = Rectangle::new(Point::new(0, 0), Size::new(0, 0));
        assert_eq!(normalized_origin(empty, Point::from((0.0, 0.0))), (0.5, 0.5));
    }

    #[test]
    fn animation_timing_and_clamping() {
        let start = Instant::now();
        let rect = Rectangle::new(Point::new(10, 20), Size::new(200, 100));
        let anim = BurnAnimation::open(
            7,
            BurnMyWindowTheme::Fire,
            500,
            rect,
            0,
            false,
            StackingLayer::Normal,
            start,
        )
        .with_origin((0.8, 0.2));
        assert_eq!(anim.origin, (0.8, 0.2));
        assert_eq!(anim.progress_at(start), 0.0);
        assert!(!anim.is_finished(start));
        assert!((anim.progress_at(start + Duration::from_millis(250)) - 0.5).abs() < 1e-3);
        assert_eq!(anim.progress_at(start + Duration::from_millis(900)), 1.0);
        assert!(anim.is_finished(start + Duration::from_millis(500)));

        let zero = BurnAnimation::open(
            8,
            BurnMyWindowTheme::DoomFire,
            0,
            rect,
            0,
            false,
            StackingLayer::Normal,
            start,
        );
        assert_eq!(zero.origin, (0.5, 0.5));
        assert_eq!(zero.progress_at(start), 1.0);
        assert!(zero.is_finished(start));
    }

    #[test]
    fn fire_cpu_eval_endpoints_and_flames_above_top() {
        let w = 64i32;
        let h = 64i32;
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for _ in 0..w {
                if y < h / 2 {
                    bgra.extend_from_slice(&[255, 0, 0, 255]); // blue top
                } else {
                    bgra.extend_from_slice(&[0, 255, 0, 255]); // green bottom
                }
            }
        }
        let seed = 3.14;

        for pixelated in [false, true] {
            // Endpoints: close
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 0.0, false, pixelated, seed),
                [255, 0, 0, 255]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.8, 0.0, false, pixelated, seed),
                [0, 255, 0, 255]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 1.0, false, pixelated, seed),
                [0, 0, 0, 0]
            );

            // Endpoints: open
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 0.0, true, pixelated, seed),
                [0, 0, 0, 0]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.2, 1.0, true, pixelated, seed),
                [255, 0, 0, 255]
            );
            assert_eq!(
                eval_fire_pixel(&bgra, w, h, 0.5, 0.8, 1.0, true, pixelated, seed),
                [0, 255, 0, 255]
            );

            // Mid-progress close: top survives blue, bottom is gone, middle has fire (r > b).
            let top = eval_fire_pixel(&bgra, w, h, 0.5, 0.05, 0.5, false, pixelated, seed);
            assert!(
                top[0] > 200 && top[3] == 255,
                "close top stays blue (pixelated={pixelated}), got {top:?}"
            );
            let bottom = eval_fire_pixel(&bgra, w, h, 0.5, 0.95, 0.5, false, pixelated, seed);
            assert_eq!(
                bottom[3], 0,
                "close bottom is burned away (pixelated={pixelated}), got {bottom:?}"
            );

            let mut saw_fire = false;
            for yi in 0..h {
                let v = (yi as f32 + 0.5) / h as f32;
                let px = eval_fire_pixel(&bgra, w, h, 0.5, v, 0.5, false, pixelated, seed);
                if px[3] > 128 && px[2] > px[0].saturating_add(40) {
                    saw_fire = true;
                    break;
                }
            }
            assert!(saw_fire, "mid-progress close should draw fire pixels (pixelated={pixelated})");

            // Mid-progress open: bottom revealed green, top still transparent.
            let open_top = eval_fire_pixel(&bgra, w, h, 0.5, 0.05, 0.5, true, pixelated, seed);
            assert_eq!(
                open_top[3], 0,
                "open top not revealed yet (pixelated={pixelated}), got {open_top:?}"
            );
            let open_bottom = eval_fire_pixel(&bgra, w, h, 0.5, 0.95, 0.5, true, pixelated, seed);
            assert!(
                open_bottom[1] > 200 && open_bottom[3] == 255,
                "open bottom revealed green (pixelated={pixelated}), got {open_bottom:?}"
            );

            // Near the end of close (burn front at top edge), flames lick above v < 0.0.
            let mut saw_flame_above = false;
            for yi in -16..0 {
                let v = (yi as f32 + 0.5) / h as f32;
                for xi in 0..w {
                    let u = (xi as f32 + 0.5) / w as f32;
                    let px = eval_fire_pixel(&bgra, w, h, u, v, 0.78, false, pixelated, seed);
                    if px[3] > 20 && px[2] > px[0] {
                        saw_flame_above = true;
                        break;
                    }
                }
                if saw_flame_above {
                    break;
                }
            }
            assert!(
                saw_flame_above,
                "flames should lick above the top edge (v < 0.0, pixelated={pixelated})"
            );
        }

        // Pixelated doom-fire keeps each 4x4 cell uniform in the fire band.
        let mut checked_uniform_cell = false;
        for by in 0..(h / 4) {
            for bx in 0..(w / 4) {
                let u0 = (bx * 4) as f32 + 0.5;
                let v0 = (by * 4) as f32 + 0.5;
                let base = eval_fire_pixel(
                    &bgra,
                    w,
                    h,
                    u0 / w as f32,
                    v0 / h as f32,
                    0.5,
                    false,
                    true,
                    seed,
                );
                if base[3] == 255 && base[2] > base[0].saturating_add(40) {
                    checked_uniform_cell = true;
                    for dy in 0..4 {
                        for dx in 0..4 {
                            let u = ((bx * 4 + dx) as f32 + 0.5) / w as f32;
                            let v = ((by * 4 + dy) as f32 + 0.5) / h as f32;
                            let px = eval_fire_pixel(&bgra, w, h, u, v, 0.5, false, true, seed);
                            assert_eq!(
                                px, base,
                                "doom-fire 4x4 cell ({bx}, {by}) should be uniform at ({dx}, {dy})"
                            );
                        }
                    }
                }
            }
        }
        assert!(checked_uniform_cell, "expected at least one 4x4 fire cell in doom-fire");

        // Above the top edge (v < 0.0), doom-fire has binary alpha (0 or 255) while fire has soft alpha.
        let mut saw_soft_alpha = false;
        for yi in -16..0 {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in 0..w {
                let u = (xi as f32 + 0.5) / w as f32;
                let smooth_px = eval_fire_pixel(&bgra, w, h, u, v, 0.78, false, false, seed);
                if smooth_px[3] > 0 && smooth_px[3] < 255 {
                    saw_soft_alpha = true;
                }
                let doom_px = eval_fire_pixel(&bgra, w, h, u, v, 0.78, false, true, seed);
                assert!(
                    doom_px[3] == 0 || doom_px[3] == 255,
                    "doom-fire alpha above window must be binary, got {doom_px:?}"
                );
            }
        }
        assert!(saw_soft_alpha, "smooth fire should emit semi-transparent alpha above the window");
    }

    #[test]
    fn new_themes_cpu_eval_endpoints_and_distinct_midframes() {
        let w = 64i32;
        let h = 64i32;
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for _ in 0..w {
                if y < h / 2 {
                    bgra.extend_from_slice(&[255, 0, 0, 255]); // blue top
                } else {
                    bgra.extend_from_slice(&[0, 255, 0, 255]); // green bottom
                }
            }
        }
        let seed = 2.71;
        let origin = (0.85, 0.15);

        let new_themes = [
            BurnMyWindowTheme::RgbWarp,
            BurnMyWindowTheme::Incinerate,
            BurnMyWindowTheme::Matrix,
            BurnMyWindowTheme::Glide,
            BurnMyWindowTheme::BrokenGlass,
            BurnMyWindowTheme::Apparition,
            BurnMyWindowTheme::AperturePanels,
        ];

        for theme in new_themes {
            assert_eq!(
                eval_burn_pixel(theme, &bgra, w, h, 0.5, 0.2, 0.0, false, seed, origin),
                [255, 0, 0, 255],
                "{theme:?} close 0.0 top"
            );
            assert_eq!(
                eval_burn_pixel(theme, &bgra, w, h, 0.5, 0.8, 0.0, false, seed, origin),
                [0, 255, 0, 255],
                "{theme:?} close 0.0 bottom"
            );
            assert_eq!(
                eval_burn_pixel(theme, &bgra, w, h, 0.5, 0.2, 1.0, false, seed, origin),
                [0, 0, 0, 0],
                "{theme:?} close 1.0"
            );
            assert_eq!(
                eval_burn_pixel(theme, &bgra, w, h, 0.5, 0.2, 0.0, true, seed, origin),
                [0, 0, 0, 0],
                "{theme:?} open 0.0"
            );
            assert_eq!(
                eval_burn_pixel(theme, &bgra, w, h, 0.5, 0.2, 1.0, true, seed, origin),
                [255, 0, 0, 255],
                "{theme:?} open 1.0 top"
            );
            assert_eq!(
                eval_burn_pixel(theme, &bgra, w, h, 0.5, 0.8, 1.0, true, seed, origin),
                [0, 255, 0, 255],
                "{theme:?} open 1.0 bottom"
            );

            // Check premultiplied invariant and non-empty mid-frame inside window.
            let mut visible = 0usize;
            for yi in 0..h {
                let v = (yi as f32 + 0.5) / h as f32;
                for xi in 0..w {
                    let u = (xi as f32 + 0.5) / w as f32;
                    let px = eval_burn_pixel(theme, &bgra, w, h, u, v, 0.45, false, seed, origin);
                    assert!(
                        px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3],
                        "{theme:?} violated premultiplied invariant at ({xi},{yi}): {px:?}"
                    );
                    if px[3] > 0 {
                        visible += 1;
                    }
                }
            }
            assert!(visible > 0, "{theme:?} mid-frame should contain visible pixels");
        }

        // 1. RgbWarp: chromatic split diverges from pure blue/green source colors.
        let mut saw_chroma = false;
        for yi in 0..h {
            let v = (yi as f32 + 0.5) / h as f32;
            let px = eval_burn_pixel(
                BurnMyWindowTheme::RgbWarp,
                &bgra,
                w,
                h,
                0.5,
                v,
                0.5,
                false,
                seed,
                origin,
            );
            if px[3] > 60 && px[0] > 30 && px[1] > 30 {
                saw_chroma = true;
                break;
            }
        }
        assert!(saw_chroma, "rgbwarp should produce chromatic split (cyan/mixed channels)");

        // 2. Incinerate: burned-away near origin and fiery rim pixels (r > b + 40).
        let near_orig = eval_burn_pixel(
            BurnMyWindowTheme::Incinerate,
            &bgra,
            w,
            h,
            origin.0,
            origin.1,
            0.5,
            false,
            seed,
            origin,
        );
        assert!(near_orig[3] < 160, "incinerate should burn away near origin, got {near_orig:?}");
        let mut saw_ember = false;
        for yi in 0..h {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in 0..w {
                let u = (xi as f32 + 0.5) / w as f32;
                let px = eval_burn_pixel(
                    BurnMyWindowTheme::Incinerate,
                    &bgra,
                    w,
                    h,
                    u,
                    v,
                    0.5,
                    false,
                    seed,
                    origin,
                );
                if px[3] > 80 && px[2] > px[0].saturating_add(40) {
                    saw_ember = true;
                    break;
                }
            }
            if saw_ember {
                break;
            }
        }
        assert!(saw_ember, "incinerate should emit glowing ember rim pixels");

        // 3. Matrix: green rain pixels including trailing rain below bottom edge (v > 1.0).
        let mut saw_rain_below = false;
        for yi in h..(h + 24) {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in 0..w {
                let u = (xi as f32 + 0.5) / w as f32;
                let px = eval_burn_pixel(
                    BurnMyWindowTheme::Matrix,
                    &bgra,
                    w,
                    h,
                    u,
                    v,
                    0.75,
                    false,
                    seed,
                    origin,
                );
                if px[3] > 40
                    && px[1] > px[2].saturating_add(40)
                    && px[1] > px[0].saturating_add(40)
                {
                    saw_rain_below = true;
                    break;
                }
            }
            if saw_rain_below {
                break;
            }
        }
        assert!(saw_rain_below, "matrix should emit green rain below the bottom edge");

        // 4. Glide: semi-transparent pixels and tilted top-edge narrowing.
        let glide_corner = eval_burn_pixel(
            BurnMyWindowTheme::Glide,
            &bgra,
            w,
            h,
            0.02,
            0.05,
            0.5,
            false,
            seed,
            origin,
        );
        let glide_center = eval_burn_pixel(
            BurnMyWindowTheme::Glide,
            &bgra,
            w,
            h,
            0.5,
            0.5,
            0.5,
            false,
            seed,
            origin,
        );
        assert_eq!(glide_corner[3], 0, "glide top corner tilts inward and becomes empty");
        assert!(
            glide_center[3] > 0 && glide_center[3] < 255,
            "glide center should be semi-transparent, got {glide_center:?}"
        );

        // 5. BrokenGlass: shards fly outside window and leave gaps inside.
        let mut saw_gap_inside = false;
        for yi in 0..h {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in 0..w {
                let u = (xi as f32 + 0.5) / w as f32;
                let px = eval_burn_pixel(
                    BurnMyWindowTheme::BrokenGlass,
                    &bgra,
                    w,
                    h,
                    u,
                    v,
                    0.5,
                    false,
                    seed,
                    origin,
                );
                if px[3] == 0 {
                    saw_gap_inside = true;
                    break;
                }
            }
            if saw_gap_inside {
                break;
            }
        }
        let mut saw_shard_outside = false;
        for yi in h..(h + 40) {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in -16..(w + 16) {
                let u = (xi as f32 + 0.5) / w as f32;
                let px = eval_burn_pixel(
                    BurnMyWindowTheme::BrokenGlass,
                    &bgra,
                    w,
                    h,
                    u,
                    v,
                    0.5,
                    false,
                    seed,
                    origin,
                );
                if px[3] > 20 {
                    saw_shard_outside = true;
                    break;
                }
            }
            if saw_shard_outside {
                break;
            }
        }
        assert!(saw_gap_inside, "broken-glass should leave gaps inside the window");
        assert!(saw_shard_outside, "broken-glass should draw shards outside the window");

        // 6. Apparition: warped corners vanish while center has partial transparency.
        let app_corner = eval_burn_pixel(
            BurnMyWindowTheme::Apparition,
            &bgra,
            w,
            h,
            0.02,
            0.02,
            0.5,
            false,
            seed,
            origin,
        );
        let app_center = eval_burn_pixel(
            BurnMyWindowTheme::Apparition,
            &bgra,
            w,
            h,
            0.5,
            0.5,
            0.5,
            false,
            seed,
            origin,
        );
        assert_eq!(app_corner[3], 0, "apparition corner gets sucked inward");
        assert!(
            app_center[3] > 0 && app_center[3] < 255,
            "apparition center should be partially transparent, got {app_center:?}"
        );

        // 7. AperturePanels: outer columns vanish earlier than center and columns protrude vertically.
        // For w = 64, cols = 6; sample centers of column 0 (outer) and column 3 (inner) to avoid the seam.
        let outer = eval_burn_pixel(
            BurnMyWindowTheme::AperturePanels,
            &bgra,
            w,
            h,
            0.5 / 6.0,
            0.5,
            0.62,
            false,
            seed,
            origin,
        );
        let center = eval_burn_pixel(
            BurnMyWindowTheme::AperturePanels,
            &bgra,
            w,
            h,
            3.5 / 6.0,
            0.5,
            0.62,
            false,
            seed,
            origin,
        );
        assert_eq!(outer[3], 0, "aperture-panels outer column should vanish before center");
        assert!(center[3] > 100, "aperture-panels center should remain visible, got {center:?}");

        let mut saw_protrusion = false;
        for yi in (-12..0).chain(h..(h + 12)) {
            let v = (yi as f32 + 0.5) / h as f32;
            for xi in 0..w {
                let u = (xi as f32 + 0.5) / w as f32;
                let px = eval_burn_pixel(
                    BurnMyWindowTheme::AperturePanels,
                    &bgra,
                    w,
                    h,
                    u,
                    v,
                    0.4,
                    false,
                    seed,
                    origin,
                );
                if px[3] > 20 {
                    saw_protrusion = true;
                    break;
                }
            }
            if saw_protrusion {
                break;
            }
        }
        assert!(saw_protrusion, "aperture-panels pistons should protrude beyond window edges");
    }
}
