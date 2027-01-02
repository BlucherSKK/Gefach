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

use anyhow::{Context, Result};
use calloop::channel::Event as ChannelEvent;
use calloop::generic::Generic;
use calloop::signals::{Signal, Signals};
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use gefach::wayland::socket::ListeningSocketSource;
use tracing::level_filters::LevelFilter;
use tracing::{Level, error, info, warn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use wayland_server::{Display, DisplayHandle};

use gefach::backend::BackendKind;
use gefach::backend::headless::{HeadlessData, run_headless};
use gefach::backend::udev::{UdevData, run_udev};
#[cfg(feature = "winit-backend")]
use gefach::backend::winit::{WinitData, run_winit};
use gefach::config::session::{
    run_autostart_entries, run_shutdown, spawn_async, spawn_primary_client,
    stop_systemd_session_target, sync_activation_environment,
};
use gefach::ipc::{LayoutCommand, LayoutIpcServer, resolve_layout_socket_path};

use gefach::state::{GefachClientState, GefachState};

fn udev_state(data: &mut UdevData) -> &mut GefachState {
    &mut data.state
}

fn udev_display(data: &mut UdevData) -> &mut Display<GefachState> {
    &mut data.display
}

#[cfg(feature = "winit-backend")]
fn winit_state(data: &mut WinitData) -> &mut GefachState {
    &mut data.state
}

#[cfg(feature = "winit-backend")]
fn winit_display(data: &mut WinitData) -> &mut Display<GefachState> {
    &mut data.display
}

fn headless_state(data: &mut HeadlessData) -> &mut GefachState {
    &mut data.state
}

fn headless_display(data: &mut HeadlessData) -> &mut Display<GefachState> {
    &mut data.display
}

fn register_labwc_runtime<T: 'static>(
    handle: &LoopHandle<'static, T>,
    state: &mut GefachState,
    state_of: fn(&mut T) -> &mut GefachState,
) -> Result<()> {
    let rx = state.labwc.take_sandbox_rx();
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

use gefach::GEFACH_VERSION;

const HELP_TEXT: &str = "\
Gefach — lightweight pure-Rust Wayland stacking compositor

Usage: gefach [OPTIONS]

Options:
  -c, --config <FILE>      Specify config file (with path)
  -C, --config-dir <DIR>   Specify config directory
  -d, --debug              Enable full logging, including debug information
      --debug=pzdc         Force PZDCguard degraded mode in the running compositor (GEFACH_PID)
      --debug=nopzdc       Leave PZDCguard degraded mode in the running compositor (GEFACH_PID)
  -e, --exit               Exit the compositor
  -m, --merge-config       Merge user config files/theme in all XDG Base Dirs
  -r, --reconfigure        Reload the compositor configuration
  -s, --startup <CMD>      Run command on startup
  -S, --session <CMD>      Run command on startup and terminate on exit
      --socket <NAME>      Specify Wayland socket name
  -t, --title <TITLE>      Specify title to use when running in a window [default: Gefach]
  -v, --version            Show version number and quit
  -V, --verbose            Enable more verbose logging
      --backend <BACKEND>  Backend selection: auto, drm, winit, headless [default: auto]
  -h, --help               Print help
";

#[derive(Debug)]
struct Args {
    config: Option<PathBuf>,
    config_dir: Option<PathBuf>,
    debug: bool,
    debug_control: Option<String>,
    exit: bool,
    merge_config: bool,
    reconfigure: bool,
    startup: Option<String>,
    session: Option<String>,
    socket: Option<String>,
    title: String,
    version: bool,
    verbose: bool,
    backend: String,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            config: None,
            config_dir: None,
            debug: false,
            debug_control: None,
            exit: false,
            merge_config: false,
            reconfigure: false,
            startup: None,
            session: None,
            socket: None,
            title: "Gefach".to_string(),
            version: false,
            verbose: false,
            backend: "auto".to_string(),
        }
    }
}

fn next_arg_value(
    flag: &str,
    inline: Option<&str>,
    iter: &mut std::vec::IntoIter<String>,
) -> Result<String> {
    if let Some(v) = inline {
        return Ok(v.to_string());
    }
    iter.next().ok_or_else(|| anyhow::anyhow!("option '{flag}' requires a value"))
}

