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
#
# Installer for Gefach: works from either a built git checkout (target/release/)
# or an extracted GitHub release tarball (bin/).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

FORCE_CONFIG=0
NO_AUTO_OUTPUTS=0
USER_ONLY=0
EXPLICIT_PREFIX="${PREFIX:-}"
PREFIX="${PREFIX:-/usr/local}"
SYSCONFDIR="${SYSCONFDIR:-/etc}"

usage() {
  cat <<'EOF'
Usage: ./install.sh [OPTIONS]

Options:
  --user-only        Install into ~/.local (unless PREFIX is set) and skip /etc/xdg/gefach
  --force-config     Overwrite existing ~/.config/gefach/{rc.xml,menu.xml,themerc-override} and re-run setup wizard
  --no-wizard        Skip running interactive gefach-config-wizard setup wizard
  --no-auto-outputs  Alias for --no-wizard
  --no-setup         Alias for --no-wizard
  -h, --help         Show this help message

Environment variables:
  PREFIX             Installation prefix (default: /usr/local, or ~/.local with --user-only)
  SYSCONFDIR         System config root (default: /etc)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user-only)
      USER_ONLY=1
      shift
      ;;
    --force-config)
      FORCE_CONFIG=1
      shift
      ;;
    --no-wizard|--no-auto-outputs|--no-setup)
      NO_AUTO_OUTPUTS=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: Unknown option '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

# Resolve invoking user so `sudo ./install.sh` populates that user's ~/.config/gefach.
TARGET_USER="${SUDO_USER:-${USER:-$(id -un)}}"
TARGET_HOME="${HOME}"
TARGET_GROUP="$(id -gn)"
if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
  PASSWD_ENTRY="$(getent passwd "${SUDO_USER}" || true)"
  if [[ -n "${PASSWD_ENTRY}" ]]; then
    TARGET_HOME="$(printf '%s' "${PASSWD_ENTRY}" | cut -d: -f6)"
  fi
  TARGET_GROUP="$(id -gn "${SUDO_USER}" || printf '%s' "${SUDO_USER}")"
fi

if [[ "${USER_ONLY}" -eq 1 && -z "${EXPLICIT_PREFIX}" ]]; then
  PREFIX="${TARGET_HOME}/.local"
fi

# Detect source layout: extracted release tarball vs built git repository.
pick_first() {
  for candidate in "$@"; do
    if [[ -f "${candidate}" ]]; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done
  return 1
}

BIN_GEFACH="$(pick_first \
  "${SCRIPT_DIR}/bin/gefach" \
  "${SCRIPT_DIR}/target/release/gefach" \
  "${SCRIPT_DIR}/target/x86_64-unknown-linux-gnu/release/gefach" \
  "${SCRIPT_DIR}/target/x86_64-unknown-linux-musl/release/gefach" \
  "${SCRIPT_DIR}/target/aarch64-unknown-linux-gnu/release/gefach" \
  "${SCRIPT_DIR}/target/aarch64-unknown-linux-musl/release/gefach")" || {
  echo "ERROR: Built gefach binary not found. Run 'cargo build --release --bins' first or run from an extracted release archive." >&2
  exit 1
}

BIN_GEFNAG="$(pick_first \
  "${SCRIPT_DIR}/bin/gefnag" \
  "${SCRIPT_DIR}/target/release/gefnag" \
  "${SCRIPT_DIR}/target/x86_64-unknown-linux-gnu/release/gefnag" \
  "${SCRIPT_DIR}/target/x86_64-unknown-linux-musl/release/gefnag" \
  "${SCRIPT_DIR}/target/aarch64-unknown-linux-gnu/release/gefnag" \
  "${SCRIPT_DIR}/target/aarch64-unknown-linux-musl/release/gefnag")" || {
  echo "ERROR: Built gefnag binary not found." >&2
  exit 1
}

BIN_TERM="$(pick_first \
  "${SCRIPT_DIR}/bin/gefach-sensible-terminal" \
  "${SCRIPT_DIR}/clients/gefach-sensible-terminal")" || {
  echo "ERROR: gefach-sensible-terminal script not found." >&2
  exit 1
}

BIN_AUTO_OUT="$(pick_first \
  "${SCRIPT_DIR}/bin/gefach-config-wizard" \
  "${SCRIPT_DIR}/clients/gefach-config-wizard")" || {
  echo "ERROR: gefach-config-wizard script not found." >&2
  exit 1
}

BIN_UPDATE="$(pick_first \
  "${SCRIPT_DIR}/bin/gefach-update-wizard" \
  "${SCRIPT_DIR}/clients/gefach-update-wizard")" || {
  echo "ERROR: gefach-update-wizard script not found." >&2
  exit 1
}

