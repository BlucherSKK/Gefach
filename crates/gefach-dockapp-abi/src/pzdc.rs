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
//! PZDCguard dockapp mode: render a host-provided texture instead of live content.

/// Per-instance PZDCguard texture state. Keeps its allocation for reuse on
/// repeated enter/exit transitions.
#[derive(Debug, Default)]
pub struct PzdcState {
    active: bool,
    width: u32,
    height: u32,
    stride: u32,
    texture: Vec<u8>,
}

impl PzdcState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Enable or disable PZDC mode and copy the host texture (premultiplied RGBA).
    ///
    /// # Safety
    /// `texture_ptr` must point to at least `stride * height` readable bytes when
    /// `active` is true and the pointer is non-null.
    pub unsafe fn set_mode(
        &mut self,
        active: bool,
        texture_ptr: *const u8,
        width: u32,
        height: u32,
        stride: u32,
    ) {
        self.active = active;
        if !active {
            return;
        }
        let valid =
            !texture_ptr.is_null() && width > 0 && height > 0 && stride >= width.saturating_mul(4);
        if !valid {
            self.width = 0;
            self.height = 0;
            self.stride = 0;
            self.texture.clear();
            return;
        }
        let Some(len) = (stride as usize).checked_mul(height as usize) else {
            self.texture.clear();
            return;
        };
        self.texture.clear();
        if self.texture.try_reserve_exact(len).is_err() {
            self.width = 0;
            self.height = 0;
            self.stride = 0;
            return;
        }
        let src = unsafe { std::slice::from_raw_parts(texture_ptr, len) };
        self.texture.extend_from_slice(src);
        self.width = width;
        self.height = height;
        self.stride = stride;
    }

    /// Fill `out` with the PZDCguard texture when active. Returns true when
    /// normal dockapp rendering must be skipped.
    pub fn render_into(&self, out: &mut [u8], out_w: u32, out_h: u32) -> bool {
        if !self.active {
            return false;
        }
        let need = (out_w as usize).saturating_mul(out_h as usize).saturating_mul(4);
        if out.len() < need || out_w == 0 || out_h == 0 {
            return true;
        }
        if self.width == 0
            || self.height == 0
            || self.texture.len() < self.stride as usize * self.height as usize
        {
            for px in out[..need].chunks_exact_mut(4) {
                px.copy_from_slice(&[0x40, 0x00, 0x00, 0xff]);
            }
            return true;
        }
        for y in 0..out_h {
            let sy = ((y as u64 * self.height as u64) / out_h as u64) as u32;
            let src_row = sy as usize * self.stride as usize;
            let dst_row = y as usize * out_w as usize * 4;
            for x in 0..out_w {
                let sx = ((x as u64 * self.width as u64) / out_w as u64) as u32;
                let si = src_row + sx as usize * 4;
                let di = dst_row + x as usize * 4;
                out[di..di + 4].copy_from_slice(&self.texture[si..si + 4]);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pzdc_state_replaces_and_scales_texture() {
        let mut state = PzdcState::new();
        assert!(!state.is_active());
        let mut out = [0u8; 4 * 4 * 4];
        assert!(!state.render_into(&mut out, 4, 4));

        // 2x2 texture: red, green / blue, white.
        let tex = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
        unsafe {
            state.set_mode(true, tex.as_ptr(), 2, 2, 8);
        }
        assert!(state.is_active());
        let mut out = [0u8; 4 * 4 * 4];
        assert!(state.render_into(&mut out, 4, 4));
        // Top-left quadrant -> red, top-right -> green, bottom-left -> blue.
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
        assert_eq!(&out[(0 * 4 + 3) * 4..(0 * 4 + 3) * 4 + 4], &[0, 255, 0, 255]);
        assert_eq!(&out[(3 * 4) * 4..(3 * 4) * 4 + 4], &[0, 0, 255, 255]);

        unsafe {
            state.set_mode(false, std::ptr::null(), 0, 0, 0);
        }
        assert!(!state.is_active());
        assert!(!state.render_into(&mut out, 4, 4));
        // Texture capacity is retained for reuse.
        assert!(state.texture.capacity() >= 16);
    }
}
