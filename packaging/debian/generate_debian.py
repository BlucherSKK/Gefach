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
"""Generate a Debian Policy 3.0 (quilt) debian/ directory for Gefach."""

from __future__ import annotations

import argparse
import difflib
import os
import re
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402

SID_FALLBACK_VERSIONS: dict[str, str] = {
    "drm": "0.15",
    "glow": "0.18",
    "input": "0.10",
    "roxmltree": "0.20",
    "tiny-skia": "0.12",
    "png": "0.18",
    "resvg": "0.48",
    "x11rb": "0.13",
}

BUILD_DEPENDS = [
    "debhelper-compat (= 13)",
    "dh-cargo (>= 25)",
    "cargo:native",
    "rustc:native (>= 1.95)",
    "libstd-rust-dev",
    "pkgconf",
    "libudev-dev",
    "libinput-dev",
    "libseat-dev",
    "libgbm-dev",
    "libdrm-dev",
    "libwayland-dev",
    "libegl-dev",
    "libgles-dev",
    "librust-calloop+signals-dev",
    "librust-wayland-server-dev",
    "librust-wayland-client-dev",
    "librust-wayland-protocols+server-dev",
    "librust-wayland-protocols+client-dev",
    "librust-wayland-protocols+staging-dev",
    "librust-wayland-protocols+unstable-dev",
    "librust-wayland-protocols-wlr+server-dev",
    "librust-wayland-protocols-wlr+client-dev",
    "librust-wayland-protocols-misc+server-dev",
    "librust-wayland-protocols-misc+client-dev",
    "librust-drm-dev",
    "librust-drm-fourcc-dev",
    "librust-gbm+drm-support-dev",
    "librust-glow-dev",
    "librust-libseat-dev",
    "librust-udev-dev",
    "librust-input-dev",
    "librust-roxmltree-dev",
    "librust-tiny-skia-dev",
    "librust-png-dev",
    "librust-resvg-dev",
    "librust-ab-glyph-dev",
    "librust-xcursor-dev",
    "librust-tracing-dev",
    "librust-tracing-subscriber+std-dev",
    "librust-tracing-subscriber+fmt-dev",
    "librust-tracing-subscriber+ansi-dev",
    "librust-libc-dev",
    "librust-bitflags-dev",
    "librust-thiserror-dev",
    "librust-anyhow-dev",
    "librust-tempfile-dev",
    "librust-rustix+event-dev",
    "librust-rustix+fs-dev",
    "librust-rustix+mm-dev",
    "librust-rustix+process-dev",
    "librust-rustix+shm-dev",
    "librust-rustix+time-dev",
    "librust-x11rb+composite-dev",
    "librust-x11rb+xfixes-dev",
    "librust-xkeysym-dev",
    "librust-memmap2-dev",
    "librust-proptest-dev <!nocheck>",
]

WATCH_FILE = """\
version=4
opts=filenamemangle=s%(?:.*?)?v?(\\d[\\d.]*(?:[-+]?[A-Za-z0-9.]+)?)\\.tar\\.gz%gefach-$1.tar.gz% \\
  https://github.com/BlucherSKK/Gefach/tags .*/(?:archive/refs/tags/)?v?(\\d[\\d.]*(?:[-+]?[A-Za-z0-9.]+)?)\\.tar\\.gz
"""

UPSTREAM_METADATA = f"""\
Bug-Database: {common.ISSUES_URL}
Bug-Submit: {common.ISSUES_URL}/new
Repository: {common.REPO_GIT}
Repository-Browse: {common.HOMEPAGE}
"""

