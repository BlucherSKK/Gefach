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
//! Waybar-compatible Unix domain socket streaming live keyboard layout changes
//! and accepting simple line-oriented control commands (`get`, `next`, `prev`, `set <spec>`).

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use tracing::{debug, warn};

const MAX_LINE_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSnapshot {
    pub index: usize,
    pub code: String,
    pub name: String,
    pub short: String,
    pub layouts: Vec<String>,
    pub capslock: bool,
    pub numlock: bool,
}

impl LayoutSnapshot {
    /// Format as a single Waybar-compatible NDJSON line (`return-type: "json"`).
    pub fn to_json_line(&self) -> String {
        let layouts_json = self
            .layouts
            .iter()
            .map(|c| format!("\"{}\"", json_escape(c)))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"text\":\"{}\",\"alt\":\"{}\",\"tooltip\":\"{}\",\"class\":\"{}\",\"index\":{},\"code\":\"{}\",\"name\":\"{}\",\"layouts\":[{}],\"capslock\":{},\"numlock\":{}}}\n",
            json_escape(&self.short),
            json_escape(&self.code),
            json_escape(&self.name),
            json_escape(&self.code),
            self.index,
            json_escape(&self.code),
            json_escape(&self.name),
            layouts_json,
            self.capslock,
            self.numlock,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutCommand {
    Get,
    Next,
    Prev,
    Set(String),
}

impl LayoutCommand {
    pub fn parse(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next()?.to_ascii_lowercase();
        let arg = parts.next().map(str::trim).unwrap_or("");
        match cmd.as_str() {
            "get" => Some(Self::Get),
            "next" => Some(Self::Next),
            "prev" | "previous" => Some(Self::Prev),
            "set" if !arg.is_empty() => Some(Self::Set(arg.to_string())),
            _ => None,
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Resolve the Unix domain socket path for layout IPC.
pub fn resolve_layout_socket_path(rc_override: Option<&Path>) -> PathBuf {
    if let Some(p) = rc_override {
        return p.to_path_buf();
    }
    if let Some(env_path) = std::env::var_os("GEFACH_LAYOUT_SOCKET") {
        if !env_path.is_empty() {
            return PathBuf::from(env_path);
        }
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        if !runtime_dir.is_empty() {
            return PathBuf::from(runtime_dir).join("gefach-layout.sock");
        }
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/gefach-layout-{uid}.sock"))
}

struct ClientConn {
    stream: UnixStream,
    buf: Vec<u8>,
}

pub struct LayoutIpcServer {
    path: PathBuf,
    clients: HashMap<u64, ClientConn>,
    next_client_id: u64,
    last_json: String,
}

impl LayoutIpcServer {
    pub fn bind(path: PathBuf, initial: &LayoutSnapshot) -> io::Result<(Self, UnixListener)> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        debug!("Bound Gefach layout IPC socket at {}", path.display());
        let server = Self {
            path,
            clients: HashMap::new(),
            next_client_id: 1,
            last_json: initial.to_json_line(),
        };
        Ok((server, listener))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Register a newly accepted client, immediately push the current layout JSON,
    /// and return `(client_id, cloned_read_stream)` for calloop monitoring.
    pub fn add_client(&mut self, mut stream: UnixStream) -> Option<(u64, UnixStream)> {
        if let Err(err) = stream.set_nonblocking(true) {
            warn!("Failed to set layout IPC client non-blocking: {err}");
            return None;
        }
        if let Err(err) = write_all_nonblocking(&mut stream, self.last_json.as_bytes()) {
            debug!("Layout IPC client disconnected during initial send: {err}");
            return None;
        }
        let read_clone = match stream.try_clone() {
            Ok(c) => c,
            Err(err) => {
                warn!("Failed to clone layout IPC client stream: {err}");
                return None;
            }
        };
        let id = self.next_client_id;
        self.next_client_id += 1;
        self.clients.insert(
            id,
            ClientConn {
                stream,
                buf: Vec::new(),
            },
        );
        Some((id, read_clone))
    }

    /// Broadcast a new layout snapshot to all connected subscribers.
    pub fn broadcast(&mut self, snapshot: &LayoutSnapshot) {
        self.last_json = snapshot.to_json_line();
        let bytes = self.last_json.as_bytes();
        let mut dead = Vec::new();
        for (&id, conn) in &mut self.clients {
            if write_all_nonblocking(&mut conn.stream, bytes).is_err() {
                dead.push(id);
            }
        }
        for id in dead {
            self.clients.remove(&id);
        }
    }

    /// Read any pending commands from `client_id`. Returns `(commands, closed)`.
    pub fn read_client_commands(&mut self, client_id: u64) -> (Vec<LayoutCommand>, bool) {
        let mut commands = Vec::new();
        let mut closed = false;
        let mut send_snapshot = false;

        if let Some(conn) = self.clients.get_mut(&client_id) {
            let mut tmp = [0u8; 512];
            loop {
                match conn.stream.read(&mut tmp) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(n) => {
                        conn.buf.extend_from_slice(&tmp[..n]);
                        if conn.buf.len() > MAX_LINE_LEN * 2 {
                            conn.buf.clear();
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        closed = true;
                        break;
                    }
                }
            }

            while let Some(pos) = conn.buf.iter().position(|&b| b == b'\n') {
                let raw: Vec<u8> = conn.buf.drain(..=pos).collect();
                if let Ok(line) = std::str::from_utf8(&raw) {
                    if let Some(cmd) = LayoutCommand::parse(line) {
                        if matches!(cmd, LayoutCommand::Get) {
                            send_snapshot = true;
                        } else {
                            commands.push(cmd);
                        }
                    }
                }
            }

            if send_snapshot && !closed {
                if write_all_nonblocking(&mut conn.stream, self.last_json.as_bytes()).is_err() {
                    closed = true;
                }
            }
        } else {
            closed = true;
        }

        if closed {
            self.clients.remove(&client_id);
        }
        (commands, closed)
    }

    pub fn remove_client(&mut self, client_id: u64) {
        self.clients.remove(&client_id);
    }
}

impl Drop for LayoutIpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn write_all_nonblocking(stream: &mut UnixStream, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        match stream.write(data) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "socket closed")),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
