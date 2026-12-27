// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Spawn the `Xwayland` binary and the sockets it inherits.
//!
//! The binary is the X server. Gefach does not link Xorg. The WM end of the `-wm` socketpair
//! is handed to the worker thread in `wm.rs`.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tracing::{info, warn};

/// Listen sockets reserved for one display. Lazy mode holds this before any process exists.
pub struct HeldDisplay {
    pub number: u32,
    pub display_name: String,
    pub auth_path: PathBuf,
    pub socket_path: Option<PathBuf>,
    /// Kept open so the listen address stays bound for the life of the compositor.
    pub listen: Vec<OwnedFd>,
}

pub struct Spawned {
    pub child: Child,
    /// WM end of the `-wm` socket. The worker owns this; the parent must not keep a copy.
    pub wm: UnixStream,
    pub display_fd: UnixStream,
    pub held: HeldDisplay,
}

pub fn find_xwayland() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("XWAYLAND") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("Xwayland");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn clear_cloexec_raw(fd: i32) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
        }
    }
}

fn bind_display(number: u32) -> Option<(Vec<OwnedFd>, Option<PathBuf>)> {
    let name = format!("/tmp/.X11-unix/X{number}");
    let _ = fs::create_dir_all("/tmp/.X11-unix");
    let mut fds = Vec::new();
    let mut path = None;
    if let Ok(listener) = UnixListener::bind(&name) {
        path = Some(PathBuf::from(&name));
        fds.push(OwnedFd::from(listener));
    }
    if let Ok(addr) = SocketAddr::from_abstract_name(name.as_bytes()) {
        if let Ok(listener) = UnixListener::bind_addr(&addr) {
            fds.push(OwnedFd::from(listener));
        }
    }
    if fds.is_empty() {
        None
    } else {
        Some((fds, path))
    }
}

/// Bind a free display and keep the listen fds in this process.
pub fn hold_display() -> Result<HeldDisplay, String> {
    let (number, listen, socket_path) =
        claim_display().ok_or_else(|| "no free X display".to_string())?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    Ok(HeldDisplay {
        number,
        display_name: format!(":{number}"),
        auth_path: runtime.join(format!("gefach-xauth-{number}")),
        socket_path,
        listen,
    })
}

fn claim_display() -> Option<(u32, Vec<OwnedFd>, Option<PathBuf>)> {
    for number in 1..64 {
        let name = format!("/tmp/.X11-unix/X{number}");
        if Path::new(&name).exists() {
            continue;
        }
        if let Some((fds, path)) = bind_display(number) {
            return Some((number, fds, path));
        }
    }
    None
}

fn write_authority(path: &Path, display: &str, cookie: &[u8; 16]) -> std::io::Result<()> {
    let host = fs::read_to_string("/etc/hostname")
        .unwrap_or_else(|_| "localhost".to_string())
        .trim()
        .to_string();
    let host = if host.is_empty() {
        "localhost"
    } else {
        host.as_str()
    };
    let mut file = File::create(path)?;
    write_entry(&mut file, 256, host.as_bytes(), display.as_bytes(), cookie)?;
    write_entry(&mut file, 65535, b"", display.as_bytes(), cookie)?;
    Ok(())
}

fn write_entry(
    file: &mut File,
    family: u16,
    address: &[u8],
    display: &[u8],
    cookie: &[u8],
) -> std::io::Result<()> {
    file.write_all(&family.to_be_bytes())?;
    write_counted(file, address)?;
    write_counted(file, display)?;
    write_counted(file, b"MIT-MAGIC-COOKIE-1")?;
    write_counted(file, cookie)?;
    Ok(())
}

fn write_counted(file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    file.write_all(&len.to_be_bytes())?;
    file.write_all(&bytes[..usize::from(len)])?;
    Ok(())
}

fn random_cookie() -> [u8; 16] {
    let mut cookie = [0u8; 16];
    if let Ok(mut urandom) = File::open("/dev/urandom") {
        let _ = urandom.read_exact(&mut cookie);
    }
    cookie
}

