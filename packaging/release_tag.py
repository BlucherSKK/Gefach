#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
"""Print the GitHub release tag from a Gefach release-notes file.

The tag is the version in the first heading, for example `# Gefach 1.0.7`.
A leading `v` is dropped so the tag matches the existing `1.0.x` releases.
"""

import re
import sys
from pathlib import Path

_HEADING = re.compile(r"(?m)^#\s+Gefach\s+v?([A-Za-z0-9._+-]+)\s*$")


def release_tag(text: str) -> str:
    match = _HEADING.search(text)
    if match is None:
        raise ValueError("release notes need a heading '# Gefach <version>'")
    return match.group(1)


def main() -> None:
    if len(sys.argv) != 2:
        sys.stderr.write(f"usage: {sys.argv[0]} RELEASE.md\n")
        sys.exit(2)
    try:
        print(release_tag(Path(sys.argv[1]).read_text(encoding="utf-8")))
    except ValueError as exc:
        sys.stderr.write(f"ERROR: {exc}\n")
        sys.exit(1)


if __name__ == "__main__":
    main()
