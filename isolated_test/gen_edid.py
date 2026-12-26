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
"""Generate strictly valid 128-byte EDID v1.4 binary blobs for the 3-monitor test VM."""

import os
import struct
import sys


def make_edid(
    product_code: int,
    serial: int,
    monitor_name: str,
    hactive: int,
    vactive: int,
    target_hz: float,
    hblank: int,
    hfront: int,
    hsync: int,
    vblank: int,
    vfront: int,
    vsync: int,
    hsize_cm: int = 34,
    vsize_cm: int = 19,
) -> bytes:
    htotal = hactive + hblank
    vtotal = vactive + vblank
    # EDID pixel clock is stored in units of 10 kHz.
    pixel_clock_10khz = round((htotal * vtotal * target_hz) / 10_000.0)
    actual_hz = (pixel_clock_10khz * 10_000.0) / (htotal * vtotal)
    if abs(actual_hz - target_hz) > 0.25:
        raise ValueError(
            f"{monitor_name}: actual refresh {actual_hz:.3f} Hz deviates from {target_hz} Hz"
        )

    edid = bytearray(128)
    # Header
    edid[0:8] = b"\x00\xff\xff\xff\xff\xff\xff\x00"

    # Manufacturer ID "LWC" (L=12, W=23, C=3)
    mfg = ((12 & 0x1F) << 10) | ((23 & 0x1F) << 5) | (3 & 0x1F)
    struct.pack_into(">H", edid, 8, mfg)
    struct.pack_into("<H", edid, 10, product_code)
    struct.pack_into("<I", edid, 12, serial)
    edid[16] = 1   # week 1
    edid[17] = 36  # year 2026 (1990 + 36)
    edid[18] = 1   # EDID version 1
    edid[19] = 4   # EDID revision 4

    # Basic display parameters: digital, 8-bit color, DisplayPort
    edid[20] = 0xA5
    edid[21] = hsize_cm
    edid[22] = vsize_cm
    edid[23] = 120  # gamma 2.20
    edid[24] = 0x06 # sRGB-ish, preferred timing mode in DTD #1

    # Standard sRGB chromaticity coordinates
    edid[25:35] = bytes([0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54])

    # Established timings (none — rely strictly on DTD #1)
    edid[35:38] = b"\x00\x00\x00"
    # Standard timings (unused: 0x01 0x01)
    for i in range(38, 54, 2):
        edid[i] = 0x01
        edid[i + 1] = 0x01

    # Descriptor 1 (offset 54): Detailed Timing Descriptor (DTD)
    dtd = bytearray(18)
    struct.pack_into("<H", dtd, 0, pixel_clock_10khz)
    dtd[2] = hactive & 0xFF
    dtd[3] = hblank & 0xFF
    dtd[4] = (((hactive >> 8) & 0x0F) << 4) | ((hblank >> 8) & 0x0F)
    dtd[5] = vactive & 0xFF
    dtd[6] = vblank & 0xFF
    dtd[7] = (((vactive >> 8) & 0x0F) << 4) | ((vblank >> 8) & 0x0F)
    dtd[8] = hfront & 0xFF
    dtd[9] = hsync & 0xFF
    dtd[10] = ((vfront & 0x0F) << 4) | (vsync & 0x0F)
    dtd[11] = (
        (((hfront >> 8) & 0x03) << 6)
        | (((hsync >> 8) & 0x03) << 4)
        | (((vfront >> 4) & 0x03) << 2)
        | ((vsync >> 4) & 0x03)
    )
    hsize_mm = hsize_cm * 10
    vsize_mm = vsize_cm * 10
    dtd[12] = hsize_mm & 0xFF
    dtd[13] = vsize_mm & 0xFF
    dtd[14] = (((hsize_mm >> 8) & 0x0F) << 4) | ((vsize_mm >> 8) & 0x0F)
    dtd[15] = 0
    dtd[16] = 0
    dtd[17] = 0x1E  # non-interlaced, digital separate sync (+H, +V)
    edid[54:72] = dtd

    # Descriptor 2 (offset 72): Display Range Limits (24..85 Hz vertical, 15..120 kHz horizontal)
    edid[72:90] = bytes([
        0x00, 0x00, 0x00, 0xFD, 0x00,
        24,   # min V rate Hz
        85,   # max V rate Hz
        10,   # min H rate kHz (covers 720x360@30Hz = 12.00 kHz)
        120,  # max H rate kHz
        20,   # max pixel clock (200 MHz / 10)
        0x00, # default GTF
        0x0A, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20,
    ])

    # Descriptor 3 (offset 90): Monitor Name
    name_bytes = monitor_name.encode("ascii")[:13]
    name_field = name_bytes + (b"\x0A" if len(name_bytes) < 13 else b"")
    name_field = name_field.ljust(13, b"\x20")
    edid[90:108] = b"\x00\x00\x00\xFC\x00" + name_field

    # Descriptor 4 (offset 108): Serial string
    ser_field = f"LWC-{serial:04d}".encode("ascii")[:13]
    ser_field = (ser_field + b"\x0A").ljust(13, b"\x20")[:13]
    edid[108:126] = b"\x00\x00\x00\xFF\x00" + ser_field

    # Extension flag & checksum
    edid[126] = 0
    edid[127] = (256 - (sum(edid[:127]) % 256)) % 256

    assert len(edid) == 128
    assert sum(edid) % 256 == 0
    print(
        f"Generated {monitor_name}: {hactive}x{vactive}@{actual_hz:.2f}Hz "
        f"(pclk={pixel_clock_10khz * 10}kHz, total={htotal}x{vtotal})"
    )
    return bytes(edid)


def main() -> None:
    out_dir = sys.argv[1] if len(sys.argv) > 1 else "."
    os.makedirs(out_dir, exist_ok=True)

    profiles = [
        # Primary: 1280x720 @ 60.00 Hz (standard CEA-like timings: 1650x750 @ 74.25 MHz)
        ("primary-1280x720-60.bin", 1, 1001, "GEFACH-PRIMARY", 1280, 720, 60.0, 370, 110, 40, 30, 5, 5, 48, 27),
        # Left: 720x480 @ 75.00 Hz (900x520 @ 35.10 MHz)
        ("left-720x480-75.bin", 2, 1002, "GEFACH-LEFT", 720, 480, 75.0, 180, 32, 64, 40, 3, 6, 32, 21),
        # Right (will be rotated 90 deg vertically by Gefach): 720x360 @ 30.00 Hz (880x400 @ 10.56 MHz)
        ("right-720x360-30.bin", 3, 1003, "GEFACH-RIGHT", 720, 360, 30.0, 160, 24, 56, 40, 3, 5, 32, 16),
    ]

    for fname, prod, ser, name, w, h, hz, hb, hf, hs, vb, vf, vs, cmw, cmh in profiles:
        blob = make_edid(prod, ser, name, w, h, hz, hb, hf, hs, vb, vf, vs, cmw, cmh)
        path = os.path.join(out_dir, fname)
        with open(path, "wb") as f:
            f.write(blob)


if __name__ == "__main__":
    main()
