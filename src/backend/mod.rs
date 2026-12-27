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
//! Compositor backend selection and implementations (`udev`/DRM, `winit`, `headless`).

pub mod headless;
pub mod udev;
#[cfg(feature = "winit-backend")]
pub mod winit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Auto,
    Drm,
    Winit,
    Headless,
}

impl BackendKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "drm" | "udev" | "kms" => Some(Self::Drm),
            "winit" | "nested" => Some(Self::Winit),
            "headless" => Some(Self::Headless),
            _ => None,
        }
    }

    pub fn resolve(self) -> Self {
        if self != Self::Auto {
            return self;
        }
        if let Ok(env_b) = std::env::var("GEFACH_BACKEND") {
            if let Some(b) = Self::parse(&env_b) {
                if b != Self::Auto {
                    return b;
                }
            }
        }
        #[cfg(feature = "winit-backend")]
        {
            let nested = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
                || std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
            if nested {
                return Self::Winit;
            }
        }
        Self::Drm
    }
}
