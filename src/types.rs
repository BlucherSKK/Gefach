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
//! Core geometry, color, transform, buffer, and serial types for Gefach's custom stack.

use std::fmt;
use std::marker::PhantomData;
use std::ops::{Add, Deref, Sub};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use wayland_server::protocol::wl_output::{Subpixel as WlSubpixel, Transform as WlTransform};

// ─── Coordinate spaces ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Logical;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Physical;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Buffer;

// ─── Scale ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub x: f64,
    pub y: f64,
}

impl Scale {
    pub const fn uniform(value: f64) -> Self {
        Self {
            x: value,
            y: value,
        }
    }

    pub fn from_scalar(value: f64) -> Self {
        Self::uniform(if value > 0.0 {
            value
        } else {
            1.0
        })
    }
}

impl Default for Scale {
    fn default() -> Self {
        Self::uniform(1.0)
    }
}

impl From<f64> for Scale {
    fn from(v: f64) -> Self {
        Self::from_scalar(v)
    }
}

// ─── Point ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Point<N, K = Logical> {
    pub x: N,
    pub y: N,
    pub _kind: PhantomData<K>,
}

impl<N, K> Point<N, K> {
    pub const fn new(x: N, y: N) -> Self {
        Self {
            x,
            y,
            _kind: PhantomData,
        }
    }
}

impl<N: Default, K> Default for Point<N, K> {
    fn default() -> Self {
        Self::new(N::default(), N::default())
    }
}

impl<N, K> From<(N, N)> for Point<N, K> {
    fn from((x, y): (N, N)) -> Self {
        Self::new(x, y)
    }
}

impl<N, K> From<Point<N, K>> for (N, N) {
    fn from(p: Point<N, K>) -> Self {
        (p.x, p.y)
    }
}

impl<N: Add<Output = N>, K> Add for Point<N, K> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl<N: Sub<Output = N>, K> Sub for Point<N, K> {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl<K> Point<i32, K> {
    pub fn to_f64(self) -> Point<f64, K> {
        Point::new(self.x as f64, self.y as f64)
    }

    pub fn to_physical_precise_round(self, scale: Scale) -> Point<i32, Physical> {
        Point::new(
            (self.x as f64 * scale.x).round() as i32,
            (self.y as f64 * scale.y).round() as i32,
        )
    }
}

impl<K> Point<f64, K> {
    pub fn to_i32_round(self) -> Point<i32, K> {
        Point::new(self.x.round() as i32, self.y.round() as i32)
    }

    pub fn to_physical_precise_round(self, scale: Scale) -> Point<i32, Physical> {
        Point::new((self.x * scale.x).round() as i32, (self.y * scale.y).round() as i32)
    }
}

// ─── Size ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Size<N, K = Logical> {
    pub w: N,
    pub h: N,
    pub _kind: PhantomData<K>,
}

impl<N, K> Size<N, K> {
    pub const fn new(w: N, h: N) -> Self {
        Self {
            w,
            h,
            _kind: PhantomData,
        }
    }
}

impl<N: Default, K> Default for Size<N, K> {
    fn default() -> Self {
        Self::new(N::default(), N::default())
    }
}

impl<N, K> From<(N, N)> for Size<N, K> {
    fn from((w, h): (N, N)) -> Self {
        Self::new(w, h)
    }
}

impl<N, K> From<Size<N, K>> for (N, N) {
    fn from(s: Size<N, K>) -> Self {
        (s.w, s.h)
    }
}

impl<K> Size<i32, K> {
    pub fn to_physical_precise_round(self, scale: Scale) -> Size<i32, Physical> {
        Size::new(
            (self.w as f64 * scale.x).round() as i32,
            (self.h as f64 * scale.y).round() as i32,
        )
    }

    pub fn area(self) -> i64 {
        (self.w.max(0) as i64) * (self.h.max(0) as i64)
    }
}

