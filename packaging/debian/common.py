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
"""Shared metadata and renderers for Debian/Armbian packaging of Gefach."""

from __future__ import annotations

import email.utils
import re
from datetime import datetime, timezone

PKG_NAME = "gefach"
HOMEPAGE = "https://github.com/BlucherSKK/Gefach"
REPO_GIT = "https://github.com/BlucherSKK/Gefach.git"
ISSUES_URL = "https://github.com/BlucherSKK/Gefach/issues"
DEFAULT_MAINTAINER_NAME = "BlucherSKK"
DEFAULT_MAINTAINER_EMAIL = "rus.bondarenko2007@gmail.com"
SHORT_DESC = "lightweight pure-Rust Wayland stacking compositor"
LONG_DESC = (
    " Gefach is a lightweight Wayland stacking compositor written in pure Rust\n"
    " in the spirit of Openbox, configured via rc.xml, menu.xml, and themerc.\n"
    " .\n"
    " It implements a custom Wayland and DRM/GBM/EGL/GLES2 stack together with\n"
    " a built-in pure-Rust XKB engine (zero libxkbcommon and zero pixman\n"
    " dependencies). Features include server-side window decorations, window\n"
    " snapping, Xwayland support, inline environment and autostart blocks,\n"
    " a Waybar-ready layout IPC socket, the gefnag notification bar, and\n"
    " optional burn-my-window open/close animations."
)

KEYSYMS_MIT_X11_LICENSE = """\
 Permission to use, copy, modify, distribute, and sell this software and its
 documentation for any purpose is hereby granted without fee, provided that
 the above copyright notice appear in all copies and that both that
 copyright notice and this permission notice appear in supporting
 documentation.
 .
 The above copyright notice and this permission notice shall be included
 in all copies or substantial portions of the Software.
 .
 THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
 OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
 MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
 IN NO EVENT SHALL THE OPEN GROUP BE LIABLE FOR ANY CLAIM, DAMAGES OR
 OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 OTHER DEALINGS IN THE SOFTWARE.
 .
 Except as contained in this notice, the name of The Open Group shall
 not be used in advertising or otherwise to promote the sale, use or
 other dealings in this Software without prior written authorization
 from The Open Group.
 .
 Permission to use, copy, modify, and distribute this software and its
 documentation for any purpose and without fee is hereby granted,
 provided that the above copyright notice appear in all copies and that
 both that copyright notice and this permission notice appear in
 supporting documentation, and that the name of Digital not be
 used in advertising or publicity pertaining to distribution of the
 software without specific, written prior permission.
 .
 DIGITAL DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE, INCLUDING
 ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS, IN NO EVENT SHALL
 DIGITAL BE LIABLE FOR ANY SPECIAL, INDIRECT OR CONSEQUENTIAL DAMAGES OR
 ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
 WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
 ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS
 SOFTWARE.
 .
 Permission is hereby granted, free of charge, to any person obtaining a
 copy of this software and associated documentation files (the "Software"),
 to deal in the Software without restriction, including without limitation
 the rights to use, copy, modify, merge, publish, distribute, sublicense,
 and/or sell copies of the Software, and to permit persons to whom the
 Software is furnished to do so, subject to the following conditions:
 .
 The above copyright notice and this permission notice (including the next
 paragraph) shall be included in all copies or substantial portions of the
 Software.
 .
 THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
 OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
 MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
 IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
 CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT
 OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 THE USE OR OTHER DEALINGS IN THE SOFTWARE."""

_DEB_VER_RE = re.compile(r"^[0-9][A-Za-z0-9.+~]*$")


def to_debian_version(raw: str) -> str:
    """Convert an upstream tag or version (e.g. v1.0.14-rc1) to Debian format."""
    ver = raw.strip()
    if ver.startswith("v") and len(ver) > 1 and ver[1].isdigit():
        ver = ver[1:]
    ver = ver.replace("-", "~")
    if not _DEB_VER_RE.match(ver):
        raise ValueError(f"invalid Debian upstream version: {raw!r} -> {ver!r}")
    return ver


def render_copyright(
    maintainer_name: str = DEFAULT_MAINTAINER_NAME,
    maintainer_email: str = DEFAULT_MAINTAINER_EMAIL,
) -> str:
    return (
        "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n"
        f"Upstream-Name: {PKG_NAME}\n"
        f"Upstream-Contact: {DEFAULT_MAINTAINER_NAME} <{DEFAULT_MAINTAINER_EMAIL}>\n"
        f"Source: {HOMEPAGE}\n"
        "\n"
        "Files: *\n"
        f"Copyright: 2026 {DEFAULT_MAINTAINER_NAME} <{DEFAULT_MAINTAINER_EMAIL}>\n"
        "License: GPL-3\n"
        "\n"
        "Files: crates/xkbcommon/src/xkb/keysyms.rs\n"
        "Copyright:\n"
        " 1987, 1988, 1991, 1994, 1998 The Open Group\n"
        " 1987, 1988 Digital Equipment Corporation, Maynard, Massachusetts\n"
        " 1991 Oracle and/or its affiliates\n"
        f" 2026 {DEFAULT_MAINTAINER_NAME} <{DEFAULT_MAINTAINER_EMAIL}>\n"
        "License: MIT-X11-keysyms\n"
        f"{KEYSYMS_MIT_X11_LICENSE}\n"
        "\n"
        "Files: debian/*\n"
        f"Copyright: 2026 {maintainer_name} <{maintainer_email}>\n"
        "License: GPL-3\n"
        "\n"
        "License: GPL-3\n"
        " This program is free software: you can redistribute it and/or modify\n"
        " it under the terms of the GNU General Public License as published by\n"
        " the Free Software Foundation, version 3 of the License.\n"
        " .\n"
        " This program is distributed in the hope that it will be useful,\n"
        " but WITHOUT ANY WARRANTY; without even the implied warranty of\n"
        " MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the\n"
        " GNU General Public License for more details.\n"
        " .\n"
        " On Debian systems, the complete text of the GNU General Public\n"
        " License version 3 can be found in `/usr/share/common-licenses/GPL-3'.\n"
    )


def render_changelog(
    deb_version: str,
    revision: str = "1",
    suite: str = "unstable",
    maintainer_name: str = DEFAULT_MAINTAINER_NAME,
    maintainer_email: str = DEFAULT_MAINTAINER_EMAIL,
    itp_bug: str = "",
    timestamp: str | None = None,
) -> str:
    if timestamp is None:
        timestamp = email.utils.format_datetime(datetime.now(timezone.utc))
    if itp_bug.strip():
        bug = itp_bug.strip().lstrip("#")
        entry = f"Initial release. (Closes: #{bug})"
    else:
        entry = f"Upstream release {deb_version}."
    return (
        f"{PKG_NAME} ({deb_version}-{revision}) {suite}; urgency=medium\n"
        "\n"
        f"  * {entry}\n"
        "\n"
        f" -- {maintainer_name} <{maintainer_email}>  {timestamp}\n"
    )
