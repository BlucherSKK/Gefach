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

PKGDESC = "Lightweight pure-Rust Wayland stacking compositor (custom DRM/GBM/EGL/GLES2 stack, zero libxkbcommon)"
PKGDESC_BIN = f"{PKGDESC} (prebuilt binary)"
URL = "https://github.com/BlucherSKK/Gefach"
LICENSE = "GPL-3.0-only"
ARCH = ["x86_64"]
DEPENDS = [
    "glibc",
    "libglvnd",
    "libinput",
    "mesa",
    "seatd",
    "systemd-libs",
]
BACKUP = [
    "etc/xdg/gefach/rc.xml",
    "etc/xdg/gefach/menu.xml",
    "etc/xdg/gefach/themerc-override",
]
MAKEDEPENDS = [
    "rust",
]
OPTDEPENDS = [
    "python: for gefach-config-wizard and gefach-update-wizard",
    "wlr-randr: live monitor probing and applying in gefach-config-wizard",
    "ttf-font: antialiased system font for window titles, menus, and OSD (falls back to built-in bitmap font)",
    "waybar: status bar with keyboard layout widget",
    "socat: stream $GEFACH_LAYOUT_SOCKET to waybar",
    "xdg-desktop-portal-wlr: screen sharing and desktop portals",
    "xorg-xwayland: X11 application support",
    "gefach-dockapp-gfclock: Window Maker-style clock dockapp module",
    "gefach-dockapp-gfsystemtray: Window Maker-style system tray dockapp module",
    "gefach-dockapp-gfinfo: Window Maker-style network info dockapp module",
    "gefach-dockapp-gfeyes: Window Maker-style cursor-tracking eyes dockapp module",
    "gefach-dockapp-gfscreensaver: Window Maker-style mini screensaver dockapp module",
    "gefach-dockapp-gfmix: Window Maker-style audio mixer dockapp module",
    "gefach-dockapp-gflayout: Window Maker-style keyboard layout dockapp module",
]
OPTIONS = ["!lto"]
OPTIONS_BIN = ["!strip"]
CONFLICTS_BIN = ["gefach"]


def provides_bin(pkgver: str) -> list[str]:
    # Unversioned `provides=('gefach')` does not satisfy `depends=('gefach=1.2.3')`.
    # Paru then builds the source package `gefach`, which conflicts with gefach-bin.
    return [f"gefach={pkgver}"]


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
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}}

build() {{
  cd "Gefach-${{_tag#v}}"
  export CARGO_TARGET_DIR=target
  export GEFACH_VERSION="${{pkgver}}"
  cargo build --frozen --release --bins
}}

check() {{
  cd "Gefach-${{_tag#v}}"
  export CARGO_TARGET_DIR=target
  cargo test --frozen
}}