RULES_TEXT = """\
#!/usr/bin/make -f

export DPKG_EXPORT_BUILDFLAGS = 1
include /usr/share/dpkg/architecture.mk
include /usr/share/dpkg/buildflags.mk
include /usr/share/dpkg/pkg-info.mk
include /usr/share/rustc/architecture.mk

export CARGO_HOME = $(CURDIR)/debian/cargo_home
export DEB_HOST_RUST_TYPE
export DEB_HOST_GNU_TYPE
export DEB_CARGO_CRATE = gefach_$(DEB_VERSION_UPSTREAM)
export GEFACH_VERSION = $(DEB_VERSION_UPSTREAM)

%:
\tdh $@

override_dh_auto_configure:
\trm -f Cargo.lock
\t/usr/share/cargo/bin/cargo prepare-debian $(CURDIR)/debian/cargo_registry --link-from-system

override_dh_auto_build:
\t/usr/share/cargo/bin/cargo build --release --bins --no-default-features

override_dh_auto_test:
ifeq (,$(filter nocheck,$(DEB_BUILD_OPTIONS)))
\t/usr/share/cargo/bin/cargo test --no-default-features --lib --bins
endif

override_dh_auto_install:
\tinstall -Dm755 target/$(DEB_HOST_RUST_TYPE)/release/gefach debian/gefach/usr/bin/gefach
\tinstall -Dm755 target/$(DEB_HOST_RUST_TYPE)/release/gefnag debian/gefach/usr/bin/gefnag
\tinstall -Dm755 clients/gefach-sensible-terminal debian/gefach/usr/bin/gefach-sensible-terminal
\tinstall -Dm755 clients/gefach-config-wizard debian/gefach/usr/bin/gefach-config-wizard
\tinstall -Dm644 docs/rc.xml debian/gefach/etc/xdg/gefach/rc.xml
\tinstall -Dm644 docs/menu.xml debian/gefach/etc/xdg/gefach/menu.xml
\tinstall -Dm644 docs/themerc debian/gefach/etc/xdg/gefach/themerc-override
\tinstall -Dm644 data/gefach.desktop debian/gefach/usr/share/wayland-sessions/gefach.desktop
\tinstall -Dm644 data/gefach-portals.conf debian/gefach/usr/share/xdg-desktop-portal/gefach-portals.conf
\tinstall -Dm644 data/gefach-session.target debian/gefach/usr/lib/systemd/user/gefach-session.target
\tinstall -Dm644 data/gefach.svg debian/gefach/usr/share/icons/hicolor/scalable/apps/gefach.svg
\tinstall -Dm644 data/gefach-symbolic.svg debian/gefach/usr/share/icons/hicolor/scalable/apps/gefach-symbolic.svg
\tinstall -Dm644 data/gefach-logo.png debian/gefach/usr/share/pixmaps/gefach-logo.png
\t/usr/share/cargo/bin/dh-cargo-built-using gefach

override_dh_auto_clean:
\trm -rf target debian/cargo_home debian/cargo_registry
"""


def detect_registry_crate_version(registry: Path, crate: str) -> str | None:
    if not registry.is_dir():
        return None
    matches: list[tuple[tuple[int, ...], str]] = []
    prefix = f"{crate}-"
    for entry in registry.iterdir():
        name = entry.name
        if not name.startswith(prefix):
            continue
        ver_str = name[len(prefix) :]
        m = re.match(r"^(\d+)\.(\d+)(?:\.(\d+))?", ver_str)
        if not m:
            continue
        major, minor = int(m.group(1)), int(m.group(2))
        patch = int(m.group(3) or 0)
        key = (major, minor, patch)
        label = f"0.{minor}" if major == 0 else f"{major}"
        matches.append((key, label))
    if not matches:
        return None
    matches.sort(key=lambda item: item[0], reverse=True)
    return matches[0][1]


def version_ge(ver: str, target: tuple[int, int]) -> bool:
    m = re.match(r"^(\d+)\.(\d+)", ver.strip())
    if not m:
        return False
    return (int(m.group(1)), int(m.group(2))) >= target


def resolve_target_versions(cargo_registry: Path) -> dict[str, str]:
    target_versions: dict[str, str] = {}
    for crate, fallback in SID_FALLBACK_VERSIONS.items():
        target_versions[crate] = detect_registry_crate_version(cargo_registry, crate) or fallback
    return target_versions