// ─── Rectangle ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rectangle<N, K = Logical> {
    pub loc: Point<N, K>,
    pub size: Size<N, K>,
}

impl<N, K> Rectangle<N, K> {
    pub const fn new(loc: Point<N, K>, size: Size<N, K>) -> Self {
        Self {
            loc,
            size,
        }
    }
}

impl<N: Default, K> Default for Rectangle<N, K> {
    fn default() -> Self {
        Self::new(Point::default(), Size::default())
    }
}

impl<N: Default, K> Rectangle<N, K> {
    pub fn from_size(size: Size<N, K>) -> Self {
        Self::new(Point::default(), size)
    }
}

impl<K> Rectangle<i32, K> {
    pub fn contains(&self, pt: Point<i32, K>) -> bool {
        pt.x >= self.loc.x
            && pt.y >= self.loc.y
            && pt.x < self.loc.x + self.size.w
            && pt.y < self.loc.y + self.size.h
    }

    pub fn contains_f64(&self, pt: Point<f64, K>) -> bool {
        pt.x >= self.loc.x as f64
            && pt.y >= self.loc.y as f64
            && pt.x < (self.loc.x + self.size.w) as f64
            && pt.y < (self.loc.y + self.size.h) as f64
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let x1 = self.loc.x.max(other.loc.x);
        let y1 = self.loc.y.max(other.loc.y);
        let x2 = (self.loc.x + self.size.w).min(other.loc.x + other.size.w);
        let y2 = (self.loc.y + self.size.h).min(other.loc.y + other.size.h);
        if x2 > x1 && y2 > y1 {
            Some(Self::new(Point::new(x1, y1), Size::new(x2 - x1, y2 - y1)))
        } else {
            None
        }
    }

    pub fn to_physical_precise_round(self, scale: Scale) -> Rectangle<i32, Physical> {
        Rectangle::new(
            self.loc.to_physical_precise_round(scale),
            self.size.to_physical_precise_round(scale),
        )
    }
}

// ─── Transform ────────────────────────────────────────────────────────────────

