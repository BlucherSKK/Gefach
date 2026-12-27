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

# Build Rust Gefach (targeting Debian 13 ABI via Docker when available, with ZERO libxkbcommon)
# and launch an isolated Debian 13 (Trixie) QEMU/KVM VM with 3 configured monitors:
#   - Primary (Virtual-1): 1280x720 @ 60Hz  at (720, 0)    normal
#   - Left    (Virtual-2):  720x480 @ 75Hz  at (0, 120)    normal
#   - Right   (Virtual-3):  720x360 @ 30Hz  at (2000, 0)   vertical (transform 90)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
CACHE_DIR="${SCRIPT_DIR}/.cache"
RUNTIME_DIR="${SCRIPT_DIR}/.runtime"
SHARE_DIR="${RUNTIME_DIR}/share"
EDID_DIR="${CACHE_DIR}/edid"

BASE_IMAGE_URL="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-generic-amd64.qcow2"
BASE_IMAGE="${CACHE_DIR}/debian-13-generic-amd64.qcow2"
VM_DISK="${CACHE_DIR}/debian-gefach.qcow2"
PROVISION_MARKER="${CACHE_DIR}/.provisioned"
SSH_KEY="${CACHE_DIR}/vm_key"
BUILDER_IMAGE="gefach-debian-builder:trixie"
SSH_PORT="${GEFACH_VM_SSH_PORT:-2222}"

DISPLAY_MODE="grid"
DUMP_GRID_PATH=""
REBUILD_IMAGE=0
SKIP_BUILD=0
DO_VERIFY=0
BUILD_MODE="${BUILD_MODE:-auto}"

usage() {
    cat <<EOF
Usage: $(basename "$0") [options]

Options:
  --display <grid|gtk|sdl|spice|headless>  QEMU display backend (default: grid — all 3 monitors in 1 window)
  --dump-grid <path.png>                   Capture 3-monitor grid via D-Bus to PNG and exit
  --rebuild-image                          Force re-provisioning of Debian 13 VM disk
  --skip-build                             Skip cargo build (reuse existing binary)
  --verify                                 Boot headless, run full verification, poweroff
  -h, --help                               Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --display)
            DISPLAY_MODE="$2"
            shift 2
            ;;
        --dump-grid)
            DUMP_GRID_PATH="$2"
            DISPLAY_MODE="grid"
            shift 2
            ;;
        --rebuild-image)
            REBUILD_IMAGE=1
            shift
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --verify)
            DO_VERIFY=1
            DISPLAY_MODE="headless"
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

# Unset broken SOCKS5 proxy vars unless user explicitly sets KEEP_PROXY=1
if [[ "${KEEP_PROXY:-0}" != "1" ]]; then
    unset HTTPS_PROXY ALL_PROXY https_proxy all_proxy HTTP_PROXY http_proxy
fi

mkdir -p "${CACHE_DIR}" "${RUNTIME_DIR}" "${SHARE_DIR}/bin" "${SHARE_DIR}/configs" "${EDID_DIR}"

# ---------------------------------------------------------------------------
# 1. Generate custom EDID blobs for exact 60Hz / 75Hz / 30Hz modes
# ---------------------------------------------------------------------------
echo "[1/4] Generating custom EDIDs..."
python3 "${SCRIPT_DIR}/gen_edid.py" "${EDID_DIR}"

