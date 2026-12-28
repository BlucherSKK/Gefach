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
//! Session helpers: `rc.xml` environment & autostart execution, shutdown, and process spawning.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use tracing::{debug, error, warn};

use crate::config::find_config_files_for_merge;
use crate::config::rcxml::{AutostartEntry, EnvVarConfig};

/// Mark every fd above stderr close-on-exec. Runs in the forked child before `exec`.
///
/// Libinput, DRM and the Wayland listen socket are duplicated without `CLOEXEC`. A client
/// that inherits them keeps the compositor's listen socket and input devices open.
pub(crate) fn cloexec_above_stdio() {
    // Linux 5.11: `CLOSE_RANGE_CLOEXEC`.
    const CLOSE_RANGE_CLOEXEC: usize = 4;
    unsafe {
        let rc = libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC);
        if rc == 0 {
            return;
        }
        for fd in 3..4096 {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}

fn spawn_cloexec(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| {
            cloexec_above_stdio();
            crate::runtime::enable_thp_for_child();
            Ok(())
        });
    }
}

fn with_cloexec(mut cmd: Command) -> Command {
    spawn_cloexec(&mut cmd);
    cmd
}

/// Apply environment variables declared in `rc.xml` (`<environment>`).
pub fn apply_environment(entries: &[EnvVarConfig]) {
    for entry in entries {
        let key = entry.name.trim();
        if !is_valid_env_key(key) {
            warn!("Ignoring invalid environment variable name: '{}'", entry.name);
            continue;
        }
        let expanded = expand_env_vars(&entry.value);
        let final_val = if entry.append {
            let current = std::env::var(key).unwrap_or_default();
            if current.is_empty() {
                expanded
            } else {
                format!("{current}:{expanded}")
            }
        } else {
            expanded
        };
        debug!("Setting env {}={}", key, final_val);
        // SAFETY: Called during single-threaded startup or SIGHUP reconfigure on the main thread.
        unsafe { std::env::set_var(key, final_val) };
    }
}

/// Execute autostart entries declared in `rc.xml` (`<autostart>`).
pub fn run_autostart_entries(entries: &[AutostartEntry]) {
    for entry in entries {
        let cmd = entry.command.trim();
        if cmd.is_empty() {
            continue;
        }
        if entry.delay_ms > 0 {
            let secs = entry.delay_ms as f64 / 1000.0;
            let delayed = format!("sleep {secs:.3} && ({cmd})");
            debug!("Scheduling autostart (delay={}ms): {}", entry.delay_ms, cmd);
            spawn_async(&delayed);
        } else {
            debug!("Running autostart: {}", cmd);
            spawn_async(cmd);
        }
    }
}

fn is_valid_env_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let name: String = chars[i + 2..i + 2 + end].iter().collect();
                    if let Ok(val) = std::env::var(&name) {
                        out.push_str(&val);
                    }
                    i += end + 3;
                    continue;
                }
            } else {
                let mut end = i + 1;
                while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_')
                {
                    end += 1;
                }
                if end > i + 1 {
                    let name: String = chars[i + 1..end].iter().collect();
                    if let Ok(val) = std::env::var(&name) {
                        out.push_str(&val);
                    }
                    i = end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Post a notification where mako reads it: `org.freedesktop.Notifications` on the session bus.
///
/// `expire_timeout` is `-1`, so the daemon uses its own timeout. The call does not wait.
pub fn notify_session(summary: &str) {
    let summary = summary.trim();
    if summary.is_empty() {
        return;
    }
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|v| v.is_empty()) {
        debug!("Skipping notification: DBUS_SESSION_BUS_ADDRESS is not set");
        return;
    }
    let mut cmd = with_cloexec(Command::new("dbus-send"));
    cmd.arg("--session")
        .arg("--dest=org.freedesktop.Notifications")
        .arg("--type=method_call")
        .arg("/org/freedesktop/Notifications")
        .arg("org.freedesktop.Notifications.Notify")
        .arg("string:gefach")
        .arg("uint32:0")
        .arg("string:")
        .arg(format!("string:{summary}"))
        .arg("string:")
        .arg("array:string:")
        .arg("dict:string:variant:")
        .arg("int32:-1")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    if let Err(err) = cmd.spawn() {
        warn!("Failed to send notification '{summary}': {err}");
    }
}

/// Spawn a shell command asynchronously (used for Execute action, autostart, startup).
pub fn spawn_async(command: &str) {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return;
    }
    debug!("Spawning command: {}", trimmed);
    let mut cmd = with_cloexec(Command::new("/bin/sh"));
    cmd.arg("-c").arg(trimmed).stdin(Stdio::null());
    let result = cmd.spawn();
    if let Err(err) = result {
        warn!("Failed to spawn '{}': {}", trimmed, err);
    }
}

/// Spawn the primary session client specified via `-S/--session`.
pub fn spawn_primary_client(command: &str) -> Option<Child> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut cmd = with_cloexec(Command::new("/bin/sh"));
    cmd.arg("-c").arg(trimmed).stdin(Stdio::null());
    match cmd.spawn() {
        Ok(child) => Some(child),
        Err(err) => {
            error!("Failed to spawn primary client '{}': {}", trimmed, err);
            None
        }
    }
}

