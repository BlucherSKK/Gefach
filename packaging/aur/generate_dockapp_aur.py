#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
"""Generate Arch Linux AUR PKGBUILD and .SRCINFO files for Gefach dockapp modules."""

import argparse
import os

URL = "https://github.com/BlucherSKK/Gefach"
LICENSE = "GPL-3.0-only"
ARCH = ["x86_64"]

DOCKAPPS = {
    "gfclock": "Window Maker-style clock and calendar dockapp for Gefach",
    "gfsystemtray": "Window Maker-style system tray dockapp (wrapping hex-offset gradient) for Gefach",
    "gfinfo": "Window Maker-style network interface monitor dockapp for Gefach",
    "gfeyes": "Window Maker-style cursor-tracking eyes dockapp for Gefach",
    "gfscreensaver": "Window Maker-style runtime-rendered mini screensaver dockapp (gears, donut, snow) for Gefach",
    "gfmix": "Window Maker-style rotary volume mixer and LED meter dockapp for Gefach",
}


def render_pkgbuild(name: str, desc: str, tag: str, pkgver: str, pkgrel: int, sha256: str) -> str:
    pkgname = f"gefach-dockapp-{name}"
    crate = f"gefach-dockapp-{name}"
    so_src = f"libgefach_dockapp_{name}.so"
    so_dst = f"gefach-dockapp-{name}.so"
    return f"""# Maintainer: BlucherSKK <rus.bondarenko2007@gmail.com>

pkgname={pkgname}
pkgver={pkgver}
pkgrel={pkgrel}
_tag={tag}
pkgdesc='{desc}'
arch=('x86_64')
url='{URL}'
license=('{LICENSE}')
depends=("gefach=${{pkgver}}")
makedepends=('rust')
options=('!lto')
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
  cargo build --frozen --release -p {crate}
}}

package() {{
  cd "Gefach-${{_tag#v}}"
  install -Dm644 "target/release/{so_src}" "${{pkgdir}}/usr/lib/gefach/dockapps/{so_dst}"
  install -Dm644 "LICENSE" "${{pkgdir}}/usr/share/licenses/${{pkgname}}/LICENSE"
}}
"""


def render_srcinfo(name: str, desc: str, tag: str, pkgver: str, pkgrel: int, sha256: str) -> str:
    pkgname = f"gefach-dockapp-{name}"
    lines = [
        f"pkgbase = {pkgname}",
        f"\tpkgdesc = {desc}",
        f"\tpkgver = {pkgver}",
        f"\tpkgrel = {pkgrel}",
        f"\turl = {URL}",
    ]
    for a in ARCH:
        lines.append(f"\tarch = {a}")
    lines.extend(
        [
            f"\tlicense = {LICENSE}",
            "\tmakedepends = rust",
            f"\tdepends = gefach={pkgver}",
            "\toptions = !lto",
            f"\tsource = {pkgname}-{tag}.tar.gz::{URL}/archive/refs/tags/{tag}.tar.gz",
            f"\tsha256sums = {sha256}",
            "",
            f"pkgname = {pkgname}",
        ]
    )
    return "\n".join(lines) + "\n"


def emit_one(out_dir: str, name: str, tag: str, pkgver: str, pkgrel: int, sha256: str) -> None:
    desc = DOCKAPPS[name]
    os.makedirs(out_dir, exist_ok=True)
    pkgbuild_path = os.path.join(out_dir, "PKGBUILD")
    srcinfo_path = os.path.join(out_dir, ".SRCINFO")
    with open(pkgbuild_path, "w", encoding="utf-8") as f:
        f.write(render_pkgbuild(name, desc, tag, pkgver, pkgrel, sha256))
    with open(srcinfo_path, "w", encoding="utf-8") as f:
        f.write(render_srcinfo(name, desc, tag, pkgver, pkgrel, sha256))
    print(f"Generated {pkgbuild_path} and {srcinfo_path} for gefach-dockapp-{name} {pkgver}-{pkgrel}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate AUR PKGBUILD/.SRCINFO for Gefach dockapps")
    parser.add_argument("--out-dir", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--pkgver", required=True)
    parser.add_argument("--pkgrel", required=True, type=int)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--name", choices=sorted(DOCKAPPS.keys()), default=None)
    parser.add_argument("--all", action="store_true")
    args = parser.parse_args()

    if args.all:
        for name in sorted(DOCKAPPS.keys()):
            emit_one(
                os.path.join(args.out_dir, f"gefach-dockapp-{name}"),
                name,
                args.tag,
                args.pkgver,
                args.pkgrel,
                args.sha256,
            )
    elif args.name:
        emit_one(args.out_dir, args.name, args.tag, args.pkgver, args.pkgrel, args.sha256)
    else:
        parser.error("specify either --name <dockapp> or --all")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