fn parse_args() -> Result<Args> {
    let mut args = Args::default();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut iter = raw.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (long, None),
            };
            match name {
                "help" => {
                    print!("{HELP_TEXT}");
                    std::process::exit(0);
                }
                "version" => args.version = true,
                "debug" => {
                    if let Some(value) = inline {
                        let mode = value.trim().to_ascii_lowercase();
                        if gefach::pzdc_guard::debug_control_signal(&mode).is_none() {
                            anyhow::bail!("unknown debug mode '{value}' (expected pzdc or nopzdc)");
                        }
                        args.debug_control = Some(mode);
                    } else {
                        args.debug = true;
                    }
                }
                "verbose" => args.verbose = true,
                "exit" => args.exit = true,
                "merge-config" => args.merge_config = true,
                "reconfigure" => args.reconfigure = true,
                "config" => {
                    args.config = Some(PathBuf::from(next_arg_value(&arg, inline, &mut iter)?))
                }
                "config-dir" => {
                    args.config_dir = Some(PathBuf::from(next_arg_value(&arg, inline, &mut iter)?))
                }
                "startup" => args.startup = Some(next_arg_value(&arg, inline, &mut iter)?),
                "session" => args.session = Some(next_arg_value(&arg, inline, &mut iter)?),
                "socket" => args.socket = Some(next_arg_value(&arg, inline, &mut iter)?),
                "title" => args.title = next_arg_value(&arg, inline, &mut iter)?,
                "backend" => args.backend = next_arg_value(&arg, inline, &mut iter)?,
                other => anyhow::bail!("unknown option '--{other}'. Use --help for usage."),
            }
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            if short.is_empty() {
                continue;
            }
            let mut chars = short.chars();
            while let Some(ch) = chars.next() {
                let rest = chars.as_str();
                match ch {
                    'h' => {
                        print!("{HELP_TEXT}");
                        std::process::exit(0);
                    }
                    'v' => args.version = true,
                    'd' => args.debug = true,
                    'V' => args.verbose = true,
                    'e' => args.exit = true,
                    'm' => args.merge_config = true,
                    'r' => args.reconfigure = true,
                    'c' => {
                        let v = if rest.is_empty() {
                            next_arg_value("-c", None, &mut iter)?
                        } else {
                            rest.to_string()
                        };
                        args.config = Some(PathBuf::from(v));
                        break;
                    }
                    'C' => {
                        let v = if rest.is_empty() {
                            next_arg_value("-C", None, &mut iter)?
                        } else {
                            rest.to_string()
                        };
                        args.config_dir = Some(PathBuf::from(v));
                        break;
                    }
                    's' => {
                        let v = if rest.is_empty() {
                            next_arg_value("-s", None, &mut iter)?
                        } else {
                            rest.to_string()
                        };
                        args.startup = Some(v);
                        break;
                    }
                    'S' => {
                        let v = if rest.is_empty() {
                            next_arg_value("-S", None, &mut iter)?
                        } else {
                            rest.to_string()
                        };
                        args.session = Some(v);
                        break;
                    }
                    't' => {
                        let v = if rest.is_empty() {
                            next_arg_value("-t", None, &mut iter)?
                        } else {
                            rest.to_string()
                        };
                        args.title = v;
                        break;
                    }
                    other => anyhow::bail!("unknown option '-{other}'. Use --help for usage."),
                }
            }
            continue;
        }
        anyhow::bail!("unexpected argument '{arg}'. Use --help for usage.");
    }
    Ok(args)
}

/// Zero-regex `RUST_LOG` filter supporting `level` and comma-separated `target=level` directives.
struct RustLogFilter {
    default_level: LevelFilter,
    directives: Vec<(String, LevelFilter)>,
}