fn collect_activation_env_vars_with<F>(extra: &[EnvVarConfig], has_var: F) -> Vec<String>
where
    F: Fn(&str) -> bool,
{
    const CANDIDATE_VARS: &[&str] = &[
        "WAYLAND_DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "XDG_SESSION_TYPE",
        "GEFACH_PID",
        "GEFACH_LAYOUT_SOCKET",
        "DISPLAY",
        "XAUTHORITY",
        "XCURSOR_THEME",
        "XCURSOR_SIZE",
        "GTK_THEME",
        "QT_QPA_PLATFORMTHEME",
    ];
    let mut vars: Vec<String> = Vec::new();
    for &name in CANDIDATE_VARS {
        if has_var(name) {
            vars.push(name.to_string());
        }
    }
    for entry in extra {
        let key = entry.name.trim();
        if !is_valid_env_key(key) || vars.iter().any(|existing| existing == key) {
            continue;
        }
        if has_var(key) {
            vars.push(key.to_string());
        }
    }
    vars
}

fn collect_activation_env_vars(extra: &[EnvVarConfig]) -> Vec<String> {
    collect_activation_env_vars_with(extra, |name| {
        std::env::var_os(name).is_some_and(|v| !v.is_empty())
    })
}

/// Export session and `rc.xml` `<environment>` variables to D-Bus and the systemd user manager.
pub fn export_activation_environment(extra: &[EnvVarConfig]) {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|v| v.is_empty()) {
        debug!("Skipping D-Bus/systemd environment sync: DBUS_SESSION_BUS_ADDRESS not set");
        return;
    }

    let vars = collect_activation_env_vars(extra);
    if vars.is_empty() {
        return;
    }

    let dbus_systemd_ok = with_cloexec(Command::new("dbus-update-activation-environment"))
        .arg("--systemd")
        .args(&vars)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if !dbus_systemd_ok {
        debug!(
            "dbus-update-activation-environment --systemd failed; falling back to separate calls"
        );
        if let Err(err) = with_cloexec(Command::new("dbus-update-activation-environment"))
            .args(&vars)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            debug!("dbus-update-activation-environment failed: {err}");
        }
        if let Err(err) = with_cloexec(Command::new("systemctl"))
            .args(["--user", "import-environment"])
            .args(&vars)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            debug!("systemctl --user import-environment failed: {err}");
        }
    }
}

/// Propagate session environment variables to D-Bus and the systemd user manager,
/// then activate `gefach-session.target` and restart stale desktop portals without blocking.
pub fn sync_activation_environment(extra: &[EnvVarConfig]) {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|v| v.is_empty()) {
        debug!("Skipping D-Bus/systemd environment sync: DBUS_SESSION_BUS_ADDRESS not set");
        return;
    }

    export_activation_environment(extra);

    // Clear any prior failed state for xdg-desktop-portal-wlr, then activate the session
    // target and refresh portals asynchronously so they cannot deadlock before the loop runs.
    let _ = with_cloexec(Command::new("systemctl"))
        .args(["--user", "reset-failed", "xdg-desktop-portal-wlr.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if let Err(err) = with_cloexec(Command::new("systemctl"))
        .args(["--user", "start", "--no-block", "gefach-session.target"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        debug!("Failed to start gefach-session.target: {err}");
    }

    if let Err(err) = with_cloexec(Command::new("systemctl"))
        .args([
            "--user",
            "try-restart",
            "--no-block",
            "xdg-desktop-portal.service",
            "xdg-desktop-portal-wlr.service",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        debug!("Failed to restart xdg-desktop-portal services: {err}");
    }
}

/// Stop `gefach-session.target` when a DRM compositor session exits.
pub fn stop_systemd_session_target() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|v| v.is_empty()) {
        return;
    }
    let _ = with_cloexec(Command::new("systemctl"))
        .args(["--user", "stop", "--no-block", "gefach-session.target"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Run the `shutdown` script(s) synchronously if present.
pub fn run_shutdown(explicit_dir: Option<&Path>, merge_config: bool) {
    let files = find_config_files_for_merge("shutdown", explicit_dir, merge_config);
    for path in files {
        debug!("Running shutdown: {}", path.display());
        let _ = with_cloexec(Command::new("/bin/sh")).arg(&path).stdin(Stdio::null()).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_var(name: &str) -> EnvVarConfig {
        EnvVarConfig {
            name: name.to_string(),
            value: String::new(),
            append: false,
        }
    }

    #[test]
    fn collect_activation_env_vars_includes_custom_dedups_and_filters() {
        let extra = vec![
            env_var(" MANGOHUD "),
            env_var("GTK_THEME"),
            env_var("MANGOHUD"),
            env_var("BAD-KEY"),
            env_var(""),
            env_var("UNSET_CUSTOM"),
            env_var("MOZ_ENABLE_WAYLAND"),
        ];
        let vars = collect_activation_env_vars_with(&extra, |name| {
            matches!(name, "WAYLAND_DISPLAY" | "GTK_THEME" | "MANGOHUD" | "MOZ_ENABLE_WAYLAND")
        });
        assert_eq!(vars, vec!["WAYLAND_DISPLAY", "GTK_THEME", "MANGOHUD", "MOZ_ENABLE_WAYLAND"]);
    }
}
