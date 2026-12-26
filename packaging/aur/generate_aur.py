#!/usr/bin/env python3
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
"""Generate Arch Linux AUR PKGBUILD and .SRCINFO files for Gefach."""

import argparse
import os

PKGDESC = "Lightweight pure-Rust Wayland stacking compositor (custom DRM/GBM/EGL/GLES2 stack, zero Smithay/libxkbcommon)"
URL = "https://github.com/BlucherSKK/Gefach"
LICENSE = "GPL-3.0-only"
ARCH = ["x86_64"]
DEPENDS = [
    "glibc",
    "gcc-libs",
    "libdrm",
    "libinput",
    "mesa",
    "python",
    "seatd",
    "systemd-libs",
    "wayland",
    "wlr-randr",
]
BACKUP = [
    "etc/xdg/gefach/rc.xml",
    "etc/xdg/gefach/menu.xml",
    "etc/xdg/gefach/themerc-override",
]
MAKEDEPENDS = [
    "cargo",
    "clang",
    "pkgconf",
    "rust",
]
OPTDEPENDS = [
    "waybar: status bar with keyboard layout widget",
    "socat: stream $GEFACH_LAYOUT_SOCKET to waybar",
    "xdg-desktop-portal-wlr: screen sharing and desktop portals",
    "foot: lightweight Wayland terminal",
]
OPTIONS = ["!lto"]


def format_bash_array(items):
    return "(" + " ".join(f"'{item}'" for item in items) + ")"


def render_pkgbuild(pkgname: str, tag: str, pkgver: str, pkgrel: int, sha256: str) -> str:
    return f"""# Maintainer: BlucherSKK <rus.bondarenko2007@gmail.com>

pkgname={pkgname}
pkgver={pkgver}
pkgrel={pkgrel}
_tag={tag}
pkgdesc='{PKGDESC}'
arch={format_bash_array(ARCH)}
url='{URL}'
license=('{LICENSE}')
depends={format_bash_array(DEPENDS)}
makedepends={format_bash_array(MAKEDEPENDS)}
optdepends=(
""" + "".join(f"  '{opt}'\n" for opt in OPTDEPENDS) + f""")
options={format_bash_array(OPTIONS)}
backup={format_bash_array(BACKUP)}
source=("${{pkgname}}-${{_tag}}.tar.gz::{URL}/archive/refs/tags/${{_tag}}.tar.gz")
sha256sums=('{sha256}')

prepare() {{
  cd "Gefach-${{_tag#v}}"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}}

build() {{
  cd "Gefach-${{_tag#v}}"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  export GEFACH_VERSION="${{pkgver}}"
  cargo build --frozen --release --bins
}}

check() {{
  cd "Gefach-${{_tag#v}}"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  cargo test --frozen
}}

package() {{
  cd "Gefach-${{_tag#v}}"
  install -Dm755 "target/release/gefach" "${{pkgdir}}/usr/bin/gefach"
  install -Dm755 "target/release/gefnag" "${{pkgdir}}/usr/bin/gefnag"
  install -Dm755 "clients/gefach-sensible-terminal" "${{pkgdir}}/usr/bin/gefach-sensible-terminal"
  install -Dm755 "clients/gefach-auto-outputs" "${{pkgdir}}/usr/bin/gefach-auto-outputs"

  install -Dm644 "docs/rc.xml" "${{pkgdir}}/etc/xdg/gefach/rc.xml"
  install -Dm644 "docs/menu.xml" "${{pkgdir}}/etc/xdg/gefach/menu.xml"
  install -Dm644 "docs/themerc" "${{pkgdir}}/etc/xdg/gefach/themerc-override"

  install -Dm644 "data/gefach.desktop" "${{pkgdir}}/usr/share/wayland-sessions/gefach.desktop"
  install -Dm644 "data/gefach-portals.conf" "${{pkgdir}}/usr/share/xdg-desktop-portal/gefach-portals.conf"
  install -Dm644 "data/gefach-session.target" "${{pkgdir}}/usr/lib/systemd/user/gefach-session.target"
  install -Dm644 "data/gefach.svg" "${{pkgdir}}/usr/share/icons/hicolor/scalable/apps/gefach.svg"
  install -Dm644 "data/gefach-symbolic.svg" "${{pkgdir}}/usr/share/icons/hicolor/scalable/apps/gefach-symbolic.svg"
  install -Dm644 "data/gefach-logo.png" "${{pkgdir}}/usr/share/pixmaps/gefach-logo.png"

  install -Dm644 "docs/rc.xml" "${{pkgdir}}/usr/share/doc/gefach/examples/rc.xml"
  install -Dm644 "docs/menu.xml" "${{pkgdir}}/usr/share/doc/gefach/examples/menu.xml"
  install -Dm644 "docs/themerc" "${{pkgdir}}/usr/share/doc/gefach/examples/themerc"

  install -Dm644 "README.md" "${{pkgdir}}/usr/share/doc/gefach/README.md"
  install -Dm644 "README.ru.md" "${{pkgdir}}/usr/share/doc/gefach/README.ru.md"
  install -Dm644 "README.de.md" "${{pkgdir}}/usr/share/doc/gefach/README.de.md"
  install -Dm644 "LICENSE" "${{pkgdir}}/usr/share/licenses/${{pkgname}}/LICENSE"
}}
"""


def render_srcinfo(pkgname: str, tag: str, pkgver: str, pkgrel: int, sha256: str) -> str:
    lines = [
        f"pkgbase = {pkgname}",
        f"\tpkgdesc = {PKGDESC}",
        f"\tpkgver = {pkgver}",
        f"\tpkgrel = {pkgrel}",
        f"\turl = {URL}",
    ]
    for a in ARCH:
        lines.append(f"\tarch = {a}")
    lines.append(f"\tlicense = {LICENSE}")
    for md in MAKEDEPENDS:
        lines.append(f"\tmakedepends = {md}")
    for d in DEPENDS:
        lines.append(f"\tdepends = {d}")
    for opt in OPTDEPENDS:
        lines.append(f"\toptdepends = {opt}")
    for o in OPTIONS:
        lines.append(f"\toptions = {o}")
    for b in BACKUP:
        lines.append(f"\tbackup = {b}")
    lines.append(f"\tsource = {pkgname}-{tag}.tar.gz::{URL}/archive/refs/tags/{tag}.tar.gz")
    lines.append(f"\tsha256sums = {sha256}")
    lines.append("")
    lines.append(f"pkgname = {pkgname}")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate AUR PKGBUILD and .SRCINFO for Gefach")
    parser.add_argument("--out-dir", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--pkgver", required=True)
    parser.add_argument("--pkgrel", required=True, type=int)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--pkgname", default="gefach")
    args = parser.parse_args()

    os.makedirs(args.out_dir, exist_ok=True)
    pkgbuild_path = os.path.join(args.out_dir, "PKGBUILD")
    srcinfo_path = os.path.join(args.out_dir, ".SRCINFO")

    with open(pkgbuild_path, "w", encoding="utf-8") as f:
        f.write(render_pkgbuild(args.pkgname, args.tag, args.pkgver, args.pkgrel, args.sha256))
    with open(srcinfo_path, "w", encoding="utf-8") as f:
        f.write(render_srcinfo(args.pkgname, args.tag, args.pkgver, args.pkgrel, args.sha256))

    print(f"Generated {pkgbuild_path} and {srcinfo_path} for {args.pkgname} {args.pkgver}-{args.pkgrel}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