impl RustLogFilter {
    fn parse(spec: &str, fallback: LevelFilter) -> Self {
        let mut default_level = fallback;
        let mut directives = Vec::new();
        for raw in spec.split(',') {
            let part = raw.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((target, lvl)) = part.split_once('=') {
                if let Some(level) = parse_level_filter(lvl) {
                    let t = target.trim();
                    if !t.is_empty() {
                        directives.push((t.to_string(), level));
                    }
                }
            } else if let Some(level) = parse_level_filter(part) {
                default_level = level;
            } else {
                directives.push((part.to_string(), LevelFilter::TRACE));
            }
        }
        // Longer target prefixes take precedence over shorter ones.
        directives.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        Self {
            default_level,
            directives,
        }
    }

    fn allowed(&self, target: &str, level: Level) -> bool {
        let wanted = self
            .directives
            .iter()
            .find(|(prefix, _)| {
                target == prefix
                    || target.strip_prefix(prefix.as_str()).is_some_and(|r| r.starts_with("::"))
            })
            .map(|(_, lvl)| *lvl)
            .unwrap_or(self.default_level);
        LevelFilter::from_level(level) <= wanted
    }
}

fn parse_level_filter(s: &str) -> Option<LevelFilter> {
    match s.trim().to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::OFF),
        "error" => Some(LevelFilter::ERROR),
        "warn" | "warning" => Some(LevelFilter::WARN),
        "info" => Some(LevelFilter::INFO),
        "debug" => Some(LevelFilter::DEBUG),
        "trace" => Some(LevelFilter::TRACE),
        _ => None,
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::layer::Filter<S> for RustLogFilter {
    fn enabled(
        &self,
        meta: &tracing::Metadata<'_>,
        _ctx: &tracing_subscriber::layer::Context<'_, S>,
    ) -> bool {
        self.allowed(meta.target(), *meta.level())
    }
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
        gefach::xwayland::note_child_reaped(state, pid as u32);
        if Some(pid as u32) == state.primary_client_pid {
            info!("Primary session client exited; terminating gefach");
            state.running = false;
        }
    }
}