def build_cargo_deps_patch(
    cargo_toml_path: Path,
    target_versions: dict[str, str],
    maintainer_name: str,
    maintainer_email: str,
) -> str:
    original = cargo_toml_path.read_text(encoding="utf-8")
    updated_lines: list[str] = []

    for line in original.splitlines():
        if re.match(r"^(winit-backend|winit|raw-window-handle)\s*=", line):
            continue
        new_line = line
        for crate, ver in target_versions.items():
            # Simple form: crate = "x.y"
            m_simple = re.match(rf'^({re.escape(crate)}\s*=\s*")([^"]+)(".*)$', new_line)
            if m_simple:
                new_line = f"{m_simple.group(1)}{ver}{m_simple.group(3)}"
                break
            # Table form: crate = { version = "x.y", ... }
            m_tbl = re.match(
                rf'^({re.escape(crate)}\s*=\s*\{{[^}}]*\bversion\s*=\s*")([^"]+)(".*)$',
                new_line,
            )
            if m_tbl:
                new_line = f"{m_tbl.group(1)}{ver}{m_tbl.group(3)}"
                break
        updated_lines.append(new_line)

    updated = "\n".join(updated_lines) + "\n"
    if updated == original:
        return ""

    diff_lines = list(
        difflib.unified_diff(
            original.splitlines(keepends=True),
            updated.splitlines(keepends=True),
            fromfile="a/Cargo.toml",
            tofile="b/Cargo.toml",
        )
    )
    today = datetime.now(timezone.utc).strftime("%Y-%m-%d")
    header = (
        "Description: Align Cargo.toml dependencies with Debian unstable registry\n"
        " Drop optional winit-backend feature dependencies not needed for the DRM\n"
        " package build and relax crate versions to match Debian librust-*-dev.\n"
        f"Author: {maintainer_name} <{maintainer_email}>\n"
        "Forwarded: not-needed\n"
        f"Last-Update: {today}\n"
        "---\n"
    )
    return header + "".join(diff_lines)


def build_sid_api_compat_patch(
    src_dir: Path,
    target_versions: dict[str, str],
    maintainer_name: str,
    maintainer_email: str,
) -> str:
    replacements: list[tuple[str, str, str]] = []
    if version_ge(target_versions.get("input", "0.0"), (0, 10)):
        replacements.append(
            (
                "src/backend/udev.rs",
                "                dev.name(),\n",
                "                &dev.name(),\n",
            )
        )
    if version_ge(target_versions.get("png", "0.0"), (0, 18)):
        replacements.append(
            (
                "src/icons/mod.rs",
                "    let buf_len = reader.output_buffer_size();\n",
                "    let buf_len = reader.output_buffer_size()?;\n",
            )
        )

    diff_chunks: list[str] = []
    for rel_path, old, new in replacements:
        file_path = src_dir / rel_path
        if not file_path.is_file():
            continue
        original = file_path.read_text(encoding="utf-8")
        if old not in original:
            continue
        updated = original.replace(old, new, 1)
        diff_chunks.extend(
            difflib.unified_diff(
                original.splitlines(keepends=True),
                updated.splitlines(keepends=True),
                fromfile=f"a/{rel_path}",
                tofile=f"b/{rel_path}",
            )
        )

    if not diff_chunks:
        return ""

    today = datetime.now(timezone.utc).strftime("%Y-%m-%d")
    header = (
        "Description: Compatibility fixes for Debian sid input 0.10 and png 0.18\n"
        " Borrow Cow<'_, str> returned by input::Device::name() as &str in input 0.10,\n"
        " and handle Option<usize> returned by png::Reader::output_buffer_size() in\n"
        " png 0.18.\n"
        f"Author: {maintainer_name} <{maintainer_email}>\n"
        "Forwarded: not-needed\n"
        f"Last-Update: {today}\n"
        "---\n"
    )
    return header + "".join(diff_chunks)


