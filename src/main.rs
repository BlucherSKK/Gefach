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
//! CLI entrypoint for the pure-Rust `Gefach` Wayland compositor.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use calloop::channel::Event as ChannelEvent;
use calloop::generic::Generic;
use calloop::signals::{Signal, Signals};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use clap::Parser;
use gefach::wayland::socket::ListeningSocketSource;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use wayland_server::Display;

use gefach::backend::BackendKind;
use gefach::backend::headless::{HeadlessData, run_headless};
use gefach::backend::udev::{UdevData, run_udev};
use gefach::backend::winit::{WinitData, run_winit};
use gefach::config::session::{
    run_autostart_entries, run_shutdown, spawn_async, spawn_primary_client,
    stop_systemd_session_target, sync_activation_environment,
};
use gefach::ipc::{LayoutCommand, LayoutIpcServer, resolve_layout_socket_path};
use gefach::protocols::feedback::idle_tick;
use gefach::state::{GefachClientState, GefachState};

fn udev_state(data: &mut UdevData) -> &mut GefachState {
    &mut data.state
}

fn winit_state(data: &mut WinitData) -> &mut GefachState {
    &mut data.state
}

fn headless_state(data: &mut HeadlessData) -> &mut GefachState {
    &mut data.state
}

fn register_labwc_runtime<T: 'static>(
    handle: &LoopHandle<'static, T>,
    state: &mut GefachState,
    state_of: fn(&mut T) -> &mut GefachState,
) -> Result<()> {
    let rx = state.labwc.take_sandbox_rx();
    handle
        .insert_source(Timer::from_duration(Duration::from_secs(1)), move |_, _, data| {
            idle_tick(state_of(data));
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .map_err(|e| anyhow::anyhow!("idle timer: {e}"))?;
    if let Some(rx) = rx {
        handle
            .insert_source(rx, move |event, _, data| {
                if let ChannelEvent::Msg((stream, meta)) = event {
                    let st = state_of(data);
                    if let Err(err) = st
                        .display_handle
                        .insert_client(stream, Arc::new(GefachClientState::sandboxed(meta)))
                    {
                        warn!("sandbox client: {err}");
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("sandbox channel: {e}"))?;
    }
    gefach::xwayland::register(handle, state, state_of)?;
    Ok(())
}

const GEFACH_VERSION: &str = match option_env!("GEFACH_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Parser, Debug)]
#[command(
    name = "gefach",
    about = "Gefach — lightweight pure-Rust Wayland stacking compositor",
    disable_version_flag = true
)]
struct Args {
    /// Specify config file (with path)
    #[arg(short = 'c', long = "config")]
    config: Option<PathBuf>,

    /// Specify config directory
    #[arg(short = 'C', long = "config-dir")]
    config_dir: Option<PathBuf>,

    /// Enable full logging, including debug information
    #[arg(short = 'd', long = "debug")]
    debug: bool,

    /// Exit the compositor
    #[arg(short = 'e', long = "exit")]
    exit: bool,

    /// Merge user config files/theme in all XDG Base Dirs
    #[arg(short = 'm', long = "merge-config")]
    merge_config: bool,

    /// Reload the compositor configuration
    #[arg(short = 'r', long = "reconfigure")]
    reconfigure: bool,

    /// Run command on startup
    #[arg(short = 's', long = "startup")]
    startup: Option<String>,

    /// Run command on startup and terminate on exit
    #[arg(short = 'S', long = "session")]
    session: Option<String>,

    /// Specify Wayland socket name
    #[arg(long = "socket")]
    socket: Option<String>,

    /// Specify title to use when running in a window
    #[arg(short = 't', long = "title", default_value = "Gefach")]
    title: String,

    /// Show version number and quit
    #[arg(short = 'v', long = "version")]
    version: bool,

    /// Enable more verbose logging
    #[arg(short = 'V', long = "verbose")]
    verbose: bool,

    /// Backend selection: auto, drm, winit, headless
    #[arg(long = "backend", default_value = "auto")]
    backend: String,
}

fn die_on_suid() {
    unsafe {
        if (libc::geteuid() != 0 && libc::getegid() != 0)
            || (libc::getuid() == libc::geteuid() && libc::getgid() == libc::getegid())
        {
            return;
        }
    }
    eprintln!("ERROR: SUID detected - aborting");
    std::process::exit(1);
}

fn send_signal_to_gefach_pid(sig: libc::c_int) {
    let Ok(pid_str) = std::env::var("GEFACH_PID") else {
        eprintln!("ERROR: GEFACH_PID not set");
        std::process::exit(1);
    };
    let Ok(pid) = pid_str.parse::<libc::pid_t>() else {
        eprintln!("ERROR: invalid GEFACH_PID: {pid_str}");
        std::process::exit(1);
    };
    if pid <= 0 {
        eprintln!("ERROR: refusing to signal pid {pid}");
        std::process::exit(1);
    }
    unsafe {
        if libc::kill(pid, sig) != 0 {
            eprintln!("ERROR: kill({pid}, {sig}) failed");
            std::process::exit(1);
        }
    }
}

fn export_session_env(socket_name: &str, layout_socket: Option<&std::path::Path>) {
    let pid = std::process::id().to_string();
    unsafe {
        std::env::set_var("GEFACH_PID", pid);
        std::env::set_var("WAYLAND_DISPLAY", socket_name);
        std::env::set_var("XDG_CURRENT_DESKTOP", "gefach:wlroots");
        std::env::set_var("XDG_SESSION_DESKTOP", "gefach");
        std::env::set_var("XDG_SESSION_TYPE", "wayland");
        if let Some(p) = layout_socket {
            std::env::set_var("GEFACH_LAYOUT_SOCKET", p);
        }
    }
}

fn init_and_register_layout_ipc<D: 'static>(
    state: &mut GefachState,
    handle: &LoopHandle<'static, D>,
    get_state: fn(&mut D) -> &mut GefachState,
) -> Option<PathBuf> {
    let path = resolve_layout_socket_path(state.rc.layout_socket.as_deref());
    let initial = state.layout_snapshot();
    let (server, listener) = match LayoutIpcServer::bind(path.clone(), &initial) {
        Ok(pair) => pair,
        Err(err) => {
            warn!("Failed to bind layout IPC socket at {}: {err}", path.display());
            return None;
        }
    };
    state.layout_ipc = Some(server);

    let loop_handle = handle.clone();
    if let Err(err) = handle.insert_source(
        Generic::new(listener, Interest::READ, Mode::Level),
        move |_, listener, d: &mut D| {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let maybe_client =
                            get_state(d).layout_ipc.as_mut().and_then(|ipc| ipc.add_client(stream));
                        if let Some((client_id, read_stream)) = maybe_client {
                            let _ = loop_handle.insert_source(
                                Generic::new(read_stream, Interest::READ, Mode::Level),
                                move |_, _, d: &mut D| {
                                    let (cmds, closed) = get_state(d)
                                        .layout_ipc
                                        .as_mut()
                                        .map(|ipc| ipc.read_client_commands(client_id))
                                        .unwrap_or((Vec::new(), true));
                                    for cmd in cmds {
                                        let st = get_state(d);
                                        match cmd {
                                            LayoutCommand::Next => st.next_layout(),
                                            LayoutCommand::Prev => st.previous_layout(),
                                            LayoutCommand::Set(spec) => {
                                                st.set_layout_by_spec(&spec)
                                            }
                                            LayoutCommand::Get => {}
                                        }
                                    }
                                    if closed {
                                        Ok(PostAction::Remove)
                                    } else {
                                        Ok(PostAction::Continue)
                                    }
                                },
                            );
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        warn!("Layout IPC accept error: {e}");
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        },
    ) {
        warn!("Failed to register layout IPC listener: {err}");
        state.layout_ipc = None;
        return None;
    }

    info!("Layout IPC socket listening on {}", path.display());
    Some(path)
}

fn reap_children(state: &mut GefachState) {
    let mut status: libc::c_int = 0;
    loop {
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        if pid <= 0 {
            break;
        }
        if Some(pid as u32) == state.primary_client_pid {
            info!("Primary session client exited; terminating gefach");
            state.running = false;
        }
    }
}

fn main() -> Result<()> {
    let args = Args::parse();

    if args.version {
        println!("gefach {GEFACH_VERSION} (pure-rust-stack, pure-rust-xkb)");
        return Ok(());
    }
    if args.exit {
        send_signal_to_gefach_pid(libc::SIGTERM);
        return Ok(());
    }
    if args.reconfigure {
        send_signal_to_gefach_pid(libc::SIGHUP);
        return Ok(());
    }

    die_on_suid();
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let filter = if args.debug {
        "debug"
    } else if args.verbose {
        "info"
    } else {
        "warn"
    };
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(filter));
    tracing_subscriber::fmt().with_env_filter(env_filter).init();

    let backend_kind = BackendKind::parse(&args.backend).unwrap_or(BackendKind::Auto).resolve();
    info!(
        "Starting gefach {GEFACH_VERSION} (pure-rust-stack, pure-rust-xkb) backend={backend_kind:?}"
    );

    let mut display: Display<GefachState> =
        Display::new().context("Failed to create Wayland display")?;
    let display_handle = display.handle();
    let display_fd = display
        .backend()
        .poll_fd()
        .try_clone_to_owned()
        .context("Failed to clone display poll fd")?;

    let config_file = args.config.clone();
    let config_dir = args.config_dir.clone();
    let merge_config = args.merge_config;
    let startup_cmd = args.startup.clone();
    let session_cmd = args.session.clone();

    let is_drm_session = matches!(backend_kind, BackendKind::Drm | BackendKind::Auto);

    let run_startup = move |state: &mut GefachState| {
        let ipc_path = state.layout_ipc.as_ref().map(|s| s.path().to_path_buf());
        export_session_env(&state.socket_name, ipc_path.as_deref());
        if is_drm_session {
            sync_activation_environment();
        }
        if let Some(ref cmd) = session_cmd {
            if let Some(child) = spawn_primary_client(cmd) {
                state.primary_client_pid = Some(child.id());
            } else {
                error!("Fatal error starting primary client: {cmd}");
                state.running = false;
                return;
            }
        }
        run_autostart_entries(&state.rc.autostart);
        if let Some(ref cmd) = startup_cmd {
            spawn_async(cmd);
        }
    };

    match backend_kind {
        BackendKind::Drm | BackendKind::Auto => {
            let mut event_loop: EventLoop<'static, UdevData> = EventLoop::try_new()?;
            let sock = match args.socket.as_deref() {
                Some(name) => ListeningSocketSource::with_name(name)?,
                None => ListeningSocketSource::new_auto()?,
            };
            let socket_name = sock.socket_name().to_string_lossy().into_owned();
            let mut state = GefachState::new(
                display_handle,
                socket_name.clone(),
                config_file.clone(),
                config_dir.clone(),
                merge_config,
            );
            let h = event_loop.handle();
            register_labwc_runtime(&h, &mut state, udev_state)?;
            let layout_sock =
                init_and_register_layout_ipc(&mut state, &h, |d: &mut UdevData| &mut d.state);
            h.insert_source(sock, |stream, _, d: &mut UdevData| {
                if let Err(err) = d
                    .state
                    .display_handle
                    .insert_client(stream, Arc::new(GefachClientState::default()))
                {
                    warn!("Failed to insert client: {err}");
                }
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            h.insert_source(
                Generic::new(display_fd, Interest::READ, Mode::Level),
                |_, _, d: &mut UdevData| {
                    let _ = d.display.dispatch_clients(&mut d.state);
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            let sigs =
                Signals::new(&[Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP, Signal::SIGCHLD])?;
            h.insert_source(sigs, |ev, _, d: &mut UdevData| match ev.signal() {
                Signal::SIGTERM | Signal::SIGINT => d.state.running = false,
                Signal::SIGHUP => d.state.pending_reconfigure = true,
                Signal::SIGCHLD => reap_children(&mut d.state),
                _ => {}
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;

            export_session_env(&socket_name, layout_sock.as_deref());
            run_udev(display, state, &mut event_loop, run_startup)?;
        }
        BackendKind::Winit => {
            let mut event_loop: EventLoop<'static, WinitData> = EventLoop::try_new()?;
            let sock = match args.socket.as_deref() {
                Some(name) => ListeningSocketSource::with_name(name)?,
                None => ListeningSocketSource::new_auto()?,
            };
            let socket_name = sock.socket_name().to_string_lossy().into_owned();
            let mut state = GefachState::new(
                display_handle,
                socket_name.clone(),
                config_file.clone(),
                config_dir.clone(),
                merge_config,
            );
            let h = event_loop.handle();
            register_labwc_runtime(&h, &mut state, winit_state)?;
            let layout_sock =
                init_and_register_layout_ipc(&mut state, &h, |d: &mut WinitData| &mut d.state);
            h.insert_source(sock, |stream, _, d: &mut WinitData| {
                if let Err(err) = d
                    .state
                    .display_handle
                    .insert_client(stream, Arc::new(GefachClientState::default()))
                {
                    warn!("Failed to insert client: {err}");
                }
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            h.insert_source(
                Generic::new(display_fd, Interest::READ, Mode::Level),
                |_, _, d: &mut WinitData| {
                    let _ = d.display.dispatch_clients(&mut d.state);
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            let sigs =
                Signals::new(&[Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP, Signal::SIGCHLD])?;
            h.insert_source(sigs, |ev, _, d: &mut WinitData| match ev.signal() {
                Signal::SIGTERM | Signal::SIGINT => d.state.running = false,
                Signal::SIGHUP => d.state.pending_reconfigure = true,
                Signal::SIGCHLD => reap_children(&mut d.state),
                _ => {}
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;

            export_session_env(&socket_name, layout_sock.as_deref());
            run_winit(display, state, &mut event_loop, &args.title, run_startup)?;
        }
        BackendKind::Headless => {
            let mut event_loop: EventLoop<'static, HeadlessData> = EventLoop::try_new()?;
            let sock = match args.socket.as_deref() {
                Some(name) => ListeningSocketSource::with_name(name)?,
                None => ListeningSocketSource::new_auto()?,
            };
            let socket_name = sock.socket_name().to_string_lossy().into_owned();
            let mut state = GefachState::new(
                display_handle,
                socket_name.clone(),
                config_file.clone(),
                config_dir.clone(),
                merge_config,
            );
            let h = event_loop.handle();
            register_labwc_runtime(&h, &mut state, headless_state)?;
            let layout_sock =
                init_and_register_layout_ipc(&mut state, &h, |d: &mut HeadlessData| &mut d.state);
            h.insert_source(sock, |stream, _, d: &mut HeadlessData| {
                if let Err(err) = d
                    .state
                    .display_handle
                    .insert_client(stream, Arc::new(GefachClientState::default()))
                {
                    warn!("Failed to insert client: {err}");
                }
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            h.insert_source(
                Generic::new(display_fd, Interest::READ, Mode::Level),
                |_, _, d: &mut HeadlessData| {
                    let _ = d.display.dispatch_clients(&mut d.state);
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            let sigs =
                Signals::new(&[Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP, Signal::SIGCHLD])?;
            h.insert_source(sigs, |ev, _, d: &mut HeadlessData| match ev.signal() {
                Signal::SIGTERM | Signal::SIGINT => d.state.running = false,
                Signal::SIGHUP => d.state.pending_reconfigure = true,
                Signal::SIGCHLD => reap_children(&mut d.state),
                _ => {}
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;

            export_session_env(&socket_name, layout_sock.as_deref());
            run_headless(display, state, &mut event_loop, run_startup)?;
        }
    }

    if is_drm_session {
        stop_systemd_session_target();
    }
    run_shutdown(config_dir.as_deref(), merge_config);
    info!("gefach exited cleanly");
    Ok(())
}