package() {{
  cd "Gefach-${{_tag#v}}"
  install -Dm755 "target/release/gefach" "${{pkgdir}}/usr/bin/gefach"
  install -Dm755 "target/release/gefnag" "${{pkgdir}}/usr/bin/gefnag"
  install -Dm755 "clients/gefach-sensible-terminal" "${{pkgdir}}/usr/bin/gefach-sensible-terminal"
  install -Dm755 "clients/gefach-config-wizard" "${{pkgdir}}/usr/bin/gefach-config-wizard"
  install -Dm755 "clients/gefach-update-wizard" "${{pkgdir}}/usr/bin/gefach-update-wizard"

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


def render_bin_pkgbuild(pkgname: str, tag: str, pkgver: str, pkgrel: int, sha256: str) -> str:
    return f"""# Maintainer: BlucherSKK <rus.bondarenko2007@gmail.com>

pkgname={pkgname}
pkgver={pkgver}
pkgrel={pkgrel}
_tag={tag}
pkgdesc='{PKGDESC_BIN}'
arch={format_bash_array(ARCH)}
url='{URL}'
license=('{LICENSE}')
depends={format_bash_array(DEPENDS)}
optdepends=(
""" + "".join(f"  '{opt}'\n" for opt in OPTDEPENDS) + f""")
provides={format_bash_array(provides_bin(pkgver))}
conflicts={format_bash_array(CONFLICTS_BIN)}
options={format_bash_array(OPTIONS_BIN)}
backup={format_bash_array(BACKUP)}
source=("gefach-${{_tag}}-linux-x86_64.tar.gz::{URL}/releases/download/${{_tag}}/gefach-${{_tag}}-linux-x86_64.tar.gz")
sha256sums=('{sha256}')

package() {{
  cd "gefach-${{_tag}}-linux-x86_64"
  install -Dm755 "bin/gefach" "${{pkgdir}}/usr/bin/gefach"
  install -Dm755 "bin/gefnag" "${{pkgdir}}/usr/bin/gefnag"
  install -Dm755 "bin/gefach-sensible-terminal" "${{pkgdir}}/usr/bin/gefach-sensible-terminal"
  install -Dm755 "bin/gefach-config-wizard" "${{pkgdir}}/usr/bin/gefach-config-wizard"
  install -Dm755 "bin/gefach-update-wizard" "${{pkgdir}}/usr/bin/gefach-update-wizard"

  install -Dm644 "etc/xdg/gefach/rc.xml" "${{pkgdir}}/etc/xdg/gefach/rc.xml"
  install -Dm644 "etc/xdg/gefach/menu.xml" "${{pkgdir}}/etc/xdg/gefach/menu.xml"
  install -Dm644 "etc/xdg/gefach/themerc-override" "${{pkgdir}}/etc/xdg/gefach/themerc-override"

  install -Dm644 "share/wayland-sessions/gefach.desktop" "${{pkgdir}}/usr/share/wayland-sessions/gefach.desktop"
  install -Dm644 "share/xdg-desktop-portal/gefach-portals.conf" "${{pkgdir}}/usr/share/xdg-desktop-portal/gefach-portals.conf"
  install -Dm644 "lib/systemd/user/gefach-session.target" "${{pkgdir}}/usr/lib/systemd/user/gefach-session.target"
  install -Dm644 "share/icons/hicolor/scalable/apps/gefach.svg" "${{pkgdir}}/usr/share/icons/hicolor/scalable/apps/gefach.svg"
  install -Dm644 "share/icons/hicolor/scalable/apps/gefach-symbolic.svg" "${{pkgdir}}/usr/share/icons/hicolor/scalable/apps/gefach-symbolic.svg"
  install -Dm644 "share/pixmaps/gefach-logo.png" "${{pkgdir}}/usr/share/pixmaps/gefach-logo.png"

  install -Dm644 "docs/rc.xml" "${{pkgdir}}/usr/share/doc/gefach/examples/rc.xml"
  install -Dm644 "docs/menu.xml" "${{pkgdir}}/usr/share/doc/gefach/examples/menu.xml"
  install -Dm644 "docs/themerc" "${{pkgdir}}/usr/share/doc/gefach/examples/themerc"

  install -Dm644 "README.md" "${{pkgdir}}/usr/share/doc/gefach/README.md"
  install -Dm644 "README.ru.md" "${{pkgdir}}/usr/share/doc/gefach/README.ru.md"
  install -Dm644 "README.de.md" "${{pkgdir}}/usr/share/doc/gefach/README.de.md"
  install -Dm644 "LICENSE" "${{pkgdir}}/usr/share/licenses/${{pkgname}}/LICENSE"
}}
"""


def render_srcinfo(
    pkgname: str,
    tag: str,
    pkgver: str,
    pkgrel: int,
    sha256: str,
    variant: str = "source",
) -> str:
    is_bin = variant == "bin"
    lines = [
        f"pkgbase = {pkgname}",
        f"\tpkgdesc = {PKGDESC_BIN if is_bin else PKGDESC}",
        f"\tpkgver = {pkgver}",
        f"\tpkgrel = {pkgrel}",
        f"\turl = {URL}",
    ]
    for a in ARCH:
        lines.append(f"\tarch = {a}")
    lines.append(f"\tlicense = {LICENSE}")
    if not is_bin:
        for md in MAKEDEPENDS:
            lines.append(f"\tmakedepends = {md}")
    for d in DEPENDS:
        lines.append(f"\tdepends = {d}")
    for opt in OPTDEPENDS:
        lines.append(f"\toptdepends = {opt}")
    if is_bin:
        for p in provides_bin(pkgver):
            lines.append(f"\tprovides = {p}")
        for c in CONFLICTS_BIN:
            lines.append(f"\tconflicts = {c}")
    for o in (OPTIONS_BIN if is_bin else OPTIONS):
        lines.append(f"\toptions = {o}")
    for b in BACKUP:
        lines.append(f"\tbackup = {b}")
    if is_bin:
        lines.append(
            f"\tsource = gefach-{tag}-linux-x86_64.tar.gz::{URL}/releases/download/{tag}/gefach-{tag}-linux-x86_64.tar.gz"
        )
    else:
        lines.append(
            f"\tsource = {pkgname}-{tag}.tar.gz::{URL}/archive/refs/tags/{tag}.tar.gz"
        )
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
    parser.add_argument("--variant", choices=["source", "bin"], default=None)
    args = parser.parse_args()

    variant = args.variant or ("bin" if args.pkgname.endswith("-bin") else "source")

    os.makedirs(args.out_dir, exist_ok=True)
    pkgbuild_path = os.path.join(args.out_dir, "PKGBUILD")
    srcinfo_path = os.path.join(args.out_dir, ".SRCINFO")

    pkgbuild_text = (
        render_bin_pkgbuild(args.pkgname, args.tag, args.pkgver, args.pkgrel, args.sha256)
        if variant == "bin"
        else render_pkgbuild(args.pkgname, args.tag, args.pkgver, args.pkgrel, args.sha256)
    )
    with open(pkgbuild_path, "w", encoding="utf-8") as f:
        f.write(pkgbuild_text)
    with open(srcinfo_path, "w", encoding="utf-8") as f:
        f.write(
            render_srcinfo(
                args.pkgname, args.tag, args.pkgver, args.pkgrel, args.sha256, variant=variant
            )
        )

    print(
        f"Generated {pkgbuild_path} and {srcinfo_path} for {args.pkgname} ({variant}) {args.pkgver}-{args.pkgrel}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