/// Display rotation / reflection matching `wl_output::Transform` (0..=7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Transform {
    #[default]
    Normal,
    _90,
    _180,
    _270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub fn swaps_axes(self) -> bool {
        matches!(self, Self::_90 | Self::_270 | Self::Flipped90 | Self::Flipped270)
    }

    pub fn transform_size(self, w: i32, h: i32) -> (i32, i32) {
        if self.swaps_axes() {
            (h, w)
        } else {
            (w, h)
        }
    }

    pub fn to_wl_transform(self) -> WlTransform {
        match self {
            Self::Normal => WlTransform::Normal,
            Self::_90 => WlTransform::_90,
            Self::_180 => WlTransform::_180,
            Self::_270 => WlTransform::_270,
            Self::Flipped => WlTransform::Flipped,
            Self::Flipped90 => WlTransform::Flipped90,
            Self::Flipped180 => WlTransform::Flipped180,
            Self::Flipped270 => WlTransform::Flipped270,
        }
    }

    pub fn from_wl_transform(t: WlTransform) -> Self {
        match t {
            WlTransform::Normal => Self::Normal,
            WlTransform::_90 => Self::_90,
            WlTransform::_180 => Self::_180,
            WlTransform::_270 => Self::_270,
            WlTransform::Flipped => Self::Flipped,
            WlTransform::Flipped90 => Self::Flipped90,
            WlTransform::Flipped180 => Self::Flipped180,
            WlTransform::Flipped270 => Self::Flipped270,
            _ => Self::Normal,
        }
    }

    /// Column-major 3x3 matrix mapping normalized output coords [-1, 1] -> rotated framebuffer coords [-1, 1].
    pub fn to_gl_matrix3(self) -> [f32; 9] {
        // Maps (x, y) in NDC with Y-up for GL framebuffer scanout.
        match self {
            Self::Normal => [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            Self::_90 => [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            Self::_180 => [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
            Self::_270 => [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            Self::Flipped => [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            Self::Flipped90 => [0.0, -1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            Self::Flipped180 => [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
            Self::Flipped270 => [0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        }
    }
}

impl fmt::Display for Transform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Normal => f.write_str("normal"),
            Self::_90 => f.write_str("90"),
            Self::_180 => f.write_str("180"),
            Self::_270 => f.write_str("270"),
            Self::Flipped => f.write_str("flipped"),
            Self::Flipped90 => f.write_str("flipped-90"),
            Self::Flipped180 => f.write_str("flipped-180"),
            Self::Flipped270 => f.write_str("flipped-270"),
        }
    }
}

// ─── Subpixel ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Subpixel {
    #[default]
    Unknown,
    None,
    HorizontalRgb,
    HorizontalBgr,
    VerticalRgb,
    VerticalBgr,
}

impl Subpixel {
    pub fn to_wl_subpixel(self) -> WlSubpixel {
        match self {
            Self::Unknown => WlSubpixel::Unknown,
            Self::None => WlSubpixel::None,
            Self::HorizontalRgb => WlSubpixel::HorizontalRgb,
            Self::HorizontalBgr => WlSubpixel::HorizontalBgr,
            Self::VerticalRgb => WlSubpixel::VerticalRgb,
            Self::VerticalBgr => WlSubpixel::VerticalBgr,
        }
    }
}

// ─── Color32F ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color32F {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color32F {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self {
            r,
            g,
            b,
            a,
        }
    }

    pub fn components(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

// ─── Fourcc ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fourcc(pub u32);

impl Fourcc {
    pub const XRGB8888: Self = Self(drm_fourcc::DrmFourcc::Xrgb8888 as u32);
    pub const ARGB8888: Self = Self(drm_fourcc::DrmFourcc::Argb8888 as u32);
    pub const XBGR8888: Self = Self(drm_fourcc::DrmFourcc::Xbgr8888 as u32);
    pub const ABGR8888: Self = Self(drm_fourcc::DrmFourcc::Abgr8888 as u32);

    pub fn to_drm_fourcc(self) -> Option<drm_fourcc::DrmFourcc> {
        drm_fourcc::DrmFourcc::try_from(self.0).ok()
    }

    pub fn as_string(self) -> String {
        let bytes = self.0.to_le_bytes();
        bytes
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '?'
                }
            })
            .collect()
    }
}

impl fmt::Display for Fourcc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_string())
    }
}

// ─── CursorIcon ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CursorIcon {
    #[default]
    Default,
    Pointer,
    Text,
    Grab,
    Grabbing,
    Move,
    AllScroll,
    EResize,
    WResize,
    EwResize,
    NResize,
    SResize,
    NsResize,
    NwResize,
    SeResize,
    NwseResize,
    NeResize,
    SwResize,
    NeswResize,
}

// ─── PixelBuffer ──────────────────────────────────────────────────────────────

/// CPU pixels shared by every clone of a [`PixelBuffer`].
///
/// The GL cache keeps a texture alive from [`PixelBuffer::texture_owner`], so
/// this vec can be dropped after the upload on a single GPU.
#[derive(Debug)]
struct PixelData {
    data: Vec<u8>,
}

impl Drop for PixelData {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        if !data.is_empty() || data.capacity() != 0 {
            crate::render::pool::return_buffer(data);
        }
    }
}

#[derive(Clone, Debug)]
pub struct PixelBytes {
    data: Arc<Mutex<PixelData>>,
}

impl PartialEq for PixelBytes {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.data, &other.data) {
            return true;
        }
        let a = self.lock();
        let b = other.lock();
        *a == *b
    }
}

impl PixelBytes {
    fn new(data: Vec<u8>) -> Self {
        Self {
            data: Arc::new(Mutex::new(PixelData {
                data,
            })),
        }
    }