DATA_DESKTOP="$(pick_first \
  "${SCRIPT_DIR}/share/wayland-sessions/gefach.desktop" \
  "${SCRIPT_DIR}/data/gefach.desktop")"
DATA_PORTALS="$(pick_first \
  "${SCRIPT_DIR}/share/xdg-desktop-portal/gefach-portals.conf" \
  "${SCRIPT_DIR}/data/gefach-portals.conf")"
DATA_TARGET="$(pick_first \
  "${SCRIPT_DIR}/lib/systemd/user/gefach-session.target" \
  "${SCRIPT_DIR}/data/gefach-session.target")"
DATA_SVG="$(pick_first \
  "${SCRIPT_DIR}/share/icons/hicolor/scalable/apps/gefach.svg" \
  "${SCRIPT_DIR}/data/gefach.svg")"
DATA_SVG_SYM="$(pick_first \
  "${SCRIPT_DIR}/share/icons/hicolor/scalable/apps/gefach-symbolic.svg" \
  "${SCRIPT_DIR}/data/gefach-symbolic.svg")"
DATA_LOGO="$(pick_first \
  "${SCRIPT_DIR}/share/pixmaps/gefach-logo.png" \
  "${SCRIPT_DIR}/data/gefach-logo.png")"

CFG_RC="$(pick_first \
  "${SCRIPT_DIR}/etc/xdg/gefach/rc.xml" \
  "${SCRIPT_DIR}/docs/rc.xml")"
CFG_MENU="$(pick_first \
  "${SCRIPT_DIR}/etc/xdg/gefach/menu.xml" \
  "${SCRIPT_DIR}/docs/menu.xml")"
CFG_THEME="$(pick_first \
  "${SCRIPT_DIR}/etc/xdg/gefach/themerc-override" \
  "${SCRIPT_DIR}/docs/themerc")"

echo "Installing Gefach into PREFIX=${PREFIX}..."

install -Dm755 "${BIN_GEFACH}" "${PREFIX}/bin/gefach"
install -Dm755 "${BIN_GEFNAG}" "${PREFIX}/bin/gefnag"
install -Dm755 "${BIN_TERM}" "${PREFIX}/bin/gefach-sensible-terminal"
install -Dm755 "${BIN_AUTO_OUT}" "${PREFIX}/bin/gefach-config-wizard"
install -Dm755 "${BIN_UPDATE}" "${PREFIX}/bin/gefach-update-wizard"

install -Dm644 "${DATA_DESKTOP}" "${PREFIX}/share/wayland-sessions/gefach.desktop"
install -Dm644 "${DATA_PORTALS}" "${PREFIX}/share/xdg-desktop-portal/gefach-portals.conf"
install -Dm644 "${DATA_TARGET}" "${PREFIX}/lib/systemd/user/gefach-session.target"
install -Dm644 "${DATA_SVG}" "${PREFIX}/share/icons/hicolor/scalable/apps/gefach.svg"
install -Dm644 "${DATA_SVG_SYM}" "${PREFIX}/share/icons/hicolor/scalable/apps/gefach-symbolic.svg"
install -Dm644 "${DATA_LOGO}" "${PREFIX}/share/pixmaps/gefach-logo.png"

install -Dm644 "${CFG_RC}" "${PREFIX}/share/doc/gefach/examples/rc.xml"
install -Dm644 "${CFG_MENU}" "${PREFIX}/share/doc/gefach/examples/menu.xml"
install -Dm644 "${CFG_THEME}" "${PREFIX}/share/doc/gefach/examples/themerc"

# Install optional dockapp cdylib modules when present in the archive or target dir.
for dock_name in gfclock gfsystemtray gfinfo gfeyes gfscreensaver gfmix gflayout; do
  if DOCK_SO="$(pick_first \
    "${SCRIPT_DIR}/lib/gefach/dockapps/gefach-dockapp-${dock_name}.so" \
    "${SCRIPT_DIR}/target/release/libgefach_dockapp_${dock_name}.so" \
    "${SCRIPT_DIR}/target/x86_64-unknown-linux-gnu/release/libgefach_dockapp_${dock_name}.so" \
    "${SCRIPT_DIR}/target/x86_64-unknown-linux-musl/release/libgefach_dockapp_${dock_name}.so" \
    "${SCRIPT_DIR}/target/aarch64-unknown-linux-gnu/release/libgefach_dockapp_${dock_name}.so" \
    "${SCRIPT_DIR}/target/aarch64-unknown-linux-musl/release/libgefach_dockapp_${dock_name}.so" 2>/dev/null)"; then
    install -Dm644 "${DOCK_SO}" "${PREFIX}/lib/gefach/dockapps/gefach-dockapp-${dock_name}.so"
  fi