def render_control(maintainer_name: str, maintainer_email: str) -> str:
    bdeps = ",\n               ".join(BUILD_DEPENDS)
    return (
        f"Source: {common.PKG_NAME}\n"
        "Section: x11\n"
        f"Maintainer: {maintainer_name} <{maintainer_email}>\n"
        f"Build-Depends: {bdeps}\n"
        "Standards-Version: 4.7.4\n"
        f"Homepage: {common.HOMEPAGE}\n"
        f"Vcs-Browser: {common.HOMEPAGE}\n"
        f"Vcs-Git: {common.REPO_GIT}\n"
        "\n"
        f"Package: {common.PKG_NAME}\n"
        "Architecture: linux-any\n"
        "Depends: ${shlibs:Depends}, ${misc:Depends}\n"
        "Recommends: xdg-desktop-portal-wlr, fonts-dejavu-core | fonts-freefont-ttf\n"
        "Suggests: python3, wlr-randr, waybar, socat, xwayland\n"
        "Built-Using: ${cargo:Built-Using}\n"
        "Static-Built-Using: ${cargo:Static-Built-Using}\n"
        f"Description: {common.SHORT_DESC}\n"
        f"{common.LONG_DESC}\n"
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate debian/ directory for Gefach")
    parser.add_argument("--src-dir", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--revision", default="1")
    parser.add_argument("--suite", default="unstable")
    parser.add_argument("--maintainer-name", default=common.DEFAULT_MAINTAINER_NAME)
    parser.add_argument("--maintainer-email", default=common.DEFAULT_MAINTAINER_EMAIL)
    parser.add_argument("--itp-bug", default="")
    parser.add_argument("--cargo-registry", default=Path("/usr/share/cargo/registry"), type=Path)
    parser.add_argument("--no-sid-patch", action="store_true")
    args = parser.parse_args()

    src_dir = args.src_dir.resolve()
    deb_dir = src_dir / "debian"
    man_src = Path(__file__).resolve().parent / "man"
    deb_version = common.to_debian_version(args.version)

    if deb_dir.exists():
        shutil.rmtree(deb_dir)
    (deb_dir / "source").mkdir(parents=True)
    (deb_dir / "upstream").mkdir(parents=True)
    (deb_dir / "man").mkdir(parents=True)

    (deb_dir / "source/format").write_text("3.0 (quilt)\n", encoding="utf-8")
    (deb_dir / "control").write_text(
        render_control(args.maintainer_name, args.maintainer_email), encoding="utf-8"
    )
    rules_path = deb_dir / "rules"
    rules_path.write_text(RULES_TEXT, encoding="utf-8")
    os.chmod(rules_path, 0o755)

    (deb_dir / "copyright").write_text(
        common.render_copyright(args.maintainer_name, args.maintainer_email), encoding="utf-8"
    )
    (deb_dir / "changelog").write_text(
        common.render_changelog(
            deb_version=deb_version,
            revision=args.revision,
            suite=args.suite,
            maintainer_name=args.maintainer_name,
            maintainer_email=args.maintainer_email,
            itp_bug=args.itp_bug,
        ),
        encoding="utf-8",
    )
    (deb_dir / "watch").write_text(WATCH_FILE, encoding="utf-8")
    (deb_dir / "upstream/metadata").write_text(UPSTREAM_METADATA, encoding="utf-8")
    (deb_dir / "gefach.docs").write_text("README.md\nREADME.ru.md\nREADME.de.md\n", encoding="utf-8")
    (deb_dir / "gefach.examples").write_text(
        "docs/rc.xml\ndocs/menu.xml\ndocs/themerc\n", encoding="utf-8"
    )
    (deb_dir / "gefach.manpages").write_text("debian/man/*.1\n", encoding="utf-8")

    for page in sorted(man_src.glob("*.1")):
        shutil.copyfile(page, deb_dir / "man" / page.name)
        os.chmod(deb_dir / "man" / page.name, 0o644)

    if not args.no_sid_patch:
        target_versions = resolve_target_versions(args.cargo_registry)
        written_patches: list[str] = []
        patches_dir = deb_dir / "patches"

        cargo_toml = src_dir / "Cargo.toml"
        if cargo_toml.is_file():
            patch_text = build_cargo_deps_patch(
                cargo_toml_path=cargo_toml,
                target_versions=target_versions,
                maintainer_name=args.maintainer_name,
                maintainer_email=args.maintainer_email,
            )
            if patch_text:
                patches_dir.mkdir(parents=True, exist_ok=True)
                (patches_dir / "debian-cargo-deps.patch").write_text(patch_text, encoding="utf-8")
                written_patches.append("debian-cargo-deps.patch")

        api_patch_text = build_sid_api_compat_patch(
            src_dir=src_dir,
            target_versions=target_versions,
            maintainer_name=args.maintainer_name,
            maintainer_email=args.maintainer_email,
        )
        if api_patch_text:
            patches_dir.mkdir(parents=True, exist_ok=True)
            (patches_dir / "debian-sid-api-compat.patch").write_text(
                api_patch_text, encoding="utf-8"
            )
            written_patches.append("debian-sid-api-compat.patch")

        if written_patches:
            (patches_dir / "series").write_text(
                "\n".join(written_patches) + "\n", encoding="utf-8"
            )

    print(f"Generated {deb_dir} for {common.PKG_NAME} ({deb_version}-{args.revision}) [{args.suite}]")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
