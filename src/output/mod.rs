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
//! Output state management for gefach (supports multiple monitors, rotation, refresh pacing).

pub mod layout;
pub mod wlr_output_mgmt;

use std::time::{Duration, Instant};

use crate::types::{Logical, Point, Rectangle, Size, Subpixel, Transform};
use crate::wayland::layer_shell::LayerMap;
use crate::wayland::output::{OutputHandle, OutputMode};
use wayland_server::DisplayHandle;

use crate::config::RcXml;
use layout::logical_output_size;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputModeInfo {
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    pub preferred: bool,
}

impl OutputModeInfo {
    pub fn to_wl_mode(self) -> OutputMode {
        OutputMode {
            size: Size::new(self.width, self.height),
            refresh: self.refresh_mhz,
        }
    }

    pub fn frame_interval(self) -> Duration {
        let hz = (self.refresh_mhz as f64 / 1000.0).clamp(1.0, 480.0);
        Duration::from_secs_f64(1.0 / hz)
    }
}

pub struct OutputState {
    pub name: String,
    pub description: String,
    pub physical_size: (i32, i32),
    pub output: OutputHandle,
    pub layer_map: LayerMap,
    pub available_modes: Vec<OutputModeInfo>,
    pub current_mode: Option<OutputModeInfo>,
    pub position: Point<i32, Logical>,
    pub transform: Transform,
    pub scale: f64,
    pub enabled: bool,
    pub primary: bool,
    pub power_on: bool,
    pub usable_area: Rectangle<i32, Logical>,
    pub next_frame_due: Instant,
    pub pending_mode_change: Option<OutputModeInfo>,
    /// DRM gamma LUT length. Zero until the DRM backend reports a CRTC.
    pub gamma_size: u32,
    /// Pending red, green, and blue ramps for `zwlr_gamma_control_v1`.
    pub gamma_ramp: Option<(Vec<u16>, Vec<u16>, Vec<u16>)>,
    /// The DRM backend still has to program `gamma_ramp`.
    pub gamma_dirty: bool,
}

impl OutputState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        display: &DisplayHandle,
        name: String,
        description: String,
        physical_size: (i32, i32),
        subpixel: Subpixel,
        available_modes: Vec<OutputModeInfo>,
        initial_mode: OutputModeInfo,
        position: Point<i32, Logical>,
        transform: Transform,
        scale: f64,
        primary: bool,
    ) -> Self {
        let output = OutputHandle::new(
            name.clone(),
            "gefach".to_string(),
            description.clone(),
            physical_size,
            subpixel,
        );
        output.create_global(display);

        for mode in &available_modes {
            output.add_mode(mode.to_wl_mode());
        }
        let wl_mode = initial_mode.to_wl_mode();
        output.change_current_state(Some(wl_mode), Some(transform), Some(scale), Some(position));
        if let Some(pref) = available_modes.iter().find(|m| m.preferred) {
            output.set_preferred(pref.to_wl_mode());
        } else {
            output.set_preferred(wl_mode);
        }

        let logical_size =
            logical_output_size(initial_mode.width, initial_mode.height, transform, scale);
        let usable_area = Rectangle::new(position, logical_size);

        Self {
            name,
            description,
            physical_size,
            output,
            layer_map: LayerMap::new(),
            available_modes,
            current_mode: Some(initial_mode),
            position,
            transform,
            scale,
            enabled: true,
            primary,
            power_on: true,
            usable_area,
            next_frame_due: Instant::now(),
            pending_mode_change: None,
            gamma_size: 0,
            gamma_ramp: None,
            gamma_dirty: false,
        }
    }

    pub fn logical_geometry(&self) -> Rectangle<i32, Logical> {
        let Some(mode) = self.current_mode else {
            return Rectangle::new(self.position, Size::from((1, 1)));
        };
        let sz = logical_output_size(mode.width, mode.height, self.transform, self.scale);
        Rectangle::new(self.position, sz)
    }

    pub fn apply_state_to_wayland(&mut self) {
        if let Some(mode) = self.current_mode {
            self.output.change_current_state(
                Some(mode.to_wl_mode()),
                Some(self.transform),
                Some(self.scale),
                Some(self.position),
            );
        }
    }

    pub fn refresh_interval(&self) -> Duration {
        self.current_mode
            .map(|m| m.frame_interval())
            .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 60.0))
    }

    pub fn recompute_usable_area(&mut self, rc: &RcXml) {
        let mut rect = self.logical_geometry();
        for m in &rc.margins {
            let applies = match &m.output {
                None => true,
                Some(target) => target.eq_ignore_ascii_case(&self.name),
            };
            if applies {
                rect.loc.x += m.left;
                rect.loc.y += m.top;
                rect.size.w = (rect.size.w - m.left - m.right).max(1);
                rect.size.h = (rect.size.h - m.top - m.bottom).max(1);
            }
        }
        self.usable_area = rect;
    }
}
