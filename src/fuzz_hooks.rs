// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Hooks for `cargo fuzz` and the in-process wire check. A bad client must
//! be disconnected. The compositor itself must not panic.

use std::io::{IoSlice, Write};
use std::mem::MaybeUninit;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use wayland_server::Display;

use crate::state::{GefachClientState, GefachState};

/// Feed one client socket arbitrary bytes and, when `with_rights` is set, one
/// `SCM_RIGHTS` memfd. Malformed input ends that client. This process stays up.
pub fn pump_client_wire(payload: &[u8], with_rights: bool) {
    let payload = &payload[..payload.len().min(4096)];
    let Ok(mut display) = Display::<GefachState>::new() else {
        return;
    };
    let Ok((server, mut client)) = UnixStream::pair() else {
        return;
    };
    let _ = client.set_nonblocking(true);
    if display.handle().insert_client(server, Arc::new(GefachClientState::default())).is_err() {
        return;
    }
    if with_rights {
        let _ = send_with_memfd(&client, payload);
    } else if !payload.is_empty() {
        let _ = client.write_all(payload);
    }
    let dh = display.handle();
    let mut state = GefachState::new(dh, "fuzz-wire".into(), None, None, false);
    for _ in 0..4 {
        let _ = display.dispatch_clients(&mut state);
        state.after_dispatch();
        let _ = display.flush_clients();
    }
}

fn send_with_memfd(client: &UnixStream, payload: &[u8]) -> std::io::Result<()> {
    let mem = rustix::fs::memfd_create(c"gefach-fuzz", rustix::fs::MemfdFlags::CLOEXEC)?;
    let byte = if payload.is_empty() {
        &[0][..]
    } else {
        payload
    };
    let iov = [IoSlice::new(byte)];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut cmsg = rustix::net::SendAncillaryBuffer::new(&mut space);
    let fds = [mem.as_fd()];
    if !cmsg.push(rustix::net::SendAncillaryMessage::ScmRights(&fds)) {
        return Err(std::io::Error::other("cmsg full"));
    }
    rustix::net::sendmsg(client, &iov, &mut cmsg, rustix::net::SendFlags::empty())?;
    Ok(())
}