fn setup_event_loop<D: 'static>(
    args: &Args,
    display_handle: DisplayHandle,
    display_fd: std::os::fd::OwnedFd,
    state_of: fn(&mut D) -> &mut GefachState,
    display_of: fn(&mut D) -> &mut Display<GefachState>,
) -> Result<(EventLoop<'static, D>, GefachState)> {
    let event_loop: EventLoop<'static, D> = EventLoop::try_new()?;
    let sock = match args.socket.as_deref() {
        Some(name) => ListeningSocketSource::with_name(name)?,
        None => ListeningSocketSource::new_auto()?,
    };
    let socket_name = sock.socket_name().to_string_lossy().into_owned();
    let mut state = GefachState::new(
        display_handle,
        socket_name.clone(),
        args.config.clone(),
        args.config_dir.clone(),
        args.merge_config,
    );
    let h = event_loop.handle();
    register_labwc_runtime(&h, &mut state, state_of)?;
    let layout_sock = init_and_register_layout_ipc(&mut state, &h, state_of);
    h.insert_source(sock, move |stream, _, d: &mut D| {
        if let Err(err) =
            state_of(d).display_handle.insert_client(stream, Arc::new(GefachClientState::default()))
        {
            warn!("Failed to insert client: {err}");
        }
    })
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    h.insert_source(
        Generic::new(display_fd, Interest::READ, Mode::Level),
        move |_, _, d: &mut D| {
            let st_ptr: *mut GefachState = state_of(d);
            let disp = display_of(d);
            // SAFETY: `state_of` and `display_of` return disjoint fields (`data.state` and `data.display`).
            let _ = unsafe { disp.dispatch_clients(&mut *st_ptr) };
            // Image-description `done` and a keyboard enter after a client
            // disconnect both have to leave after this dispatch returns.
            unsafe { &mut *st_ptr }.after_dispatch();
            let _ = disp.flush_clients();
            Ok(PostAction::Continue)
        },
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let sigs = Signals::new(&[
        Signal::SIGTERM,
        Signal::SIGINT,
        Signal::SIGHUP,
        Signal::SIGCHLD,
        Signal::SIGUSR1,
        Signal::SIGUSR2,
    ])?;
    h.insert_source(sigs, move |ev, _, d: &mut D| match ev.signal() {
        Signal::SIGTERM | Signal::SIGINT => state_of(d).running = false,
        Signal::SIGHUP => state_of(d).pending_reconfigure = true,
        Signal::SIGCHLD => reap_children(state_of(d)),
        Signal::SIGUSR1 => state_of(d).force_pzdc_guard(true),
        Signal::SIGUSR2 => state_of(d).force_pzdc_guard(false),
        _ => {}
    })
    .map_err(|e| anyhow::anyhow!("{e}"))?;

    export_session_env(&socket_name, layout_sock.as_deref());
    Ok((event_loop, state))
}

fn main() -> Result<()> {
    gefach::runtime::tighten_process_allocator();
    let args = parse_args()?;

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
    if let Some(mode) = args.debug_control.as_deref() {
        if let Some(sig) = gefach::pzdc_guard::debug_control_signal(mode) {
            send_signal_to_gefach_pid(sig);
            return Ok(());
        }
    }

    die_on_suid();
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let default_level = if args.debug {
        LevelFilter::DEBUG
    } else if args.verbose {
        LevelFilter::INFO
    } else {
        LevelFilter::WARN
    };
    let rust_log = std::env::var("RUST_LOG").unwrap_or_default();
    let filter = RustLogFilter::parse(&rust_log, default_level);
    tracing_subscriber::registry()
        .with(tracing_subscriber::Layer::with_filter(tracing_subscriber::fmt::layer(), filter))
        .init();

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

    let config_dir = args.config_dir.clone();
    let merge_config = args.merge_config;
    let startup_cmd = args.startup.clone();
    let session_cmd = args.session.clone();

    let is_drm_session = matches!(backend_kind, BackendKind::Drm | BackendKind::Auto);

    let run_startup = move |state: &mut GefachState| {
        let ipc_path = state.layout_ipc.as_ref().map(|s| s.path().to_path_buf());
        export_session_env(&state.socket_name, ipc_path.as_deref());
        gefach::xwayland::start(state);
        if is_drm_session {
            sync_activation_environment(&state.rc.environment);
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
            let (mut event_loop, state) = setup_event_loop::<UdevData>(
                &args,
                display_handle,
                display_fd,
                udev_state,
                udev_display,
            )?;
            run_udev(display, state, &mut event_loop, run_startup)?;
        }
        #[cfg(feature = "winit-backend")]
        BackendKind::Winit => {
            // setup_event_loop exports the nested Wayland socket name for clients,
            // but winit itself must first open its own host window (X11 or the
            // outer compositor). Restore the host display variables for
            // WinitEventLoop::new; run_startup re-exports the nested socket for
            // spawned clients afterwards.
            let host_wayland_display = std::env::var_os("WAYLAND_DISPLAY");
            let host_wayland_socket = std::env::var_os("WAYLAND_SOCKET");
            let host_display = std::env::var_os("DISPLAY");
            let host_xauthority = std::env::var_os("XAUTHORITY");
            let (mut event_loop, state) = setup_event_loop::<WinitData>(
                &args,
                display_handle,
                display_fd,
                winit_state,
                winit_display,
            )?;
            let restore = |name: &str, value: Option<std::ffi::OsString>| match value {
                Some(value) => unsafe { std::env::set_var(name, value) },
                None => unsafe { std::env::remove_var(name) },
            };
            restore("WAYLAND_DISPLAY", host_wayland_display);
            restore("WAYLAND_SOCKET", host_wayland_socket);
            restore("DISPLAY", host_display);
            restore("XAUTHORITY", host_xauthority);
            run_winit(display, state, &mut event_loop, &args.title, run_startup)?;
        }
        #[cfg(not(feature = "winit-backend"))]
        BackendKind::Winit => {
            anyhow::bail!("This binary was built without the 'winit-backend' feature");
        }
        BackendKind::Headless => {
            let (mut event_loop, state) = setup_event_loop::<HeadlessData>(
                &args,
                display_handle,
                display_fd,
                headless_state,
                headless_display,
            )?;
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
