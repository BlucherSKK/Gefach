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
//! Pure-Rust Wayland stacking compositor `Gefach`.

extern crate xkbcommon;

pub const GEFACH_VERSION: &str = match option_env!("GEFACH_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

pub mod actions;
pub mod backend;
pub mod config;
pub mod cycle;
pub mod dockapps;
pub mod fuzz_hooks;
pub mod icons;
pub mod input;
pub mod ipc;
pub mod menu;
pub mod output;
pub mod protocols;
pub mod pzdc_guard;
pub mod render;
pub mod runtime;
pub mod state;
pub mod theme;
pub mod types;
pub mod view;
pub mod wayland;
pub mod workspace;
pub mod xwayland;