/// Start `Xwayland` on a newly reserved display.
pub fn spawn(wayland_client: UnixStream) -> Result<Spawned, String> {
    let held = hold_display()?;
    spawn_held(wayland_client, held).map_err(|(held, err)| {
        if let Some(path) = &held.socket_path {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(&held.auth_path);
        err
    })
}

/// Start `Xwayland` on sockets this process already holds.
///
/// On failure the sockets come back so lazy mode can try again on the same display.
pub fn spawn_held(
    wayland_client: UnixStream,
    held: HeldDisplay,
) -> Result<Spawned, (HeldDisplay, String)> {
    let fail = |held: HeldDisplay, err: String| Err((held, err));
    let Some(binary) = find_xwayland() else {
        return fail(held, "Xwayland binary was not found on PATH".to_string());
    };
    let cookie = random_cookie();
    if let Err(err) = write_authority(&held.auth_path, &held.number.to_string(), &cookie) {
        return fail(held, err.to_string());
    }
    let (wm_ours, wm_theirs) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(err) => return fail(held, err.to_string()),
    };
    let (display_read, display_write) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(err) => return fail(held, err.to_string()),
    };
    // CLOEXEC stays set in the parent so autostart clients do not inherit the X sockets.
    // The child clears it for the fds named on the command line.
    let listen_fds: Vec<i32> = held.listen.iter().map(|fd| fd.as_raw_fd()).collect();
    let wm_fd = wm_theirs.as_raw_fd();
    let disp_fd = display_write.as_raw_fd();
    let wl_fd = wayland_client.as_raw_fd();
    let mut cmd = Command::new(&binary);
    cmd.arg(&held.display_name).arg("-rootless").arg("-terminate").arg("-nolisten").arg("tcp");
    for fd in &listen_fds {
        cmd.arg("-listenfd").arg(fd.to_string());
    }
    cmd.arg("-displayfd")
        .arg(disp_fd.to_string())
        .arg("-wm")
        .arg(wm_fd.to_string())
        .arg("-auth")
        .arg(&held.auth_path)
        .env("WAYLAND_SOCKET", wl_fd.to_string())
        .env_remove("WAYLAND_DISPLAY")
        .env("DISPLAY", &held.display_name)
        .env("XAUTHORITY", &held.auth_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    unsafe {
        cmd.pre_exec(move || {
            for fd in &listen_fds {
                clear_cloexec_raw(*fd);
            }
            clear_cloexec_raw(wm_fd);
            clear_cloexec_raw(disp_fd);
            clear_cloexec_raw(wl_fd);
            Ok(())
        });
    }
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return fail(held, format!("spawn {}: {err}", binary.display()));
        }
    };
    drop(wm_theirs);
    drop(display_write);
    drop(wayland_client);
    info!("Xwayland pid {} on {}", child.id(), held.display_name);
    Ok(Spawned {
        child,
        wm: wm_ours,
        display_fd: display_read,
        held,
    })
}

/// Block until `Xwayland` writes the display number, or the timeout elapses.
pub fn wait_ready(fd: &mut UnixStream, timeout: Duration) -> bool {
    let _ = fd.set_nonblocking(true);
    let start = Instant::now();
    let mut acc = Vec::new();
    let mut buf = [0u8; 32];
    while start.elapsed() < timeout {
        match fd.read(&mut buf) {
            Ok(0) => return acc.contains(&b'\n'),
            Ok(n) => {
                acc.extend_from_slice(&buf[..n]);
                if acc.contains(&b'\n') {
                    return true;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                let mut pfd = libc::pollfd {
                    fd: fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let left = timeout.saturating_sub(start.elapsed()).as_millis().min(i32::MAX as u128)
                    as i32;
                unsafe {
                    libc::poll(&mut pfd, 1, left.max(1));
                }
            }
            Err(err) => {
                warn!("Xwayland displayfd: {err}");
                return false;
            }
        }
    }
    false
}

/// Duplicate a listen fd for a thread that only polls it.
pub fn dup_raw(fd: &OwnedFd) -> Option<OwnedFd> {
    let raw = unsafe { libc::dup(fd.as_raw_fd()) };
    if raw < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(raw) };
    unsafe {
        let flags = libc::fcntl(owned.as_raw_fd(), libc::F_GETFD);
        if flags >= 0 {
            libc::fcntl(owned.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }
    Some(owned)
}
