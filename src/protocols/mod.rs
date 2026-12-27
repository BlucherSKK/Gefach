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
//! Extra Wayland protocol extensions.
//! Core Wayland protocols live in `crate::wayland`.

pub mod drm_ext;
pub mod feedback;
pub mod image_copy_capture;
pub mod input_ext;
pub mod screencopy;
pub mod shell;

use calloop::channel::Channel;
use std::os::unix::net::UnixStream;

use crate::state::SandboxMeta;

/// Protocols labwc advertises that are not part of Gefach's original shell.
pub struct LabwcExt {
    pub frames: feedback::FrameState,
    pub shell: shell::ShellState,
    pub input: input_ext::InputExtState,
    pub drm: drm_ext::DrmExtState,
}

impl LabwcExt {
    pub fn new(display: &wayland_server::DisplayHandle) -> Self {
        let (sandbox_tx, sandbox_rx) = calloop::channel::channel();
        Self {
            frames: feedback::FrameState::new(display),
            shell: shell::ShellState::new(display),
            input: input_ext::InputExtState::new(display, sandbox_tx, sandbox_rx),
            drm: drm_ext::DrmExtState::new(display),
        }
    }

    pub fn take_sandbox_rx(&mut self) -> Option<Channel<(UnixStream, SandboxMeta)>> {
        self.input.take_sandbox_rx()
    }
}
