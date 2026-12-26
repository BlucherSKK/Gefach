// SPDX-License-Identifier: MIT
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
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
