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
//! Wayland listening socket `calloop::EventSource` with lockfile management.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use calloop::generic::Generic;
use calloop::{EventSource, Interest, Mode, Poll, PostAction, Readiness, Token, TokenFactory};
use wayland_server::ListeningSocket;

/// Auto-binding Wayland socket source (`wayland-0..32` or explicit name) integrated with `calloop`.
pub struct ListeningSocketSource {
    socket: ListeningSocket,
    listener: Generic<UnixListener>,
    name: OsString,
    socket_path: PathBuf,
    lock_path: PathBuf,
    _lock_file: Option<File>,
}

impl ListeningSocketSource {
    pub fn new_auto() -> io::Result<Self> {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let _ = fs::create_dir_all(&runtime_dir);

        for idx in 0..=32 {
            let name = format!("wayland-{idx}");
            if let Ok(src) = Self::with_name(&name) {
                return Ok(src);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "Failed to bind any Wayland socket in wayland-0..32",
        ))
    }

    pub fn with_name(name: impl AsRef<OsStr>) -> io::Result<Self> {
        let socket = ListeningSocket::bind(name.as_ref()).map_err(io::Error::other)?;
        let sock_name = socket.socket_name().unwrap_or(name.as_ref()).to_os_string();
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let socket_path = runtime_dir.join(&sock_name);
        let lock_path = runtime_dir.join(format!("{}.lock", sock_name.to_string_lossy()));

        // Borrow raw fd via duplicated UnixListener so calloop can poll readiness cleanly.
        use std::os::unix::io::{AsFd, BorrowedFd, FromRawFd};
        let raw_dup = unsafe {
            libc::fcntl(std::os::unix::io::AsRawFd::as_raw_fd(&socket), libc::F_DUPFD_CLOEXEC, 0)
        };
        if raw_dup < 0 {
            return Err(io::Error::last_os_error());
        }
        let unix_listener = unsafe { UnixListener::from_raw_fd(raw_dup) };
        unix_listener.set_nonblocking(true)?;
        let _ = AsFd::as_fd(&unix_listener) as BorrowedFd<'_>;

        let listener = Generic::new(unix_listener, Interest::READ, Mode::Level);
        Ok(Self {
            socket,
            listener,
            name: sock_name,
            socket_path,
            lock_path,
            _lock_file: None,
        })
    }

    pub fn socket_name(&self) -> &OsStr {
        &self.name
    }

    pub fn socket_path(&self) -> &PathBuf {
        &self.socket_path
    }
}

impl EventSource for ListeningSocketSource {
    type Event = UnixStream;
    type Metadata = ();
    type Ret = ();
    type Error = io::Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> io::Result<PostAction>
    where
        F: FnMut(Self::Event, &mut Self::Metadata) -> Self::Ret,
    {
        let mut accept_err = None;
        let sock = &self.socket;
        self.listener.process_events(readiness, token, |_, _| {
            loop {
                match sock.accept() {
                    Ok(Some(stream)) => callback(stream, &mut ()),
                    Ok(None) => break,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        accept_err = Some(err);
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        })?;
        if let Some(err) = accept_err {
            return Err(err);
        }
        Ok(PostAction::Continue)
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.listener.register(poll, token_factory)
    }

    fn reregister(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.listener.reregister(poll, token_factory)
    }

    fn unregister(&mut self, poll: &mut Poll) -> calloop::Result<()> {
        self.listener.unregister(poll)
    }
}

impl Drop for ListeningSocketSource {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
        let _ = fs::remove_file(&self.lock_path);
    }
}
