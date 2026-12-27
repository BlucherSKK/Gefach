#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, version 3 of the License.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program.  If not, see <https://www.gnu.org/licenses/>.
set -euo pipefail

# Automated end-to-end verification inside the running Debian 13 VM.

SSH_KEY="$1"
SSH_PORT="$2"
QMP_SOCK="$3"
RUNTIME_DIR="$4"

SSH_OPTS=(-i "${SSH_KEY}" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 -p "${SSH_PORT}")

echo "Waiting for VM SSH on 127.0.0.1:${SSH_PORT}..."
for i in $(seq 1 90); do
    if ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 "true" >/dev/null 2>&1; then
        echo "  SSH ready after ${i}s"
        break
    fi
    if [[ "${i}" -eq 90 ]]; then
        echo "ERROR: Timed out waiting for VM SSH" >&2
        tail -n 40 "${RUNTIME_DIR}/serial.log" >&2 || true
        exit 1
    fi
    sleep 1
done

echo "Waiting for gefach Wayland session..."
for i in $(seq 1 45); do
    if ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 "pgrep -x gefach >/dev/null && test -S /run/user/1000/wayland-0 && test -S /run/user/1000/gefach-layout.sock" >/dev/null 2>&1; then
        echo "  gefach running with wayland-0 and gefach-layout.sock after ${i}s"
        break
    fi
    if [[ "${i}" -eq 45 ]]; then
        echo "ERROR: gefach did not start cleanly!" >&2
        ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 "cat /tmp/gefach.log; echo '--- DRM ---'; head -n 10 /sys/class/drm/card*-Virtual-*/status /sys/class/drm/card*-Virtual-*/modes 2>&1; echo '--- DMESG ---'; sudo dmesg | grep -iE 'drm|virtio|edid' | tail -n 30" >&2 || true
        exit 1
    fi
    sleep 1
done

# Give autostart clients (foot + gefnag) a moment to map.
sleep 3

echo "=== 0. Checking zero libxkbcommon linkage in /usr/local/bin/gefach ==="
ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 '
set -e
echo "ldd /usr/local/bin/gefach:"
ldd /usr/local/bin/gefach
if ldd /usr/local/bin/gefach | grep -i xkb; then
    echo "FAIL: gefach still links libxkbcommon!"
    exit 1
fi
echo "  OK: ZERO libxkbcommon linkage in /usr/local/bin/gefach"
test -x /usr/local/bin/gefach-config-wizard
/usr/local/bin/gefach-config-wizard --help >/dev/null
echo "  OK: /usr/local/bin/gefach-config-wizard installed"
test -x /usr/local/bin/gefach-update-wizard
/usr/local/bin/gefach-update-wizard --help >/dev/null
echo "  OK: /usr/local/bin/gefach-update-wizard installed"
'

echo "=== 1. Checking DRM connectors & kernel modes ==="
ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 '
set -e
for c in Virtual-1 Virtual-2 Virtual-3; do
    p=$(echo /sys/class/drm/card*-$c)
    echo "Connector $c ($p): status=$(cat "$p/status")"
    echo "  modes: $(tr "\n" " " < "$p/modes")"
    test "$(cat "$p/status")" = "connected"
done
'

echo "=== 2. Checking wlr-randr 3-monitor layout & refresh rates ==="
RANDR_OUT="$(ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 'XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-0 wlr-randr')"
echo "${RANDR_OUT}"

python3 - "${RANDR_OUT}" <<'PY'
import re, sys

text = sys.argv[1]
blocks = {}
cur = None
for line in text.splitlines():
    m = re.match(r'^(\S+)\s+"', line)
    if m:
        cur = m.group(1)
        blocks[cur] = [line]
    elif cur:
        blocks[cur].append(line)

expected = [
    ("Virtual-1", 1280, 720, 60.0, "720,0",  "normal"),
    ("Virtual-2",  720, 480, 75.0, "0,120",  "normal"),
    ("Virtual-3",  720, 360, 30.0, "2000,0", "90"),
]

for name, ew, eh, ehz, epos, etr in expected:
    if name not in blocks:
        raise SystemExit(f"FAIL: missing output {name}")
    b = "\n".join(blocks[name])
    if "Enabled: yes" not in b:
        raise SystemExit(f"FAIL: {name} is not enabled:\n{b}")
    m_mode = re.search(r'(\d+)x(\d+)\s+px,\s+([\d.]+)\s+Hz.*\([^)]*\bcurrent\b[^)]*\)', b)
    if not m_mode:
        raise SystemExit(f"FAIL: no current mode line for {name}:\n{b}")
    w, h, hz = int(m_mode.group(1)), int(m_mode.group(2)), float(m_mode.group(3))
    if (w, h) != (ew, eh):
        raise SystemExit(f"FAIL: {name} resolution {w}x{h} != expected {ew}x{eh}")
    if abs(hz - ehz) > 1.5:
        raise SystemExit(f"FAIL: {name} refresh {hz:.2f}Hz != expected {ehz:.2f}Hz")
    if f"Position: {epos}" not in b:
        raise SystemExit(f"FAIL: {name} position mismatch (expected {epos}):\n{b}")
    if f"Transform: {etr}" not in b:
        raise SystemExit(f"FAIL: {name} transform mismatch (expected {etr}):\n{b}")
    print(f"  OK: {name} -> {w}x{h} @ {hz:.2f} Hz, pos=({epos}), transform={etr}")