    pub fn lock(&self) -> PixelGuard<'_> {
        PixelGuard {
            guard: self.data.lock().unwrap_or_else(|err| err.into_inner()),
        }
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.lock().to_vec()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Drop the CPU copy. Clones share this vec, so every holder sees it go.
    pub fn discard(&self) {
        let mut guard = self.data.lock().unwrap_or_else(|err| err.into_inner());
        let data = std::mem::take(&mut guard.data);
        if !data.is_empty() || data.capacity() != 0 {
            crate::render::pool::return_buffer(data);
        }
    }
}

pub struct PixelGuard<'a> {
    guard: MutexGuard<'a, PixelData>,
}

impl Deref for PixelGuard<'_> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.guard.data
    }
}

/// Shared ARGB8888 / XRGB8888 premultiplied pixel buffer with unique ID for GPU texture caching.
#[derive(Debug, Clone)]
pub struct PixelBuffer {
    pub id: u64,
    pub bytes: PixelBytes,
    /// Empty token. The GL cache holds a [`Weak`] to it, not to the pixels.
    live: Arc<()>,
    pub width: i32,
    pub height: i32,
    pub format: Fourcc,
    pub scale: i32,
}

static NEXT_PIXEL_BUF_ID: AtomicU64 = AtomicU64::new(1);

impl PixelBuffer {
    /// Allocate a pixel buffer through the retained CPU pool.
    /// Returns `None` and requests PZDCguard when the allocation fails.
    pub fn try_from_slice(
        data: &[u8],
        format: Fourcc,
        size: (i32, i32),
        scale: i32,
        _transform: Transform,
    ) -> Option<Self> {
        let id = NEXT_PIXEL_BUF_ID.fetch_add(1, Ordering::Relaxed);
        let mut bytes = crate::render::pool::take_buffer(data.len())?;
        bytes.extend_from_slice(data);
        Some(Self {
            id,
            bytes: PixelBytes::new(bytes),
            live: Arc::new(()),
            width: size.0.max(1),
            height: size.1.max(1),
            format,
            scale: scale.max(1),
        })
    }

    pub fn from_slice(
        data: &[u8],
        format: Fourcc,
        size: (i32, i32),
        scale: i32,
        transform: Transform,
    ) -> Self {
        Self::try_from_slice(data, format, size, scale, transform).unwrap_or_else(|| {
            let id = NEXT_PIXEL_BUF_ID.fetch_add(1, Ordering::Relaxed);
            Self {
                id,
                bytes: PixelBytes::new(Vec::new()),
                live: Arc::new(()),
                width: size.0.max(1),
                height: size.1.max(1),
                format,
                scale: scale.max(1),
            }
        })
    }

    /// Take ownership of a `tiny_skia::Pixmap` (premultiplied RGBA bytes) without copying or swizzling.
    pub fn from_pixmap(pixmap: tiny_skia::Pixmap) -> Self {
        let id = NEXT_PIXEL_BUF_ID.fetch_add(1, Ordering::Relaxed);
        let width = (pixmap.width() as i32).max(1);
        let height = (pixmap.height() as i32).max(1);
        Self {
            id,
            bytes: PixelBytes::new(pixmap.take()),
            live: Arc::new(()),
            width,
            height,
            format: Fourcc::ABGR8888,
            scale: 1,
        }
    }

    /// Token that stays alive for as long as this buffer (and its clones) exist.
    pub fn texture_owner(&self) -> Weak<()> {
        Arc::downgrade(&self.live)
    }

    pub fn size(&self) -> Size<i32, Logical> {
        Size::new(self.width / self.scale.max(1), self.height / self.scale.max(1))
    }

    pub fn stride(&self) -> i32 {
        self.width * 4
    }
}

// ─── Serial counter ───────────────────────────────────────────────────────────

static SERIAL_COUNTER: AtomicU32 = AtomicU32::new(1);

pub fn next_serial() -> u32 {
    SERIAL_COUNTER.fetch_add(1, Ordering::Relaxed)
}
