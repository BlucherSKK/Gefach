#!/usr/bin/env bash
# Runtime smoke checks for manual QA: headless binary, Xwayland, winit under
# Xvfb, and the session-bus notification path. Each mode isolates its own
# runtime directory and never touches the caller's Wayland or layout sockets.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN="${GEFACH_BIN:-$ROOT/target/debug/gefach}"
MODE="${1:-headless}"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/gefach-qa-smoke.XXXXXX")"
RUN_DIR="$TMP/run"
HOME_DIR="$TMP/home"
CFG_DIR="$TMP/config"
mkdir -p "$RUN_DIR" "$HOME_DIR" "$CFG_DIR"
chmod 700 "$RUN_DIR"
PIDS=()

cleanup() {
  for pid in "${PIDS[@]:-}"; do
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
      kill -TERM "$pid" 2>/dev/null || true
    fi
  done
  sleep 0.2
  for pid in "${PIDS[@]:-}"; do
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "QA smoke ($MODE) failed: $*" >&2
  for f in "$TMP"/*.log; do
    [ -f "$f" ] && { echo "--- $f ---" >&2; tail -80 "$f" >&2; }
  done
  exit 1
}

isolated_env() {
  env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u GEFACH_LAYOUT_SOCKET -u GEFACH_PID \
    -u DISPLAY -u XAUTHORITY \
    XDG_RUNTIME_DIR="$RUN_DIR" \
    HOME="$HOME_DIR" \
    XDG_CONFIG_HOME="$HOME_DIR/.config" \
    XDG_STATE_HOME="$HOME_DIR/.local/state" \
    GEFACH_LAYOUT_SOCKET="$RUN_DIR/layout.sock" \
    "$@"
}

STARTED_PID=""
start_gefach() {
  local backend="$1" socket="$2" session="$3" log="$4"
  env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u GEFACH_LAYOUT_SOCKET -u GEFACH_PID \
    -u DISPLAY -u XAUTHORITY \
    XDG_RUNTIME_DIR="$RUN_DIR" HOME="$HOME_DIR" \
    XDG_CONFIG_HOME="$HOME_DIR/.config" XDG_STATE_HOME="$HOME_DIR/.local/state" \
    GEFACH_LAYOUT_SOCKET="$RUN_DIR/layout.sock" \
    "$BIN" --backend "$backend" --config-dir "$CFG_DIR" \
    --socket "$socket" -V --session "$session" >"$log" 2>&1 &
  local pid=$!
  PIDS+=("$pid")
  for _ in $(seq 1 100); do
    if [ -S "$RUN_DIR/$socket" ]; then
      STARTED_PID="$pid"
      return 0
    fi
    kill -0 "$pid" 2>/dev/null || fail "gefach exited before creating $socket"
    sleep 0.1
  done
  fail "timed out waiting for Wayland socket $socket"
}

wait_exit() {
  local pid="$1" label="$2"
  for _ in $(seq 1 50); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.1
  done
  fail "$label did not exit"
}

stop_gefach() {
  local pid="$1" log="$2"
  local child=""
  child="$(pgrep -P "$pid" 2>/dev/null | head -n 1 || true)"
  GEFACH_PID="$pid" "$BIN" --exit >/dev/null 2>&1 || true
  wait_exit "$pid" "gefach"
  grep -q "gefach exited cleanly" "$log" || fail "missing clean exit line"
  if [ -n "$child" ]; then
    kill -TERM "$child" 2>/dev/null || true
  fi
}

mode_headless() {
  local log="$TMP/headless.log"
  local pid
  start_gefach headless gefach-qa "sleep 30" "$log"
  pid="$STARTED_PID"
  isolated_env WAYLAND_DISPLAY=gefach-qa wayland-info >"$TMP/wayland-info.txt" 2>"$TMP/wayland-info.err" \
    || fail "wayland-info failed"
  for iface in wl_compositor wl_shm xdg_wm_base zwlr_layer_shell_v1 wl_seat; do
    grep -q "interface: '$iface'" "$TMP/wayland-info.txt" || fail "missing Wayland global $iface"
  done
  grep -q "Headless backend initialized with 1 output" "$log" || fail "missing headless backend log"
  stop_gefach "$pid" "$log"
  echo "headless smoke: ok"

  local exit_log="$TMP/session-exit.log"
  isolated_env timeout 15s "$BIN" --backend headless --config-dir "$CFG_DIR" \
    --socket gefach-exit --session /bin/true >"$exit_log" 2>&1 \
    || fail "primary session exit did not finish cleanly"
  echo "headless session-exit smoke: ok"
}

mode_xwayland() {
  local log="$TMP/xwayland.log"
  local pid
  start_gefach headless gefach-xwl "sleep 30" "$log"
  pid="$STARTED_PID"
  for _ in $(seq 1 100); do
    grep -q "Xwayland ready on :[0-9]" "$log" && break
    kill -0 "$pid" 2>/dev/null || fail "gefach exited while starting Xwayland"
    sleep 0.1
  done
  local display
  display="$(grep -o 'Xwayland ready on :[0-9]*' "$log" | tail -n 1 | awk '{print $NF}')"
  [ -n "$display" ] || fail "Xwayland did not become ready"
  local auth="$RUN_DIR/gefach-xauth-${display#:}"
  [ -f "$auth" ] || fail "missing Xauthority file $auth"

  local xenv=(env -u WAYLAND_DISPLAY -u GEFACH_LAYOUT_SOCKET DISPLAY="$display" XAUTHORITY="$auth")
  "${xenv[@]}" xprop -root _NET_SUPPORTED >"$TMP/xprop.txt" 2>"$TMP/xprop.err" \
    || fail "xprop root query failed"
  grep -q "_NET_ACTIVE_WINDOW" "$TMP/xprop.txt" || fail "missing _NET_ACTIVE_WINDOW in _NET_SUPPORTED"
  grep -q "_NET_SUPPORTING_WM_CHECK" "$TMP/xprop.txt" || fail "missing _NET_SUPPORTING_WM_CHECK"
  "${xenv[@]}" xprop -root _NET_SUPPORTING_WM_CHECK >"$TMP/wm-check.txt" 2>&1 \
    || fail "missing _NET_SUPPORTING_WM_CHECK root property"

  "${xenv[@]}" xmessage -name gefach-qa -title gefach-qa "qa smoke" >"$TMP/xmessage.log" 2>&1 &
  local msg_pid=$!
  PIDS+=("$msg_pid")
  local wid=""
  for _ in $(seq 1 100); do
    wid="$("${xenv[@]}" xdotool search --name 'gefach-qa' 2>/dev/null | head -n 1 || true)"
    [ -n "$wid" ] && break
    kill -0 "$msg_pid" 2>/dev/null || fail "xmessage exited before mapping"
    sleep 0.1
  done
  [ -n "$wid" ] || fail "xmessage window did not appear"
  "${xenv[@]}" xdotool windowactivate --sync "$wid" >/dev/null 2>&1 || true
  sleep 0.2
  grep -q "Xwayland" "$log" || fail "no Xwayland activity in log"
  kill -TERM "$msg_pid" 2>/dev/null || true
  stop_gefach "$pid" "$log"
  echo "xwayland smoke: ok"
}

mode_winit() {
  local log="$TMP/winit.log"
  env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u GEFACH_LAYOUT_SOCKET -u GEFACH_PID \
    -u DISPLAY -u XAUTHORITY \
    XDG_RUNTIME_DIR="$RUN_DIR" HOME="$HOME_DIR" \
    XDG_CONFIG_HOME="$HOME_DIR/.config" XDG_STATE_HOME="$HOME_DIR/.local/state" \
    GEFACH_LAYOUT_SOCKET="$RUN_DIR/layout.sock" \
    LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe EGL_PLATFORM=x11 \
    xvfb-run -a timeout --signal=TERM --kill-after=2s 20s \
      "$BIN" --backend winit --config-dir "$CFG_DIR" \
      --socket gefach-winit -V --session /bin/true >"$log" 2>&1 \
    || fail "winit smoke failed or timed out"
  grep -q "Winit nested backend started" "$log" || fail "winit backend did not start"
  echo "winit smoke: ok"
}

mode_dbus_inner() {
  local log="$TMP/dbus-gefach.log"
  local mon="$TMP/dbus-monitor.log"
  dbus-monitor --session "type='method_call',interface='org.freedesktop.Notifications'" \
    >"$mon" 2>&1 &
  local mon_pid=$!
  PIDS+=("$mon_pid")
  sleep 0.3
  local pid
  start_gefach headless gefach-dbus "sleep 30" "$log"
  pid="$STARTED_PID"
  sleep 0.3
  GEFACH_PID="$pid" "$BIN" --reconfigure >/dev/null 2>&1 || fail "--reconfigure failed"
  local ok=0
  for _ in $(seq 1 50); do
    if grep -q "member=Notify" "$mon" && grep -q "Reconfigured" "$mon"; then
      ok=1
      break
    fi
    sleep 0.1
  done
  [ "$ok" = 1 ] || fail "no org.freedesktop.Notifications.Notify for Reconfigured"
  stop_gefach "$pid" "$log"
  echo "dbus notification smoke: ok"
}

mode_dbus() {
  if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    exec dbus-run-session -- "$0" dbus
  fi
  mode_dbus_inner
}

case "$MODE" in
  headless) mode_headless ;;
  xwayland) mode_xwayland ;;
  winit) mode_winit ;;
  dbus) mode_dbus ;;
  *) fail "unknown mode $MODE (use headless, xwayland, winit, dbus)" ;;
esac