done

# Ensure Display Managers (sddm, gdm, greetd, ly) discover Gefach automatically on system installs.
if [[ "${USER_ONLY}" -eq 0 && -z "${EXPLICIT_PREFIX}" && "${EUID}" -eq 0 ]]; then
  if [[ "${PREFIX}/share/wayland-sessions/gefach.desktop" != "/usr/share/wayland-sessions/gefach.desktop" ]]; then
    install -Dm644 "${DATA_DESKTOP}" "/usr/share/wayland-sessions/gefach.desktop"
    echo "  Registered Wayland session: /usr/share/wayland-sessions/gefach.desktop"
  fi
fi

# Install system-wide fallback defaults unless --user-only is specified.
if [[ "${USER_ONLY}" -eq 0 ]]; then
  SYS_CFG_DIR="${SYSCONFDIR}/xdg/gefach"
  install -d -m755 "${SYS_CFG_DIR}"
  for pair in "rc.xml:${CFG_RC}" "menu.xml:${CFG_MENU}" "themerc-override:${CFG_THEME}"; do
    name="${pair%%:*}"
    src="${pair#*:}"
    if [[ ! -f "${SYS_CFG_DIR}/${name}" || "${FORCE_CONFIG}" -eq 1 ]]; then
      install -Dm644 "${src}" "${SYS_CFG_DIR}/${name}"
      echo "  Installed system default: ${SYS_CFG_DIR}/${name}"
    fi
  done
fi

# Resolve invoking user's config directory.
if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
  USER_CFG_DIR="${TARGET_HOME}/.config/gefach"
else
  USER_CFG_DIR="${XDG_CONFIG_HOME:-${TARGET_HOME}/.config}/gefach"
fi

# Check BEFORE copying defaults whether user already has any Gefach config (upgrade detection).
HAD_EXISTING_CONFIG=0
if [[ -f "${USER_CFG_DIR}/rc.xml" || -f "${USER_CFG_DIR}/menu.xml" || -f "${USER_CFG_DIR}/themerc-override" ]]; then
  HAD_EXISTING_CONFIG=1
fi

if [[ "${HAD_EXISTING_CONFIG}" -eq 1 && "${FORCE_CONFIG}" -eq 0 ]]; then
  echo "Existing user config detected in ${USER_CFG_DIR} — skipping config auto-generation (upgrade mode)."
  echo "Use --force-config if you want to overwrite defaults and re-run the setup wizard."
else
  install -d -m755 "${USER_CFG_DIR}"
  for pair in "rc.xml:${CFG_RC}" "menu.xml:${CFG_MENU}" "themerc-override:${CFG_THEME}"; do
    name="${pair%%:*}"
    src="${pair#*:}"
    dest="${USER_CFG_DIR}/${name}"
    if [[ ! -f "${dest}" || "${FORCE_CONFIG}" -eq 1 ]]; then
      install -Dm644 "${src}" "${dest}"
      echo "  Installed user default: ${dest}"
    fi
  done

  if [[ "${EUID}" -eq 0 && -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
    chown -R "${TARGET_USER}:${TARGET_GROUP}" "${USER_CFG_DIR}"
  fi

  # Interactive first-time setup wizard: primary monitor + keyboard layouts + switch shortcut.
  if [[ "${NO_AUTO_OUTPUTS}" -eq 0 ]]; then
    AUTO_ARGS=(--allow-drm-fallback --write-config "${USER_CFG_DIR}/rc.xml")
    if [[ "${EUID}" -eq 0 && -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
      if command -v sudo >/dev/null 2>&1; then
        sudo -u "${TARGET_USER}" --preserve-env=WAYLAND_DISPLAY,XDG_RUNTIME_DIR \
          "${PREFIX}/bin/gefach-config-wizard" "${AUTO_ARGS[@]}" || true
      else
        "${PREFIX}/bin/gefach-config-wizard" "${AUTO_ARGS[@]}" || true
        chown "${TARGET_USER}:${TARGET_GROUP}" "${USER_CFG_DIR}/rc.xml"
      fi
    else
      "${PREFIX}/bin/gefach-config-wizard" "${AUTO_ARGS[@]}" || true
    fi
  fi
fi

echo "Gefach installation complete!"
echo "Default config: ${USER_CFG_DIR}/rc.xml"
echo "Run 'gefach --backend drm' from a TTY or select 'Gefach' in your display manager."
