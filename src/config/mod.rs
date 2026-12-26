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
//! Configuration loading and XDG base directory resolution for gefach.

pub mod keybind;
pub mod mousebind;
pub mod rcxml;
pub mod session;
pub mod window_rules;

use std::path::{Path, PathBuf};

pub use keybind::{Keybind, KeybindTrigger, KeysymSpec, Modifiers, modifier_bit_for_keysym};
pub use mousebind::{MouseAction, MouseBind, MouseButton, MouseContext};
pub use rcxml::{
    AdaptiveSyncMode, AutostartEntry, EnvVarConfig, KeyboardLayoutConfig, MarginOverride,
    OutputConfig, OutputTransform, PlacementPolicy, RcXml, RegionConfig, ResizeIndicatorMode,
    TearingMode, TilingEventsMode, TitlebarButton, WindowSwitcherOrder, WindowSwitcherOsdStyle,
    WindowSwitcherOutputFilter,
};
pub use session::{
    apply_environment, run_autostart_entries, run_shutdown, spawn_async, spawn_primary_client,
};
pub use window_rules::{WindowRule, glob_match};

/// Returns the ordered list of config directories to search (highest priority first).
pub fn config_dirs(explicit_dir: Option<&Path>, merge_config: bool) -> Vec<PathBuf> {
    if let Some(dir) = explicit_dir {
        return vec![dir.to_path_buf()];
    }

    let mut dirs = Vec::new();
    let user_dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .map(|base| base.join("gefach"));

    if let Some(dir) = user_dir {
        dirs.push(dir);
    }

    if merge_config || dirs.is_empty() {
        let sys_dirs = std::env::var("XDG_CONFIG_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/etc/xdg".to_string());
        for d in sys_dirs.split(':').filter(|s| !s.is_empty()) {
            let candidate = PathBuf::from(d).join("gefach");
            if !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
    }

    dirs
}

/// Finds the first existing file matching `filename` across configured directories.
pub fn find_config_file(
    filename: &str,
    explicit_dir: Option<&Path>,
    merge_config: bool,
) -> Option<PathBuf> {
    for dir in config_dirs(explicit_dir, merge_config) {
        let path = dir.join(filename);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Returns all existing files matching `filename` (lowest priority first for merging).
pub fn find_config_files_for_merge(
    filename: &str,
    explicit_dir: Option<&Path>,
    merge_config: bool,
) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in config_dirs(explicit_dir, merge_config) {
        let path = dir.join(filename);
        if path.is_file() {
            found.push(path);
            if !merge_config {
                break;
            }
        }
    }
    found.reverse();
    found
}

/// XDG data directories used for theme lookup (highest priority first).
pub fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home).join(".local/share"));
    }

    let sys = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    for entry in sys.split(':').filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(entry));
    }
    dirs
}
