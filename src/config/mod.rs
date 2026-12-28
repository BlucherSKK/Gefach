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

use std::fs;
use std::path::{Path, PathBuf};

use tracing::{info, warn};

pub use keybind::{
    Keybind, KeybindTrigger, KeysymSpec, Modifiers, ModifiersState, modifier_bit_for_keysym,
};
pub use mousebind::{MouseAction, MouseBind, MouseButton, MouseContext};
pub use rcxml::{
    AdaptiveSyncMode, AutostartEntry, DecorationMode, EnvVarConfig, KeyboardLayoutConfig,
    MarginOverride, OutputConfig, OutputTransform, PlacementPolicy, RcXml, RegionConfig,
    ResizeIndicatorMode, TearingMode, TilingEventsMode, TitlebarButton, WindowSwitcherOrder,
    WindowSwitcherOsdStyle, WindowSwitcherOutputFilter,
};
pub use session::{
    apply_environment, export_activation_environment, run_autostart_entries, run_shutdown,
    spawn_async, spawn_primary_client, stop_systemd_session_target, sync_activation_environment,
};
pub use window_rules::{WindowRule, glob_match};

const DEFAULT_RC_XML: &str = include_str!("../../docs/rc.xml");
const DEFAULT_MENU_XML: &str = include_str!("../../docs/menu.xml");
const DEFAULT_THEMERC_OVERRIDE: &str = include_str!("../../docs/themerc");

/// Resolve the user's primary Gefach configuration directory (`$XDG_CONFIG_HOME/gefach` or `~/.config/gefach`).
pub fn user_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .map(|base| base.join("gefach"))
}

/// Returns the ordered list of config directories to search (highest priority first).
pub fn config_dirs(explicit_dir: Option<&Path>, _merge_config: bool) -> Vec<PathBuf> {
    if let Some(dir) = explicit_dir {
        return vec![dir.to_path_buf()];
    }

    let mut dirs = Vec::new();
    if let Some(dir) = user_config_dir() {
        dirs.push(dir);
    }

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

    dirs
}

fn load_default_asset(target_name: &str, example_name: &str, embedded: &str) -> String {
    let candidates = [
        PathBuf::from("/etc/xdg/gefach").join(target_name),
        PathBuf::from("/usr/local/etc/xdg/gefach").join(target_name),
        PathBuf::from("/usr/share/doc/gefach/examples").join(example_name),
        PathBuf::from("/usr/local/share/doc/gefach/examples").join(example_name),
    ];
    for path in candidates {
        if let Ok(contents) = fs::read_to_string(&path) {
            return contents;
        }
    }
    embedded.to_string()
}

/// Initialize default config files in `dir` when no user config exists yet.
/// Never overwrites existing user files. Returns `Ok(true)` if any file was created.
pub fn seed_default_config_dir(dir: &Path) -> std::io::Result<bool> {
    if dir.join("rc.xml").exists()
        || dir.join("menu.xml").exists()
        || dir.join("themerc-override").exists()
    {
        return Ok(false);
    }
    fs::create_dir_all(dir)?;

    let files = [
        ("rc.xml", "rc.xml", DEFAULT_RC_XML),
        ("menu.xml", "menu.xml", DEFAULT_MENU_XML),
        ("themerc-override", "themerc", DEFAULT_THEMERC_OVERRIDE),
    ];
    let mut created_any = false;
    for (target_name, example_name, embedded) in files {
        let dest = dir.join(target_name);
        if dest.exists() {
            continue;
        }
        let contents = load_default_asset(target_name, example_name, embedded);
        fs::write(&dest, contents)?;
        created_any = true;
    }
    Ok(created_any)
}

/// Ensure the user's `~/.config/gefach/` directory contains default configs on first run.
/// Skips silently when `explicit_dir` is provided.
pub fn ensure_user_config_initialized(explicit_dir: Option<&Path>) {
    if explicit_dir.is_some() {
        return;
    }
    let Some(dir) = user_config_dir() else {
        return;
    };
    match seed_default_config_dir(&dir) {
        Ok(true) => info!("Initialized default Gefach config in {}", dir.display()),
        Ok(false) => {}
        Err(err) => warn!("Failed to initialize default config in {}: {}", dir.display(), err),
    }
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