PY

echo "=== 3. Checking advertised Wayland protocols ==="
WL_INFO="$(ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 'XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-0 wayland-info')"
for proto in wl_compositor xdg_wm_base zwlr_layer_shell_v1 zwlr_output_manager_v1 zxdg_decoration_manager_v1 zwlr_screencopy_manager_v1; do
    echo "${WL_INFO}" | grep -q "${proto}" || { echo "FAIL: missing protocol ${proto}"; exit 1; }
    echo "  OK: ${proto}"
done
OUTPUT_COUNT="$(echo "${WL_INFO}" | grep -c "interface: 'wl_output'" || true)"
echo "  wl_output count: ${OUTPUT_COUNT}"
test "${OUTPUT_COUNT}" -eq 3 || { echo "FAIL: expected 3 wl_outputs, got ${OUTPUT_COUNT}"; exit 1; }

echo "=== 4. Verifying Wayland clients & grim screencopy ==="
ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 '
set -e
export XDG_RUNTIME_DIR=/run/user/1000
export WAYLAND_DISPLAY=wayland-0
echo "Running clients:"
ps -eo pid,comm | grep -E "gefach|foot|gefnag|waybar|socat" || true
pgrep -x gefach >/dev/null
if ! pgrep -x waybar >/dev/null; then
    echo "FAIL: waybar is not running!"
    cat /tmp/waybar.log 2>/dev/null || true
    exit 1
fi
if ! pgrep -x socat >/dev/null; then
    echo "FAIL: socat (waybar custom/layout subscriber) is not running!"
    cat /tmp/waybar.log 2>/dev/null || true
    exit 1
fi
echo "  OK: waybar and socat (custom/layout) are running"
cat /tmp/waybar.log 2>/dev/null || true
if command -v grim >/dev/null 2>&1; then
    if timeout 10 grim -o Virtual-1 /tmp/grim-v1.png; then
        ls -lh /tmp/grim-v1.png
    else
        echo "WARN: grim -o Virtual-1 timed out or returned non-zero (non-fatal if no screencopy frame ready)"
    fi
fi
pgrep -x gefach >/dev/null
'

echo "=== 4b. Verifying live Unix layout socket + Alt+Shift switching + Alt+Shift+Tab guard ==="
python3 - "${QMP_SOCK}" "${SSH_KEY}" "${SSH_PORT}" <<'PY'
import json, shlex, socket, subprocess, sys, time

qmp_sock, ssh_key, ssh_port = sys.argv[1], sys.argv[2], sys.argv[3]
ssh_base = [
    "ssh", "-i", ssh_key,
    "-o", "StrictHostKeyChecking=no",
    "-o", "UserKnownHostsFile=/dev/null",
    "-o", "ConnectTimeout=5",
    "-p", ssh_port,
    "gefach@127.0.0.1",
]

# Start a persistent subscriber reading NDJSON lines from gefach-layout.sock inside the VM
sub_code = r"""
import socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect("/run/user/1000/gefach-layout.sock")
s.settimeout(12.0)
f = s.makefile("r")
for _ in range(3):
    line = f.readline()
    if not line:
        break
    print(line.strip(), flush=True)
s.close()
"""
sub = subprocess.Popen(
    ssh_base + [f"python3 -u -c {shlex.quote(sub_code)}"],
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
)

def qmp_send_key(keys):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(qmp_sock)
    f = s.makefile("rw")
    f.readline()
    f.write(json.dumps({"execute": "qmp_capabilities"}) + "\n")
    f.flush()
    f.readline()
    f.write(json.dumps({
        "execute": "send-key",
        "arguments": {
            "keys": [{"type": "qcode", "data": k} for k in keys],
            "hold-time": 80,
        },
    }) + "\n")
    f.flush()
    resp = json.loads(f.readline())
    s.close()
    if "error" in resp:
        raise SystemExit(f"FAIL: QMP send-key {keys} failed: {resp}")

# 1. Read initial layout (must be US)
line1 = sub.stdout.readline().strip()
if not line1:
    err = sub.stderr.read()
    raise SystemExit(f"FAIL: no initial JSON from gefach-layout.sock (stderr={err})")
d1 = json.loads(line1)
print(f"  initial: {line1}")
assert d1["code"] == "us" and d1["text"] == "US" and d1["layouts"] == ["us", "ru"], d1

