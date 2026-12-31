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
"""Render and optionally send Debian BTS ITP/RFS emails via Gmail SMTP."""

from __future__ import annotations

import argparse
import os
import smtplib
import sys
from email.message import EmailMessage
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402

BTS_ADDRESS = "submit@bugs.debian.org"
SMTP_HOST = "smtp.gmail.com"
SMTP_PORT = 465


def build_itp_body(maintainer_name: str, maintainer_email: str) -> str:
    return (
        "Package: wnpp\n"
        f"Owner: {maintainer_name} <{maintainer_email}>\n"
        "Severity: wishlist\n"
        "\n"
        f"* Package name    : {common.PKG_NAME}\n"
        f"  Upstream Author : {common.DEFAULT_MAINTAINER_NAME} <{common.DEFAULT_MAINTAINER_EMAIL}>\n"
        f"* URL             : {common.HOMEPAGE}\n"
        "* License         : GPL-3.0-only\n"
        "  Programming Lang: Rust\n"
        f"  Description     : {common.SHORT_DESC}\n"
        "\n"
        "Gefach is a lightweight Wayland stacking compositor written in pure Rust\n"
        "in the spirit of Openbox, configured via rc.xml, menu.xml, and themerc.\n"
        "\n"
        "It implements a custom Wayland and DRM/GBM/EGL/GLES2 stack together with\n"
        "a built-in pure-Rust XKB engine (zero libxkbcommon and zero pixman\n"
        "dependencies), server-side window decorations, window snapping, Xwayland\n"
        "support, a Waybar-ready layout IPC socket, the gefnag notification bar,\n"
        "and optional burn-my-window open/close animations.\n"
    )


def build_rfs_body(
    deb_version: str,
    revision: str,
    maintainer_name: str,
    maintainer_email: str,
    itp_bug: str,
) -> str:
    full_ver = f"{deb_version}-{revision}"
    closes = f" (Closes: #{itp_bug.strip().lstrip('#')})" if itp_bug.strip() else ""
    return (
        "Package: sponsorship-requests\n"
        "Severity: wishlist\n"
        "\n"
        "Dear mentors,\n"
        "\n"
        f'I am looking for a sponsor for my package "{common.PKG_NAME}":\n'
        "\n"
        f" * Package name     : {common.PKG_NAME}\n"
        f"   Version          : {full_ver}\n"
        f"   Upstream contact : {common.DEFAULT_MAINTAINER_NAME} <{common.DEFAULT_MAINTAINER_EMAIL}>\n"
        f" * URL              : {common.HOMEPAGE}\n"
        " * License          : GPL-3.0-only, MIT-X11-keysyms\n"
        f" * Vcs              : {common.HOMEPAGE}\n"
        "   Section          : x11\n"
        "\n"
        "The source builds the following binary packages:\n"
        "\n"
        f"  {common.PKG_NAME} - {common.SHORT_DESC}\n"
        "\n"
        "To access further information about this package, please visit the following URL:\n"
        "\n"
        f"  https://mentors.debian.net/package/{common.PKG_NAME}/\n"
        "\n"
        "Alternatively, you can download the package with 'dget' using this command:\n"
        "\n"
        f"  dget -x https://mentors.debian.net/debian/pool/main/g/{common.PKG_NAME}/{common.PKG_NAME}_{full_ver}.dsc\n"
        "\n"
        "Changes for the initial release:\n"
        "\n"
        f" {common.PKG_NAME} ({full_ver}) unstable; urgency=medium\n"
        " .\n"
        f"   * Initial release.{closes}\n"
        "\n"
        "Regards,\n"
        f"  {maintainer_name} <{maintainer_email}>\n"
    )


def build_message(
    kind: str,
    deb_version: str,
    revision: str,
    maintainer_name: str,
    maintainer_email: str,
    itp_bug: str,
    from_addr: str,
) -> EmailMessage:
    msg = EmailMessage()
    msg["From"] = f"{maintainer_name} <{from_addr}>"
    msg["To"] = BTS_ADDRESS
    if kind == "itp":
        msg["Subject"] = f"ITP: {common.PKG_NAME} -- {common.SHORT_DESC}"
        msg.set_content(build_itp_body(maintainer_name, maintainer_email), cte="7bit")
    elif kind == "rfs":
        full_ver = f"{deb_version}-{revision}"
        tag = " [ITP]" if itp_bug.strip() else ""
        msg["Subject"] = f"RFS: {common.PKG_NAME}/{full_ver}{tag} -- {common.SHORT_DESC}"
        msg.set_content(
            build_rfs_body(deb_version, revision, maintainer_name, maintainer_email, itp_bug),
            cte="7bit",
        )
    else:
        raise ValueError(f"unsupported email kind: {kind}")
    return msg


def main() -> int:
    parser = argparse.ArgumentParser(description="Render/send Debian BTS ITP or RFS email")
    parser.add_argument("--kind", choices=["itp", "rfs"], required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--revision", default="1")
    parser.add_argument("--maintainer-name", default=common.DEFAULT_MAINTAINER_NAME)
    parser.add_argument("--maintainer-email", default=common.DEFAULT_MAINTAINER_EMAIL)
    parser.add_argument("--itp-bug", default="")
    parser.add_argument("--out-file", required=True, type=Path)
    parser.add_argument("--send", action="store_true")
    args = parser.parse_args()

    deb_version = common.to_debian_version(args.version)
    gmail_address = os.environ.get("GMAIL_ADDRESS", "").strip()
    gmail_password = os.environ.get("GMAIL_APP_PASSWORD", "").replace(" ", "").strip()
    from_addr = gmail_address or args.maintainer_email

    msg = build_message(
        kind=args.kind,
        deb_version=deb_version,
        revision=args.revision,
        maintainer_name=args.maintainer_name,
        maintainer_email=args.maintainer_email,
        itp_bug=args.itp_bug,
        from_addr=from_addr,
    )

    args.out_file.parent.mkdir(parents=True, exist_ok=True)
    args.out_file.write_text(msg.as_string(), encoding="utf-8")
    print(f"Rendered {args.kind.upper()} email to {args.out_file}")
    print(f"  To: {msg['To']}")
    print(f"  Subject: {msg['Subject']}")

    if args.send:
        if not gmail_address or not gmail_password:
            raise SystemExit(
                "ERROR: GMAIL_ADDRESS and GMAIL_APP_PASSWORD environment variables are required when --send is set."
            )
        with smtplib.SMTP_SSL(SMTP_HOST, SMTP_PORT, timeout=30) as smtp:
            smtp.login(gmail_address, gmail_password)
            smtp.send_message(msg, from_addr=gmail_address, to_addrs=[BTS_ADDRESS])
        print(f"Sent {args.kind.upper()} email to {BTS_ADDRESS} via {SMTP_HOST}:{SMTP_PORT}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