# ---------------------------------------------------------------------------
# 2. Build Rust Gefach + gefnag (Debian 13 glibc 2.41 ABI via Docker if available)
# ---------------------------------------------------------------------------
copy_artifacts() {
    local bin_dir="$1"
    cp -f "${bin_dir}/gefach" "${SHARE_DIR}/bin/gefach"
    cp -f "${bin_dir}/gefnag" "${SHARE_DIR}/bin/gefnag"
    chmod +x "${SHARE_DIR}/bin/gefach" "${SHARE_DIR}/bin/gefnag"
    if [[ -f "${REPO_ROOT}/clients/gefach-sensible-terminal" ]]; then
        cp -f "${REPO_ROOT}/clients/gefach-sensible-terminal" "${SHARE_DIR}/bin/gefach-sensible-terminal"
        chmod +x "${SHARE_DIR}/bin/gefach-sensible-terminal"
    fi
    if [[ -f "${REPO_ROOT}/clients/gefach-config-wizard" ]]; then
        rm -f "${SHARE_DIR}/bin/gefach-auto-outputs"
        cp -f "${REPO_ROOT}/clients/gefach-config-wizard" "${SHARE_DIR}/bin/gefach-config-wizard"
        chmod +x "${SHARE_DIR}/bin/gefach-config-wizard"
    fi
    if [[ -f "${REPO_ROOT}/clients/gefach-update-wizard" ]]; then
        cp -f "${REPO_ROOT}/clients/gefach-update-wizard" "${SHARE_DIR}/bin/gefach-update-wizard"
        chmod +x "${SHARE_DIR}/bin/gefach-update-wizard"
    fi
    cp -rf "${SCRIPT_DIR}/configs/." "${SHARE_DIR}/configs/"
    mkdir -p "${SHARE_DIR}/edid"
    cp -f "${EDID_DIR}"/*.bin "${SHARE_DIR}/edid/"
}

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    echo "[2/4] Building Rust Gefach & gefnag..."
    use_docker=0
    if [[ "${BUILD_MODE}" == "docker" ]]; then
        use_docker=1
    elif [[ "${BUILD_MODE}" == "auto" ]] && command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
        use_docker=1
    fi

    if [[ "${use_docker}" -eq 1 ]]; then
        if ! docker image inspect "${BUILDER_IMAGE}" >/dev/null 2>&1; then
            echo "  Building Debian Trixie Rust builder image (${BUILDER_IMAGE})..."
            docker build -t "${BUILDER_IMAGE}" -f "${SCRIPT_DIR}/Dockerfile.debian-builder" "${SCRIPT_DIR}"
        fi
        mkdir -p "${REPO_ROOT}/target-debian" "${HOME}/.cargo/registry" "${HOME}/.cargo/git"
        docker run --rm \
            -u "$(id -u):$(id -g)" \
            -e CARGO_HOME=/cargo \
            -e CARGO_TARGET_DIR=/work/target-debian \
            -v "${REPO_ROOT}:/work" \
            -v "${HOME}/.cargo/registry:/cargo/registry" \
            -v "${HOME}/.cargo/git:/cargo/git" \
            "${BUILDER_IMAGE}" \
            cargo build --release --bins
        copy_artifacts "${REPO_ROOT}/target-debian/release"
    else
        echo "  Docker unavailable; building with host cargo (BUILD_MODE=host)..."
        (cd "${REPO_ROOT}" && cargo build --release --bins)
        copy_artifacts "${REPO_ROOT}/target/release"
    fi
else
    echo "[2/4] Skipping build (--skip-build)..."
    if [[ -f "${REPO_ROOT}/target-debian/release/gefach" ]]; then
        copy_artifacts "${REPO_ROOT}/target-debian/release"
    elif [[ -f "${REPO_ROOT}/target/release/gefach" ]]; then
        copy_artifacts "${REPO_ROOT}/target/release"
    else
        echo "ERROR: No built gefach binary found!" >&2
        exit 1
    fi
fi

# ---------------------------------------------------------------------------
# 3. Download & provision Debian 13 (Trixie) VM image with 3-monitor config
# ---------------------------------------------------------------------------
if [[ ! -f "${SSH_KEY}" ]]; then
    ssh-keygen -t ed25519 -N "" -f "${SSH_KEY}" -C "gefach-vm" >/dev/null
fi
PUBKEY="$(cat "${SSH_KEY}.pub")"

if [[ "${REBUILD_IMAGE}" -eq 1 ]]; then
    rm -f "${VM_DISK}" "${PROVISION_MARKER}"
fi

if [[ ! -f "${BASE_IMAGE}" ]]; then
    echo "[3/4] Downloading Debian 13 generic cloud image..."
    curl -fL --retry 3 -o "${BASE_IMAGE}.tmp" "${BASE_IMAGE_URL}"
    mv -f "${BASE_IMAGE}.tmp" "${BASE_IMAGE}"
fi

make_seed_iso() {
    local seed_dir="${RUNTIME_DIR}/seed"
    local seed_iso="${RUNTIME_DIR}/seed.iso"
    rm -rf "${seed_dir}" "${seed_iso}"
    mkdir -p "${seed_dir}"

    local edid_primary edid_left edid_right
    edid_primary="$(base64 -w0 "${EDID_DIR}/primary-1280x720-60.bin")"
    edid_left="$(base64 -w0 "${EDID_DIR}/left-720x480-75.bin")"
    edid_right="$(base64 -w0 "${EDID_DIR}/right-720x360-30.bin")"

    cat > "${seed_dir}/meta-data" <<EOF
instance-id: gefach-trixie-3mon
local-hostname: gefach-vm
EOF

    cat > "${seed_dir}/user-data" <<EOF
#cloud-config
users:
  - name: gefach
    groups: [sudo, video, render, input]
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    ssh_authorized_keys:
      - ${PUBKEY}
chpasswd:
  list: |
    gefach:gefach
  expire: false
ssh_pwauth: true

write_files:
  - path: /etc/systemd/system/getty@tty1.service.d/autologin.conf
    permissions: '0644'
    content: |
      [Service]
      ExecStart=
      ExecStart=-/sbin/agetty --autologin gefach --noclear %I \$TERM

  - path: /etc/initramfs-tools/hooks/gefach-edid
    permissions: '0755'
    content: |
      #!/bin/sh
      PREREQ=""
      prereqs() { echo "\$PREREQ"; }
      case "\$1" in prereqs) prereqs; exit 0;; esac
      . /usr/share/initramfs-tools/hook-functions
      if [ -d /usr/lib/firmware/edid ]; then
          mkdir -p "\${DESTDIR}/usr/lib/firmware/edid"
          cp -f /usr/lib/firmware/edid/*.bin "\${DESTDIR}/usr/lib/firmware/edid/"
      fi

  - path: /usr/local/bin/start-gefach-vm.sh
    permissions: '0755'
    content: |
      #!/bin/bash
      set -e
      # Sync latest binaries and configs from 9p host share
      if ! mountpoint -q /mnt/gefach-host; then
          sudo mount -t 9p -o trans=virtio,version=9p2000.L,ro gefach_host /mnt/gefach-host 2>/dev/null || true
      fi
      if mountpoint -q /mnt/gefach-host; then
          sudo cp -f /mnt/gefach-host/bin/gefach /usr/local/bin/gefach
          sudo cp -f /mnt/gefach-host/bin/gefnag /usr/local/bin/gefnag
          sudo chmod +x /usr/local/bin/gefach /usr/local/bin/gefnag
          if [ -f /mnt/gefach-host/bin/gefach-sensible-terminal ]; then
              sudo cp -f /mnt/gefach-host/bin/gefach-sensible-terminal /usr/local/bin/gefach-sensible-terminal
              sudo chmod +x /usr/local/bin/gefach-sensible-terminal
          fi
          if [ -f /mnt/gefach-host/bin/gefach-config-wizard ]; then
              sudo rm -f /usr/local/bin/gefach-auto-outputs
              sudo cp -f /mnt/gefach-host/bin/gefach-config-wizard /usr/local/bin/gefach-config-wizard
              sudo chmod +x /usr/local/bin/gefach-config-wizard
          fi
          if [ -f /mnt/gefach-host/bin/gefach-update-wizard ]; then
              sudo cp -f /mnt/gefach-host/bin/gefach-update-wizard /usr/local/bin/gefach-update-wizard
              sudo chmod +x /usr/local/bin/gefach-update-wizard
          fi
          mkdir -p "\$HOME/.config/gefach"
          cp -rf /mnt/gefach-host/configs/. "\$HOME/.config/gefach/"
          rm -f "\$HOME/.config/gefach/autostart" "\$HOME/.config/gefach/environment"
          if [ -d /mnt/gefach-host/configs/waybar ]; then
              mkdir -p "\$HOME/.config/waybar"
              cp -rf /mnt/gefach-host/configs/waybar/. "\$HOME/.config/waybar/"
          fi
      fi

      export XDG_RUNTIME_DIR="/run/user/\$(id -u)"
      mkdir -p "\$XDG_RUNTIME_DIR"
      chmod 700 "\$XDG_RUNTIME_DIR"
      export LIBSEAT_BACKEND=seatd

      exec /usr/local/bin/gefach -V --backend drm --socket wayland-0 > /tmp/gefach.log 2>&1

  - path: /home/gefach/.bash_profile
    permissions: '0644'
    content: |
      if [ "\$(tty)" = "/dev/tty1" ] && [ -z "\$WAYLAND_DISPLAY" ]; then
          exec /usr/local/bin/start-gefach-vm.sh
      fi

  - path: /usr/local/bin/provision-gefach.sh
    permissions: '0755'
    content: |
      #!/bin/bash
      set -euo pipefail
      exec > /var/log/provision-gefach.log 2>&1
      trap 'echo "=== GEFACH PROVISIONING FAILED ===" > /dev/kmsg; tail -n 30 /var/log/provision-gefach.log > /dev/kmsg || true; sync; poweroff' ERR
      export DEBIAN_FRONTEND=noninteractive

      echo "=== GEFACH PROVISIONING START ===" > /dev/kmsg
      echo "=== Installing Debian 13 runtime deps for Rust Gefach (NO libxkbcommon0, NO xkb-data) ==="
      apt-get update
      apt-get install -y --no-install-recommends -o Dpkg::Options::=--force-confold \
          seatd libseat1 libinput10 libgbm1 libdrm2 \
          libwayland-server0 libwayland-client0 libpixman-1-0 \
          libegl1 libegl-mesa0 libgles2 libgl1-mesa-dri \
          fonts-dejavu-core python3 \
          waybar socat foot wlr-randr wayland-utils grim dbus-user-session psmisc procps

      echo "=== Writing custom EDID firmware files ==="
      mkdir -p /usr/lib/firmware/edid
      echo "${edid_primary}" | base64 -d > /usr/lib/firmware/edid/primary-1280x720-60.bin
      echo "${edid_left}"    | base64 -d > /usr/lib/firmware/edid/left-720x480-75.bin
      echo "${edid_right}"   | base64 -d > /usr/lib/firmware/edid/right-720x360-30.bin

      echo "=== Enabling seatd & 9p host mount ==="
      systemctl enable seatd.service
      mkdir -p /mnt/gefach-host
      if ! grep -q "gefach_host" /etc/fstab; then
          echo "gefach_host /mnt/gefach-host 9p trans=virtio,version=9p2000.L,ro,nofail 0 0" >> /etc/fstab
      fi

      echo "=== Configuring GRUB for 3 virtual monitors (60Hz / 75Hz / 30Hz) ==="
      KERNEL_ARGS="console=ttyS0,115200n8 console=tty1 video=Virtual-1:1280x720MR@60e video=Virtual-2:720x480MR@75e video=Virtual-3:720x360MR@30e drm.edid_firmware=Virtual-1:edid/primary-1280x720-60.bin,Virtual-2:edid/left-720x480-75.bin,Virtual-3:edid/right-720x360-30.bin"
      mkdir -p /etc/default/grub.d
      cat > /etc/default/grub.d/99-gefach-monitors.cfg <<GRUBEOF
      GRUB_CMDLINE_LINUX_DEFAULT="\${KERNEL_ARGS}"
      GRUB_TIMEOUT=1
      GRUBEOF
      update-initramfs -u
      update-grub

      chown -R gefach:gefach /home/gefach
      echo "=== GEFACH PROVISIONING COMPLETE ==="
      echo "=== GEFACH PROVISIONING COMPLETE ===" > /dev/kmsg
      sync
      poweroff

runcmd:
  - [ /usr/local/bin/provision-gefach.sh ]
EOF

    if command -v xorriso >/dev/null 2>&1; then
        xorriso -as mkisofs -output "${seed_iso}" -volid cidata -joliet -rock "${seed_dir}" >/dev/null 2>&1
    elif command -v genisoimage >/dev/null 2>&1; then
        genisoimage -output "${seed_iso}" -volid cidata -joliet -rock "${seed_dir}" >/dev/null 2>&1
    else
        echo "ERROR: xorriso or genisoimage is required to create cloud-init seed ISO" >&2
        exit 1
    fi
}

if [[ ! -f "${VM_DISK}" || ! -f "${PROVISION_MARKER}" ]]; then
    echo "[3/4] Provisioning Debian 13 VM disk (first run, takes ~1-2 min)..."
    rm -f "${VM_DISK}" "${PROVISION_MARKER}"
    qemu-img create -f qcow2 -F qcow2 -b "${BASE_IMAGE}" "${VM_DISK}" 10G
    make_seed_iso

    PROV_LOG="${RUNTIME_DIR}/provision.log"
    rm -f "${PROV_LOG}"

    timeout 600 qemu-system-x86_64 \
        -enable-kvm -cpu host -smp 4 -m 4096 \
        -machine q35 \
        -drive "file=${VM_DISK},if=virtio,format=qcow2,cache=unsafe" \
        -drive "file=${RUNTIME_DIR}/seed.iso,if=virtio,media=cdrom,readonly=on" \
        -netdev user,id=net0 \
        -device virtio-net-pci,netdev=net0 \
        -display none \
        -serial "file:${PROV_LOG}" \
        -monitor none

    if grep -q "GEFACH PROVISIONING COMPLETE" "${PROV_LOG}"; then
        touch "${PROVISION_MARKER}"
        echo "  Provisioning succeeded!"
    else
        echo "ERROR: Provisioning did not complete cleanly. Last 50 lines of ${PROV_LOG}:" >&2
        tail -n 50 "${PROV_LOG}" >&2
        exit 1
    fi
else
    echo "[3/4] Using cached provisioned Debian 13 VM disk (${VM_DISK})."
fi

# ---------------------------------------------------------------------------
# 4. Launch VM with 3 configured monitors
# ---------------------------------------------------------------------------
QMP_SOCK="${RUNTIME_DIR}/qmp.sock"
SERIAL_LOG="${RUNTIME_DIR}/serial.log"
rm -f "${QMP_SOCK}" "${SERIAL_LOG}"

DISPLAY_ARGS=()
SPICE_VIEWER_PID=""
case "${DISPLAY_MODE}" in
    grid)
        DISPLAY_ARGS=(-display dbus,gl=off)
        ;;
    gtk)
        DISPLAY_ARGS=(-display gtk,show-tabs=on,grab-on-hover=off)
        ;;
    sdl)
        DISPLAY_ARGS=(-display sdl)
        ;;
    spice)
        DISPLAY_ARGS=(-spice "port=5930,addr=127.0.0.1,disable-ticketing=on" -display none)
        ;;
    headless)
        DISPLAY_ARGS=(-display none)
        ;;
    *)
        echo "ERROR: Unsupported display mode: ${DISPLAY_MODE}" >&2
        exit 1
        ;;
esac

QEMU_CMD=(
    qemu-system-x86_64
    -enable-kvm -cpu host -smp 4 -m 4096
    -machine q35
    -drive "file=${VM_DISK},if=virtio,format=qcow2,cache=writeback"
    -device "virtio-vga,id=video0,max_outputs=3,edid=off,xres=1280,yres=720"
    -device virtio-keyboard-pci
    -device virtio-tablet-pci
    -virtfs "local,path=${SHARE_DIR},mount_tag=gefach_host,security_model=none,readonly=on"
    -netdev "user,id=net0,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22"
    -device virtio-net-pci,netdev=net0
    -qmp "unix:${QMP_SOCK},server=on,wait=off"
    -serial "file:${SERIAL_LOG}"
    "${DISPLAY_ARGS[@]}"
)

if [[ "${DO_VERIFY}" -eq 1 ]]; then
    echo "[4/4] Running automated 3-monitor headless verification..."
    "${QEMU_CMD[@]}" &
    QEMU_PID=$!
    cleanup_verify() {
        if kill -0 "${QEMU_PID}" 2>/dev/null; then
            kill "${QEMU_PID}" 2>/dev/null || true
            wait "${QEMU_PID}" 2>/dev/null || true
        fi
    }
    trap cleanup_verify EXIT

    "${SCRIPT_DIR}/verify_vm.sh" "${SSH_KEY}" "${SSH_PORT}" "${QMP_SOCK}" "${RUNTIME_DIR}"
    exit 0
fi

echo "[4/4] Launching Debian 13 VM with 3 monitors:"
echo "  Primary (Virtual-1): 1280x720 @ 60Hz  pos=(720,0)   normal"
echo "  Left    (Virtual-2):  720x480 @ 75Hz  pos=(0,120)   normal"
echo "  Right   (Virtual-3):  720x360 @ 30Hz  pos=(2000,0)  transform=90 (vertical)"
echo "  SSH: ssh -i ${SSH_KEY} -p ${SSH_PORT} gefach@127.0.0.1"

if [[ "${DISPLAY_MODE}" == "grid" ]]; then
    if ! command -v dbus-run-session >/dev/null 2>&1; then
        echo "ERROR: dbus-run-session is required for --display grid" >&2
        exit 1
    fi
    VIEWER_ARGS=()
    if [[ -n "${DUMP_GRID_PATH}" ]]; then
        VIEWER_ARGS=(--dump-grid "${DUMP_GRID_PATH}")
    fi
    exec dbus-run-session -- bash -c '
        set -euo pipefail
        viewer="$1"; shift
        n_viewer="$1"; shift
        viewer_args=("${@:1:$n_viewer}")
        shift "$n_viewer"
        "$@" &
        QEMU_PID=$!
        trap "kill $QEMU_PID 2>/dev/null || true; wait $QEMU_PID 2>/dev/null || true" EXIT INT TERM
        python3 "$viewer" "${viewer_args[@]}"
    ' _ "${SCRIPT_DIR}/monitor_grid_viewer.py" "${#VIEWER_ARGS[@]}" "${VIEWER_ARGS[@]}" "${QEMU_CMD[@]}"
elif [[ "${DISPLAY_MODE}" == "spice" ]] && command -v spicy >/dev/null 2>&1; then
    "${QEMU_CMD[@]}" &
    QEMU_PID=$!
    sleep 1
    spicy -h 127.0.0.1 -p 5930 &
    SPICE_VIEWER_PID=$!
    wait "${QEMU_PID}"
    kill "${SPICE_VIEWER_PID}" 2>/dev/null || true
else
    exec "${QEMU_CMD[@]}"
fi
