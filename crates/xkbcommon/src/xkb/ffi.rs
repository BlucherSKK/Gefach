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
//! Minimal compatibility markers for smithay's `Debug` and layout constant imports.

#![allow(non_camel_case_types)]

pub const XKB_STATE_LAYOUT_EFFECTIVE: super::StateComponent = super::STATE_LAYOUT_EFFECTIVE;

#[repr(C)]
pub struct xkb_context {
    _private: [u8; 0],
}

#[repr(C)]
pub struct xkb_keymap {
    _private: [u8; 0],
}

#[repr(C)]
pub struct xkb_state {
    _private: [u8; 0],
}