# 2. Send real Alt+Shift via QMP -> must switch to RU
qmp_send_key(["alt", "shift"])
line2 = sub.stdout.readline().strip()
if not line2:
    err = sub.stderr.read()
    raise SystemExit(f"FAIL: Alt+Shift did not broadcast RU update (stderr={err})")
d2 = json.loads(line2)
print(f"  after Alt+Shift: {line2}")
assert d2["code"] == "ru" and d2["text"] == "RU" and d2["index"] == 1, d2

# 3. Send Alt+Shift+Tab -> must NOT switch layout!
qmp_send_key(["alt", "shift", "tab"])
time.sleep(0.6)
get_cmd = r'''python3 -c '
import socket
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect("/run/user/1000/gefach-layout.sock")
print(s.recv(4096).decode().strip())
s.close()
' '''
cur_after_tab = subprocess.check_output(ssh_base + [get_cmd], text=True).strip()
d_tab = json.loads(cur_after_tab)
print(f"  after Alt+Shift+Tab (must stay ru): {cur_after_tab}")
assert d_tab["code"] == "ru", f"FAIL: Alt+Shift+Tab unexpectedly switched layout: {d_tab}"

# 4. Send 'next\n' command over the Unix socket (Waybar on-click) -> must switch back to US
next_cmd = r'''python3 -c '
import socket
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect("/run/user/1000/gefach-layout.sock")
s.recv(4096)
s.sendall(b"next\n")
s.close()
' '''
subprocess.check_call(ssh_base + [next_cmd])
line3 = sub.stdout.readline().strip()
if not line3:
    err = sub.stderr.read()
    raise SystemExit(f"FAIL: socket 'next' did not broadcast US update (stderr={err})")
d3 = json.loads(line3)
print(f"  after socket 'next': {line3}")
assert d3["code"] == "us" and d3["text"] == "US" and d3["index"] == 0, d3

sub.wait(timeout=5)
print("  OK: Live Unix layout socket + Alt+Shift + Alt+Shift+Tab guard + Waybar on-click all passed!")
PY

echo "=== 5. Checking gefach log ==="
ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 'cat /tmp/gefach.log'

echo "=== 6. Taking QMP screendumps of all 3 virtual heads ==="
python3 - "${QMP_SOCK}" "${RUNTIME_DIR}" <<'PY'
import json, os, socket, sys

qmp_sock, out_dir = sys.argv[1], sys.argv[2]
expected_dims = [(1280, 720), (720, 480), (720, 360)]

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(qmp_sock)
f = s.makefile("rw")
f.readline()  # greeting
f.write(json.dumps({"execute": "qmp_capabilities"}) + "\n")
f.flush()
f.readline()

def parse_ppm(path):
    with open(path, "rb") as fp:
        magic = fp.readline().strip()
        if magic != b"P6":
            raise ValueError(f"unexpected PPM magic {magic}")
        tokens = []
        while len(tokens) < 3:
            line = fp.readline()
            if not line:
                break
            line = line.split(b"#", 1)[0].strip()
            if line:
                tokens.extend(line.split())
        w, h, maxv = int(tokens[0]), int(tokens[1]), int(tokens[2])
        data = fp.read()
        return w, h, maxv, data

for idx, (ew, eh) in enumerate(expected_dims):
    ppm = os.path.join(out_dir, f"monitor_{idx+1}.ppm")
    if os.path.exists(ppm):
        os.remove(ppm)
    cmd = {
        "execute": "screendump",
        "arguments": {"filename": ppm, "device": "video0", "head": idx},
    }
    f.write(json.dumps(cmd) + "\n")
    f.flush()
    resp = json.loads(f.readline())
    if "error" in resp:
        raise SystemExit(f"FAIL: QMP screendump head {idx} failed: {resp}")
    if not os.path.exists(ppm):
        raise SystemExit(f"FAIL: {ppm} not created")
    w, h, maxv, data = parse_ppm(ppm)
    if (w, h) != (ew, eh):
        raise SystemExit(f"FAIL: head {idx} framebuffer {w}x{h} != expected {ew}x{eh}")
    if len(data) < w * h * 3:
        raise SystemExit(f"FAIL: head {idx} truncated pixel data ({len(data)} < {w*h*3})")
    sample = data[::127]
    nonzero = sum(1 for b in sample if b != 0)
    unique = len(set(sample))
    if nonzero == 0:
        raise SystemExit(f"FAIL: head {idx} screendump is completely black (all zeros)")
    print(f"  OK: head {idx} ({ppm}): {w}x{h}, {os.path.getsize(ppm)} bytes, nonzero={nonzero}/{len(sample)}, unique_vals={unique}")

s.close()
PY

echo "=== 7. Powering off VM cleanly ==="
ssh "${SSH_OPTS[@]}" gefach@127.0.0.1 'sudo poweroff' || true
sleep 2
echo "=== ALL 3-MONITOR + PURE-RUST XKB + LAYOUT IPC VERIFICATION CHECKS PASSED ==="
