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
"""Assemble a Debian/Armbian binary .deb package for Gefach from compiled binaries."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402


def copy_file(src: Path, dst: Path, mode: int) -> None:
    if not src.is_file():
        raise FileNotFoundError(f"missing required file: {src}")
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
    os.chmod(dst, mode)


def write_gz(data: bytes, dst: Path, mode: int = 0o644) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(gzip.compress(data, mtime=0))
    os.chmod(dst, mode)


def compute_installed_size_kb(root: Path) -> int:
    total = 0
    for dirpath, _, filenames in os.walk(root):
        dp = Path(dirpath)
        if dp == root / "DEBIAN" or (root / "DEBIAN") in dp.parents:
            continue
        for name in filenames:
            p = dp / name
            if p.is_file() and not p.is_symlink():
                total += (p.stat().st_size + 1023) // 1024
    return max(total, 1)


def compute_md5sums(root: Path) -> str:
    lines: list[str] = []
    files: list[Path] = []
    for dirpath, _, filenames in os.walk(root):
        dp = Path(dirpath)
        if dp == root / "DEBIAN" or (root / "DEBIAN") in dp.parents:
            continue
        for name in filenames:
            p = dp / name
            if p.is_file() and not p.is_symlink():
                files.append(p)
    for p in sorted(files, key=lambda item: item.relative_to(root).as_posix()):
        rel = p.relative_to(root).as_posix()
        digest = hashlib.md5(p.read_bytes()).hexdigest()
        lines.append(f"{digest}  {rel}")
    return "\n".join(lines) + "\n"


def compute_shlib_depends(arch: str, binaries: list[Path]) -> str:
    with tempfile.TemporaryDirectory(prefix="gefach-shlibdeps-") as tmp:
        deb_dir = Path(tmp) / "debian"
        deb_dir.mkdir(parents=True)
        (deb_dir / "control").write_text(
            f"Source: {common.PKG_NAME}\n\n"
            f"Package: {common.PKG_NAME}\n"
            f"Architecture: {arch}\n",
            encoding="utf-8",
        )
        cmd = ["dpkg-shlibdeps", "-O", *[str(b) for b in binaries]]
        proc = subprocess.run(cmd, cwd=tmp, check=True, text=True, capture_output=True)
        for line in proc.stdout.splitlines():
            if line.startswith("shlibs:Depends="):
                deps = line.split("=", 1)[1].strip()
                if deps:
                    return deps
        raise RuntimeError(f"dpkg-shlibdeps returned empty shlibs:Depends: {proc.stdout!r}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Build a binary .deb package for Gefach")
    parser.add_argument("--repo-root", required=True, type=Path)
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--revision", default="1")
    parser.add_argument("--arch", choices=["amd64", "arm64"], default=None)
    parser.add_argument("--filename", default=None)
    parser.add_argument("--suite", default="bookworm")
    parser.add_argument("--maintainer-name", default=common.DEFAULT_MAINTAINER_NAME)
    parser.add_argument("--maintainer-email", default=common.DEFAULT_MAINTAINER_EMAIL)
    args = parser.parse_args()

    repo_root = args.repo_root.resolve()
    bin_dir = args.bin_dir.resolve()
    out_dir = args.out_dir.resolve()
    man_dir = Path(__file__).resolve().parent / "man"
    deb_version = common.to_debian_version(args.version)

    arch = args.arch
    if arch is None:
        arch = subprocess.check_output(["dpkg", "--print-architecture"], text=True).strip()

    full_version = f"{deb_version}-{args.revision}"
    deb_name = args.filename or f"{common.PKG_NAME}_{full_version}_{arch}.deb"
    out_dir.mkdir(parents=True, exist_ok=True)
    out_deb = out_dir / deb_name

    with tempfile.TemporaryDirectory(prefix="gefach-deb-stage-") as tmp:
        stage = Path(tmp) / "pkg"
        stage.mkdir(mode=0o755)

        # Binaries (omit Arch-only gefach-update-wizard)
        bin_gefach = stage / "usr/bin/gefach"
        bin_gefnag = stage / "usr/bin/gefnag"
        copy_file(bin_dir / "gefach", bin_gefach, 0o755)
        copy_file(bin_dir / "gefnag", bin_gefnag, 0o755)
        copy_file(
            repo_root / "clients/gefach-sensible-terminal",
            stage / "usr/bin/gefach-sensible-terminal",
            0o755,
        )
        copy_file(
            repo_root / "clients/gefach-config-wizard",
            stage / "usr/bin/gefach-config-wizard",
            0o755,
        )

        # Default configuration (conffiles)
        copy_file(repo_root / "docs/rc.xml", stage / "etc/xdg/gefach/rc.xml", 0o644)
        copy_file(repo_root / "docs/menu.xml", stage / "etc/xdg/gefach/menu.xml", 0o644)
        copy_file(repo_root / "docs/themerc", stage / "etc/xdg/gefach/themerc-override", 0o644)

        # Desktop integration & assets
        copy_file(
            repo_root / "data/gefach.desktop",
            stage / "usr/share/wayland-sessions/gefach.desktop",
            0o644,
        )
        copy_file(
            repo_root / "data/gefach-portals.conf",
            stage / "usr/share/xdg-desktop-portal/gefach-portals.conf",
            0o644,
        )
        copy_file(
            repo_root / "data/gefach-session.target",
            stage / "usr/lib/systemd/user/gefach-session.target",
            0o644,
        )
        copy_file(
            repo_root / "data/gefach.svg",
            stage / "usr/share/icons/hicolor/scalable/apps/gefach.svg",
            0o644,
        )
        copy_file(
            repo_root / "data/gefach-symbolic.svg",
            stage / "usr/share/icons/hicolor/scalable/apps/gefach-symbolic.svg",
            0o644,
        )
        copy_file(
            repo_root / "data/gefach-logo.png",
            stage / "usr/share/pixmaps/gefach-logo.png",
            0o644,
        )

        # Documentation & examples
        doc_dir = stage / "usr/share/doc/gefach"
        for doc in ("README.md", "README.ru.md", "README.de.md"):
            copy_file(repo_root / doc, doc_dir / doc, 0o644)
        for ex in ("rc.xml", "menu.xml", "themerc"):
            copy_file(repo_root / "docs" / ex, doc_dir / "examples" / ex, 0o644)

        copyright_text = common.render_copyright(args.maintainer_name, args.maintainer_email)
        (doc_dir / "copyright").write_text(copyright_text, encoding="utf-8")
        os.chmod(doc_dir / "copyright", 0o644)

        changelog_text = common.render_changelog(
            deb_version=deb_version,
            revision=args.revision,
            suite=args.suite,
            maintainer_name=args.maintainer_name,
            maintainer_email=args.maintainer_email,
        )
        write_gz(changelog_text.encode("utf-8"), doc_dir / "changelog.Debian.gz", 0o644)

        # Manpages
        for page in (
            "gefach.1",
            "gefnag.1",
            "gefach-sensible-terminal.1",
            "gefach-config-wizard.1",
        ):
            src_page = man_dir / page
            write_gz(src_page.read_bytes(), stage / "usr/share/man/man1" / f"{page}.gz", 0o644)

        # Optional dockapp cdylib modules built in the workspace
        shlib_targets: list[Path] = [bin_gefach, bin_gefnag]
        for dock_name in (
            "gfclock",
            "gfsystemtray",
            "gfinfo",
            "gfeyes",
            "gfscreensaver",
            "gfmix",
            "gflayout",
        ):
            src_so = bin_dir / f"libgefach_dockapp_{dock_name}.so"
            if src_so.is_file():
                dst_so = stage / "usr/lib/gefach/dockapps" / f"gefach-dockapp-{dock_name}.so"
                copy_file(src_so, dst_so, 0o644)
                shlib_targets.append(dst_so)

        # Runtime shared library dependencies
        depends = compute_shlib_depends(arch, shlib_targets)
        installed_size = compute_installed_size_kb(stage)

        # DEBIAN control metadata
        debian_dir = stage / "DEBIAN"
        debian_dir.mkdir(mode=0o755)
        control_text = (
            f"Package: {common.PKG_NAME}\n"
            f"Version: {full_version}\n"
            "Section: x11\n"
            "Priority: optional\n"
            f"Architecture: {arch}\n"
            f"Maintainer: {args.maintainer_name} <{args.maintainer_email}>\n"
            f"Installed-Size: {installed_size}\n"
            f"Depends: {depends}\n"
            "Recommends: xdg-desktop-portal-wlr, fonts-dejavu-core | fonts-freefont-ttf\n"
            "Suggests: python3, wlr-randr, waybar, socat, xwayland\n"
            f"Homepage: {common.HOMEPAGE}\n"
            f"Description: {common.SHORT_DESC}\n"
            f"{common.LONG_DESC}\n"
        )
        (debian_dir / "control").write_text(control_text, encoding="utf-8")
        os.chmod(debian_dir / "control", 0o644)

        conffiles_text = (
            "/etc/xdg/gefach/rc.xml\n"
            "/etc/xdg/gefach/menu.xml\n"
            "/etc/xdg/gefach/themerc-override\n"
        )
        (debian_dir / "conffiles").write_text(conffiles_text, encoding="utf-8")
        os.chmod(debian_dir / "conffiles", 0o644)

        (debian_dir / "md5sums").write_text(compute_md5sums(stage), encoding="utf-8")
        os.chmod(debian_dir / "md5sums", 0o644)

        # Normalize directory permissions to 0755
        for dirpath, dirnames, _ in os.walk(stage):
            os.chmod(dirpath, 0o755)
            for d in dirnames:
                os.chmod(Path(dirpath) / d, 0o755)

        subprocess.run(
            ["dpkg-deb", "--root-owner-group", "--build", str(stage), str(out_deb)],
            check=True,
        )

    sha256 = hashlib.sha256(out_deb.read_bytes()).hexdigest()
    sha_path = out_dir / f"{deb_name}.sha256"
    sha_path.write_text(f"{sha256}  {deb_name}\n", encoding="utf-8")
    print(f"Built {out_deb} ({out_deb.stat().st_size} bytes)")
    print(f"Depends: {depends}")
    print(f"SHA256: {sha256} ({sha_path})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
