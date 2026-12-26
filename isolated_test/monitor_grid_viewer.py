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
"""Single-window 3-monitor grid viewer for QEMU `-display dbus`.

Displays all 3 virtual heads in one desk layout matching `isolated_test/configs/rc.xml`:
  - Head 1 (Virtual-2, Left):    720x480 @ 75Hz at (0, 120)    normal
  - Head 0 (Virtual-1, Primary): 1280x720 @ 60Hz at (720, 0)   normal
  - Head 2 (Virtual-3, Right):   720x360 @ 30Hz at (2000, 0)   rotated vertically (360x720)
"""

import argparse
import math
import os
import socket
import sys
import time
from dataclasses import dataclass
from typing import Dict, List, Optional, Set, Tuple

import cairo
import gi
import numpy as np

os.environ.setdefault("NO_AT_BRIDGE", "1")
gi.require_version("Gio", "2.0")
gi.require_version("GLib", "2.0")
gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gio, GLib, Gtk  # noqa: E402

LISTENER_XML = """
<node>
  <interface name="org.qemu.Display1.Listener">
    <method name="Scanout">
      <arg type="u" name="width" direction="in"/>
      <arg type="u" name="height" direction="in"/>
      <arg type="u" name="stride" direction="in"/>
      <arg type="u" name="pixman_format" direction="in"/>
      <arg type="ay" name="data" direction="in"/>
    </method>
    <method name="Update">
      <arg type="i" name="x" direction="in"/>
      <arg type="i" name="y" direction="in"/>
      <arg type="i" name="width" direction="in"/>
      <arg type="i" name="height" direction="in"/>
      <arg type="u" name="stride" direction="in"/>
      <arg type="u" name="pixman_format" direction="in"/>
      <arg type="ay" name="data" direction="in"/>
    </method>
    <method name="Disable"/>
    <method name="MouseSet">
      <arg type="i" name="x" direction="in"/>
      <arg type="i" name="y" direction="in"/>
      <arg type="i" name="on" direction="in"/>
    </method>
    <method name="CursorDefine">
      <arg type="i" name="width" direction="in"/>
      <arg type="i" name="height" direction="in"/>
      <arg type="i" name="hot_x" direction="in"/>
      <arg type="i" name="hot_y" direction="in"/>
      <arg type="ay" name="data" direction="in"/>
    </method>
    <property name="Interfaces" type="as" access="read"/>
  </interface>
</node>
"""

LISTENER_IFACE_INFO = Gio.DBusNodeInfo.new_for_xml(LISTENER_XML).interfaces[0]

# Desk layout geometry matching isolated_test/configs/rc.xml
DESK_WIDTH = 2360
DESK_HEIGHT = 720
VISUAL_GAP = 14
LABEL_BAR_H = 26
CANVAS_PAD = 18

# QEMU xtkbd (QKeyCode) mapping from Linux evdev keycodes (GDK hardware_keycode - 8)
EVDEV_TO_XTKBD: Dict[int, int] = {
    1: 0x01,    # KEY_ESC
    2: 0x02, 3: 0x03, 4: 0x04, 5: 0x05, 6: 0x06,
    7: 0x07, 8: 0x08, 9: 0x09, 10: 0x0A, 11: 0x0B,  # 1..0
    12: 0x0C,   # MINUS
    13: 0x0D,   # EQUAL
    14: 0x0E,   # BACKSPACE
    15: 0x0F,   # TAB
    16: 0x10, 17: 0x11, 18: 0x12, 19: 0x13, 20: 0x14,
    21: 0x15, 22: 0x16, 23: 0x17, 24: 0x18, 25: 0x19,  # q..p
    26: 0x1A,   # LEFTBRACE
    27: 0x1B,   # RIGHTBRACE
    28: 0x1C,   # ENTER
    29: 0x1D,   # LEFTCTRL
    30: 0x1E, 31: 0x1F, 32: 0x20, 33: 0x21, 34: 0x22,
    35: 0x23, 36: 0x24, 37: 0x25, 38: 0x26,            # a..l
    39: 0x27,   # SEMICOLON
    40: 0x28,   # APOSTROPHE
    41: 0x29,   # GRAVE
    42: 0x2A,   # LEFTSHIFT
    43: 0x2B,   # BACKSLASH
    44: 0x2C, 45: 0x2D, 46: 0x2E, 47: 0x2F,
    48: 0x30, 49: 0x31, 50: 0x32,                      # z..m
    51: 0x33,   # COMMA
    52: 0x34,   # DOT
    53: 0x35,   # SLASH
    54: 0x36,   # RIGHTSHIFT
    55: 0x37,   # KPASTERISK
    56: 0x38,   # LEFTALT
    57: 0x39,   # SPACE
    58: 0x3A,   # CAPSLOCK
    59: 0x3B, 60: 0x3C, 61: 0x3D, 62: 0x3E, 63: 0x3F,
    64: 0x40, 65: 0x41, 66: 0x42, 67: 0x43, 68: 0x44,  # F1..F10
    69: 0x45,   # NUMLOCK
    70: 0x46,   # SCROLLLOCK
    71: 0x47, 72: 0x48, 73: 0x49, 74: 0x4A,
    75: 0x4B, 76: 0x4C, 77: 0x4D, 78: 0x4E,
    79: 0x4F, 80: 0x50, 81: 0x51, 82: 0x52, 83: 0x53,
    87: 0x57,   # F11
    88: 0x58,   # F12
    96: 0x9C,   # KPENTER
    97: 0x9D,   # RIGHTCTRL
    98: 0xB5,   # KPSLASH
    99: 0xB7,   # SYSRQ
    100: 0xB8,  # RIGHTALT
    102: 0xC7,  # HOME
    103: 0xC8,  # UP
    104: 0xC9,  # PAGEUP
    105: 0xCB,  # LEFT
    106: 0xCD,  # RIGHT
    107: 0xCF,  # END
    108: 0xD0,  # DOWN
    109: 0xD1,  # PAGEDOWN
    110: 0xD2,  # INSERT
    111: 0xD3,  # DELETE
    125: 0xDB,  # LEFTMETA (Super_L)
    126: 0xDC,  # RIGHTMETA (Super_R)
    127: 0xDD,  # COMPOSE / MENU
}

GDK_BUTTON_TO_QEMU = {
    1: 0,  # Left
    2: 1,  # Middle
    3: 2,  # Right
    8: 5,  # Side
    9: 6,  # Extra
}

# Preset key combinations sent directly to QEMU (bypasses host WM/xkbd grabs).
# None entries render as separators in the "Send Keys" menu.
SEND_KEY_PRESETS: List[Optional[Tuple[str, List[int]]]] = [
    # Layout
    ("Alt + Shift — Switch Layout (US/RU)", [0x38, 0x2A]),
    ("Ctrl + Shift", [0x1D, 0x2A]),
    ("Super + Space", [0xDB, 0x39]),
    ("Caps Lock", [0x3A]),
    None,
    # Gefach Window Management
    ("Super + Enter — Terminal (foot)", [0xDB, 0x1C]),
    ("Alt + Tab — Next Window", [0x38, 0x0F]),
    ("Alt + Shift + Tab — Previous Window", [0x38, 0x2A, 0x0F]),
    ("Alt + F4 — Close Window", [0x38, 0x3E]),
    ("Alt + Space — Window Menu", [0x38, 0x39]),
    ("Super + A — Toggle Maximize", [0xDB, 0x1E]),
    ("Super + D — Show Desktop", [0xDB, 0x20]),
    None,
    # Window Snapping
    ("Super + Left — Snap Left", [0xDB, 0xCB]),
    ("Super + Right — Snap Right", [0xDB, 0xCD]),
    ("Super + Up — Snap Top", [0xDB, 0xC8]),
    ("Super + Down — Snap Bottom", [0xDB, 0xD0]),
    None,
    # Session / TTY
    ("Ctrl + Alt + Q — Exit Gefach", [0x1D, 0x38, 0x10]),
    ("Ctrl + Alt + F1 (TTY1)", [0x1D, 0x38, 0x3B]),
    ("Ctrl + Alt + F2 (TTY2)", [0x1D, 0x38, 0x3C]),
]


@dataclass
class MonitorSlot:
    head: int
    name: str
    subtitle: str
    desk_x: int
    desk_y: int
    desk_w: int
    desk_h: int
    expected_fb_w: int
    expected_fb_h: int
    primary: bool = False
    vertical: bool = False
    surface: Optional[cairo.ImageSurface] = None
    fb_w: int = 0
    fb_h: int = 0
    frame_count: int = 0
    disabled: bool = False
    # Screen layout coordinates (computed during render)
    box_x: float = 0.0
    box_y: float = 0.0
    box_w: float = 0.0
    box_h: float = 0.0


def build_slots() -> List[MonitorSlot]:
    # Visual left-to-right order matching physical desk placement: Left | Primary | Right (vertical)
    return [
        MonitorSlot(
            head=1,
            name="Virtual-2 (Left)",
            subtitle="720x480 @ 75Hz",
            desk_x=0,
            desk_y=120,
            desk_w=720,
            desk_h=480,
            expected_fb_w=720,
            expected_fb_h=480,
        ),
        MonitorSlot(
            head=0,
            name="Virtual-1 (Primary)",
            subtitle="1280x720 @ 60Hz",
            desk_x=720,
            desk_y=0,
            desk_w=1280,
            desk_h=720,
            expected_fb_w=1280,
            expected_fb_h=720,
            primary=True,
        ),
        MonitorSlot(
            head=2,
            name="Virtual-3 (Right • Vertical)",
            subtitle="720x360 @ 30Hz (90°)",
            desk_x=2000,
            desk_y=0,
            desk_w=360,
            desk_h=720,
            expected_fb_w=720,
            expected_fb_h=360,
            vertical=True,
        ),
    ]


class QemuDBusDisplayClient:
    """Connects to QEMU `-display dbus` and streams all Graphic console heads into Cairo surfaces."""

    def __init__(self, slots: List[MonitorSlot], on_frame, on_ready=None):
        self.slots: Dict[int, MonitorSlot] = {s.head: s for s in slots}
        self.on_frame = on_frame
        self.on_ready = on_ready
        self.bus: Optional[Gio.DBusConnection] = None
        self.console_proxies: Dict[int, Gio.DBusProxy] = {}
        self.mouse_proxy: Optional[Gio.DBusProxy] = None
        self.kbd_proxy: Optional[Gio.DBusProxy] = None
        self.p2p_conns: List[Gio.DBusConnection] = []
        self._keep_alive: List[object] = []
        self.reg_ids: List[int] = []
        self.registered_heads: Set[int] = set()
        self._poll_attempts = 0
        self._connecting = False

    def start(self):
        GLib.timeout_add(200, self._try_connect)

    def _try_connect(self) -> bool:
        if self.registered_heads:
            return False
        self._poll_attempts += 1
        if self._poll_attempts > 150:  # 30s
            print("ERROR: Timed out waiting for QEMU D-Bus display (org.qemu)", file=sys.stderr)
            return False

        if self._connecting:
            return True

        try:
            if self.bus is None:
                self.bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            vm_proxy = Gio.DBusProxy.new_sync(
                self.bus,
                Gio.DBusProxyFlags.NONE,
                None,
                "org.qemu",
                "/org/qemu/Display1/VM",
                "org.qemu.Display1.VM",
                None,
            )
            console_ids_var = vm_proxy.get_cached_property("ConsoleIDs")
            if console_ids_var is None:
                return True
            console_ids = list(console_ids_var.unpack())
            if not console_ids:
                return True

            self._connecting = True
            pending_register = []
            for cid in console_ids:
                cpath = f"/org/qemu/Display1/Console_{cid}"
                cproxy = Gio.DBusProxy.new_sync(
                    self.bus,
                    Gio.DBusProxyFlags.NONE,
                    None,
                    "org.qemu",
                    cpath,
                    "org.qemu.Display1.Console",
                    None,
                )
                ctype = cproxy.get_cached_property("Type")
                head_var = cproxy.get_cached_property("Head")
                if ctype is None or ctype.get_string() != "Graphic":
                    continue
                head = int(head_var.get_uint32()) if head_var is not None else int(cid)
                if head not in self.slots:
                    continue
                self.console_proxies[head] = cproxy
                pending_register.append((head, cproxy))

                if head == 0:
                    self.mouse_proxy = Gio.DBusProxy.new_sync(
                        self.bus,
                        Gio.DBusProxyFlags.NONE,
                        None,
                        "org.qemu",
                        cpath,
                        "org.qemu.Display1.Mouse",
                        None,
                    )
                    self.kbd_proxy = Gio.DBusProxy.new_sync(
                        self.bus,
                        Gio.DBusProxyFlags.NONE,
                        None,
                        "org.qemu",
                        cpath,
                        "org.qemu.Display1.Keyboard",
                        None,
                    )

            for head, cproxy in pending_register:
                self._register_head_listener(head, cproxy)

            if self.registered_heads and self.on_ready is not None:
                self.on_ready()
            return False
        except GLib.Error:
            self._connecting = False
            return True

    def _register_head_listener(self, head: int, cproxy: Gio.DBusProxy):
        s_viewer, s_qemu = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        viewer_fd = os.dup(s_viewer.fileno())
        qemu_fd = os.dup(s_qemu.fileno())
        s_viewer.close()
        s_qemu.close()

        gio_sock = Gio.Socket.new_from_fd(viewer_fd)
        stream = gio_sock.connection_factory_create_connection()
        self._keep_alive.extend([gio_sock, stream])
        fd_list = Gio.UnixFDList.new_from_array([qemu_fd])

        def on_p2p_ready(_source, result):
            try:
                p2p_conn = Gio.DBusConnection.new_finish(result)
            except GLib.Error as err:
                print(f"WARN: head {head} P2P D-Bus connection failed: {err}", file=sys.stderr)
                return
            self.p2p_conns.append(p2p_conn)
            reg_id = p2p_conn.register_object(
                "/org/qemu/Display1/Listener",
                LISTENER_IFACE_INFO,
                lambda _c, _s, _p, _i, method, params, inv, h=head: self._handle_listener_call(
                    h, method, params, inv
                ),
                lambda _c, _s, _p, _i, prop: GLib.Variant("as", [])
                if prop == "Interfaces"
                else None,
                None,
            )
            self.reg_ids.append(reg_id)
            p2p_conn.start_message_processing()
            print(f"Connected listener for head {head}", flush=True)

        def on_reg_done(proxy, result):
            try:
                proxy.call_with_unix_fd_list_finish(result)
            except GLib.Error as err:
                print(f"WARN: head {head} RegisterListener failed: {err}", file=sys.stderr)

        # QEMU ui/dbus-console.c acts as AUTHENTICATION_SERVER, so viewer must be AUTHENTICATION_CLIENT.
        Gio.DBusConnection.new(
            stream,
            None,
            Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
            | Gio.DBusConnectionFlags.DELAY_MESSAGE_PROCESSING,
            None,
            None,
            on_p2p_ready,
        )
        cproxy.call_with_unix_fd_list(
            "RegisterListener",
            GLib.Variant("(h)", (0,)),
            Gio.DBusCallFlags.NONE,
            -1,
            fd_list,
            None,
            on_reg_done,
        )
        self.registered_heads.add(head)

    def _handle_listener_call(
        self,
        head: int,
        method: str,
        params: GLib.Variant,
        invocation: Gio.DBusMethodInvocation,
    ):
        slot = self.slots.get(head)
        if slot is not None:
            if method == "Scanout":
                w = params.get_child_value(0).get_uint32()
                h = params.get_child_value(1).get_uint32()
                stride = params.get_child_value(2).get_uint32()
                # child 3 is pixman_format (PIXMAN_x8r8g8b8 / a8r8g8b8 both map to BGRX/BGRA on LE)
                raw = params.get_child_value(4).get_data_as_bytes().get_data()
                self._apply_scanout(slot, w, h, stride, raw)
            elif method == "Update":
                x = params.get_child_value(0).get_int32()
                y = params.get_child_value(1).get_int32()
                w = params.get_child_value(2).get_int32()
                h = params.get_child_value(3).get_int32()
                stride = params.get_child_value(4).get_uint32()
                raw = params.get_child_value(6).get_data_as_bytes().get_data()
                self._apply_update(slot, x, y, w, h, stride, raw)
            elif method == "Disable":
                slot.disabled = True
                self.on_frame(head)

        invocation.return_value(None)

    def _apply_scanout(
        self, slot: MonitorSlot, w: int, h: int, stride: int, raw: bytes
    ):
        if w <= 0 or h <= 0 or stride <= 0 or len(raw) < stride * h:
            return
        surf = cairo.ImageSurface(cairo.FORMAT_RGB24, w, h)
        dst_stride = surf.get_stride()
        surf.flush()
        dst = np.frombuffer(surf.get_data(), dtype=np.uint8).reshape((h, dst_stride))
        src = np.frombuffer(raw, dtype=np.uint8).reshape((h, stride))
        copy_bytes = min(w * 4, stride, dst_stride)
        dst[:, :copy_bytes] = src[:, :copy_bytes]
        surf.mark_dirty()

        slot.surface = surf
        slot.fb_w = w
        slot.fb_h = h
        slot.disabled = False
        slot.frame_count += 1
        self.on_frame(slot.head)

    def _apply_update(
        self, slot: MonitorSlot, x: int, y: int, w: int, h: int, stride: int, raw: bytes
    ):
        if slot.surface is None or w <= 0 or h <= 0 or stride <= 0:
            return
        if x < 0 or y < 0 or x + w > slot.fb_w or y + h > slot.fb_h:
            return
        if len(raw) < stride * h:
            return
        dst_stride = slot.surface.get_stride()
        slot.surface.flush()
        dst = np.frombuffer(slot.surface.get_data(), dtype=np.uint8).reshape(
            (slot.fb_h, dst_stride)
        )
        src = np.frombuffer(raw, dtype=np.uint8).reshape((h, stride))
        copy_bytes = min(w * 4, stride, dst_stride - x * 4)
        if copy_bytes > 0:
            dst[y : y + h, x * 4 : x * 4 + copy_bytes] = src[:, :copy_bytes]
        slot.surface.mark_dirty()
        slot.frame_count += 1
        self.on_frame(slot.head)

    def send_mouse_abs(self, x: int, y: int):
        if self.mouse_proxy is None:
            return
        self.mouse_proxy.call(
            "SetAbsPosition",
            GLib.Variant("(uu)", (max(0, x), max(0, y))),
            Gio.DBusCallFlags.NONE,
            -1,
            None,
            None,
        )

    def send_mouse_button(self, button: int, pressed: bool):
        if self.mouse_proxy is None:
            return
        self.mouse_proxy.call(
            "Press" if pressed else "Release",
            GLib.Variant("(u)", (button,)),
            Gio.DBusCallFlags.NONE,
            -1,
            None,
            None,
        )

    def send_key(self, qcode: int, pressed: bool):
        if self.kbd_proxy is None:
            return
        self.kbd_proxy.call(
            "Press" if pressed else "Release",
            GLib.Variant("(u)", (qcode,)),
            Gio.DBusCallFlags.NONE,
            -1,
            None,
            None,
        )

    def close(self):
        for conn in self.p2p_conns:
            try:
                conn.close_sync(None)
            except GLib.Error:
                pass
        self.p2p_conns.clear()


def compute_grid_size(rotation_mode: str) -> Tuple[float, float]:
    """Return total logical canvas size including bezels, gaps, and label bars."""
    right_w = 720 if rotation_mode == "raw" else 360
    right_h = 360 if rotation_mode == "raw" else 720
    total_w = 720 + VISUAL_GAP + 1280 + VISUAL_GAP + right_w + CANVAS_PAD * 2
    max_h = max(120 + 480, 720, right_h)
    total_h = max_h + LABEL_BAR_H + CANVAS_PAD * 2
    return float(total_w), float(total_h)


def layout_slots(slots: List[MonitorSlot], rotation_mode: str) -> Tuple[float, float]:
    canvas_w, canvas_h = compute_grid_size(rotation_mode)
    cursor_x = float(CANVAS_PAD)
    top_y = float(CANVAS_PAD + LABEL_BAR_H)
    for slot in slots:
        if slot.vertical:
            if rotation_mode == "raw":
                slot.box_w = 720.0
                slot.box_h = 360.0
            else:
                slot.box_w = 360.0
                slot.box_h = 720.0
            slot.box_x = cursor_x
            slot.box_y = top_y
        else:
            slot.box_w = float(slot.desk_w)
            slot.box_h = float(slot.desk_h)
            slot.box_x = cursor_x
            slot.box_y = top_y + float(slot.desk_y)
        cursor_x += slot.box_w + VISUAL_GAP
    return canvas_w, canvas_h


def render_grid(
    cr: cairo.Context,
    slots: List[MonitorSlot],
    alloc_w: float,
    alloc_h: float,
    rotation_mode: str,
) -> Tuple[float, float, float]:
    """Render all 3 monitors onto `cr`, returning `(scale, offset_x, offset_y)`."""
    canvas_w, canvas_h = layout_slots(slots, rotation_mode)
    scale = min(alloc_w / canvas_w, alloc_h / canvas_h)
    scale = max(scale, 0.05)
    ox = (alloc_w - canvas_w * scale) * 0.5
    oy = (alloc_h - canvas_h * scale) * 0.5

    # Studio backdrop
    cr.set_source_rgb(0.082, 0.098, 0.125)  # #151920
    cr.paint()

    cr.save()
    cr.translate(ox, oy)
    cr.scale(scale, scale)

    for slot in slots:
        bx, by, bw, bh = slot.box_x, slot.box_y, slot.box_w, slot.box_h

        # Label bar above monitor bezel
        cr.set_source_rgb(0.145, 0.173, 0.220)  # #252c38
        cr.rectangle(bx, by - LABEL_BAR_H, bw, LABEL_BAR_H)
        cr.fill()

        # Accent line on top of primary monitor label
        if slot.primary:
            cr.set_source_rgb(0.369, 0.506, 0.675)  # #5e81ac
            cr.rectangle(bx, by - LABEL_BAR_H, bw, 3.0)
            cr.fill()

        status_text = (
            f"{slot.fb_w}x{slot.fb_h}" if slot.surface is not None else "waiting..."
        )
        cr.select_font_face("Sans", cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(13.0)
        cr.set_source_rgb(0.925, 0.937, 0.957)
        cr.move_to(bx + 8.0, by - 8.0)
        cr.show_text(slot.name)

        cr.select_font_face("Sans", cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_NORMAL)
        cr.set_font_size(11.5)
        cr.set_source_rgb(0.60, 0.66, 0.74)
        right_label = f"{slot.subtitle}  [{status_text}]"
        ext = cr.text_extents(right_label)
        if ext.width + 180.0 < bw:
            cr.move_to(bx + bw - ext.width - 8.0, by - 8.0)
            cr.show_text(right_label)
        else:
            short_label = f"[{status_text}]"
            sext = cr.text_extents(short_label)
            if sext.width + 140.0 < bw:
                cr.move_to(bx + bw - sext.width - 8.0, by - 8.0)
                cr.show_text(short_label)

        # Monitor framebuffer area
        cr.save()
        cr.rectangle(bx, by, bw, bh)
        cr.clip()

        if slot.surface is not None and not slot.disabled:
            fw, fh = float(slot.fb_w), float(slot.fb_h)
            if slot.vertical and rotation_mode == "cw":
                # Counter-rotate 90° CW so Transform::_90 renders upright
                cr.translate(bx + bw, by)
                cr.rotate(math.pi * 0.5)
                cr.scale(bh / fw, bw / fh)
            elif slot.vertical and rotation_mode == "ccw":
                cr.translate(bx, by + bh)
                cr.rotate(-math.pi * 0.5)
                cr.scale(bh / fw, bw / fh)
            else:
                cr.translate(bx, by)
                cr.scale(bw / fw, bh / fh)
            cr.set_source_surface(slot.surface, 0.0, 0.0)
            cr.get_source().set_filter(cairo.FILTER_BILINEAR)
            cr.paint()
        else:
            cr.set_source_rgb(0.11, 0.13, 0.16)
            cr.rectangle(bx, by, bw, bh)
            cr.fill()
            cr.select_font_face("Sans", cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_NORMAL)
            cr.set_font_size(14.0)
            cr.set_source_rgb(0.55, 0.60, 0.68)
            msg = f"Waiting for {slot.name}..."
            ext = cr.text_extents(msg)
            cr.move_to(bx + (bw - ext.width) * 0.5, by + bh * 0.5)
            cr.show_text(msg)

        cr.restore()

        # Bezel border
        if slot.primary:
            cr.set_source_rgb(0.369, 0.506, 0.675)  # #5e81ac
            cr.set_line_width(2.5)
        else:
            cr.set_source_rgb(0.28, 0.33, 0.40)
            cr.set_line_width(1.5)
        cr.rectangle(bx - 0.75, by - 0.75, bw + 1.5, bh + 1.5)
        cr.stroke()

    cr.restore()
    return scale, ox, oy


class MonitorGridWindow(Gtk.Window):
    ROT_MODES = [("cw", "Virtual-3: 90° CW"), ("ccw", "Virtual-3: 90° CCW"), ("raw", "Virtual-3: Raw 720x360")]

    def __init__(self, slots: List[MonitorSlot]):
        super().__init__(title="Gefach (Pure-Rust Stack) — 3-Monitor Grid")
        self.slots = slots
        self.rot_idx = 0
        self.last_transform = (1.0, 0.0, 0.0)
        self.pressed_qcodes: Set[int] = set()
        self.redraw_pending = False

        self.set_default_size(1520, 540)

        icon_path = os.path.join(
            os.path.dirname(os.path.abspath(__file__)), "..", "data", "gefach.svg"
        )
        if os.path.isfile(icon_path):
            try:
                self.set_icon_from_file(icon_path)
            except GLib.Error:
                pass

        header = Gtk.HeaderBar()
        header.set_show_close_button(True)
        header.set_title("Gefach (Pure-Rust Stack) — 3-Monitor Grid")
        header.set_subtitle("Left: 720x480@75Hz  •  Primary: 1280x720@60Hz  •  Right: 720x360@30Hz (vertical)")
        self.set_titlebar(header)

        send_keys_btn = Gtk.MenuButton(label="Send Keys ▾")
        send_keys_btn.set_can_focus(False)
        send_keys_btn.set_tooltip_text("Send key combinations directly to VM (bypasses host grabs)")
        send_keys_btn.set_popup(self._build_send_keys_menu())
        header.pack_start(send_keys_btn)

        layout_btn = Gtk.Button(label="Alt+Shift (US/RU)")
        layout_btn.set_can_focus(False)
        layout_btn.set_tooltip_text("Send Alt+Shift to VM to switch Gefach keyboard layout")
        layout_btn.connect("clicked", lambda _b: self._send_key_combo([0x38, 0x2A]))
        header.pack_start(layout_btn)

        self.rot_btn = Gtk.Button(label=self.ROT_MODES[self.rot_idx][1])
        self.rot_btn.set_tooltip_text("Toggle display rotation of Virtual-3")
        self.rot_btn.connect("clicked", self._on_toggle_rot)
        header.pack_end(self.rot_btn)

        quit_btn = Gtk.Button(label="Stop VM")
        quit_btn.connect("clicked", lambda _b: self.close())
        header.pack_end(quit_btn)

        self.area = Gtk.DrawingArea()
        self.area.set_can_focus(True)
        self.area.add_events(
            Gdk.EventMask.POINTER_MOTION_MASK
            | Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.BUTTON_RELEASE_MASK
            | Gdk.EventMask.SCROLL_MASK
            | Gdk.EventMask.KEY_PRESS_MASK
            | Gdk.EventMask.KEY_RELEASE_MASK
            | Gdk.EventMask.FOCUS_CHANGE_MASK
        )
        self.area.connect("draw", self._on_draw)
        self.area.connect("motion-notify-event", self._on_motion)
        self.area.connect("button-press-event", self._on_button_press)
        self.area.connect("button-release-event", self._on_button_release)
        self.area.connect("scroll-event", self._on_scroll)
        self.area.connect("key-press-event", self._on_key_press)
        self.area.connect("key-release-event", self._on_key_release)
        self.area.connect("focus-out-event", self._on_focus_out)
        self.add(self.area)

        self.client = QemuDBusDisplayClient(self.slots, on_frame=self._schedule_redraw)
        self.connect("destroy", self._on_destroy)
        self.show_all()
        self.area.grab_focus()
        self.client.start()

    @property
    def rotation_mode(self) -> str:
        return self.ROT_MODES[self.rot_idx][0]

    def _build_send_keys_menu(self) -> Gtk.Menu:
        menu = Gtk.Menu()
        for entry in SEND_KEY_PRESETS:
            if entry is None:
                menu.append(Gtk.SeparatorMenuItem())
                continue
            label, qcodes = entry
            item = Gtk.MenuItem(label=label)
            item.connect("activate", lambda _item, codes=list(qcodes): self._send_key_combo(codes))
            menu.append(item)
        menu.show_all()
        return menu

    def _send_key_combo(self, qcodes: List[int]):
        # Release any currently held keys so stray modifiers cannot corrupt the combo.
        for qcode in list(self.pressed_qcodes):
            self.client.send_key(qcode, False)
        self.pressed_qcodes.clear()

        for qcode in qcodes:
            self.client.send_key(qcode, True)
        self.area.grab_focus()

        def _release() -> bool:
            for qcode in reversed(qcodes):
                self.client.send_key(qcode, False)
            self.area.grab_focus()
            return False

        GLib.timeout_add(45, _release)

    def _on_toggle_rot(self, _btn):
        self.rot_idx = (self.rot_idx + 1) % len(self.ROT_MODES)
        self.rot_btn.set_label(self.ROT_MODES[self.rot_idx][1])
        self.area.queue_draw()
        self.area.grab_focus()

    def _schedule_redraw(self, _head: int):
        if not self.redraw_pending:
            self.redraw_pending = True
            GLib.timeout_add(12, self._flush_redraw)

    def _flush_redraw(self) -> bool:
        self.redraw_pending = False
        self.area.queue_draw()
        return False

    def _on_draw(self, widget, cr: cairo.Context):
        alloc = widget.get_allocation()
        self.last_transform = render_grid(
            cr, self.slots, float(alloc.width), float(alloc.height), self.rotation_mode
        )
        return True

    def _map_pointer_to_qemu(self, wx: float, wy: float) -> Optional[Tuple[int, int]]:
        scale, ox, oy = self.last_transform
        if scale <= 0.0:
            return None
        cx = (wx - ox) / scale
        cy = (wy - oy) / scale

        # Find exact monitor hit first; otherwise clamp to nearest monitor rect.
        target = None
        for slot in self.slots:
            if (
                slot.box_x <= cx <= slot.box_x + slot.box_w
                and slot.box_y <= cy <= slot.box_y + slot.box_h
            ):
                target = slot
                break
        if target is None:
            best_d2 = float("inf")
            for slot in self.slots:
                px = min(max(cx, slot.box_x), slot.box_x + slot.box_w)
                py = min(max(cy, slot.box_y), slot.box_y + slot.box_h)
                d2 = (cx - px) ** 2 + (cy - py) ** 2
                if d2 < best_d2:
                    best_d2 = d2
                    target = slot
        if target is None or target.box_w <= 0 or target.box_h <= 0:
            return None

        u = min(max((cx - target.box_x) / target.box_w, 0.0), 1.0)
        v = min(max((cy - target.box_y) / target.box_h, 0.0), 1.0)
        desk_x = target.desk_x + u * target.desk_w
        desk_y = target.desk_y + v * target.desk_h

        head0 = self.client.slots.get(0)
        w0 = head0.fb_w if head0 and head0.fb_w > 0 else 1280
        h0 = head0.fb_h if head0 and head0.fb_h > 0 else 720

        abs_x = int(round((desk_x / DESK_WIDTH) * (w0 - 1)))
        abs_y = int(round((desk_y / DESK_HEIGHT) * (h0 - 1)))
        abs_x = min(max(abs_x, 0), w0 - 1)
        abs_y = min(max(abs_y, 0), h0 - 1)
        return abs_x, abs_y

    def _on_motion(self, _widget, event):
        mapped = self._map_pointer_to_qemu(event.x, event.y)
        if mapped is not None:
            self.client.send_mouse_abs(*mapped)
        return True

    def _on_button_press(self, _widget, event):
        self.area.grab_focus()
        mapped = self._map_pointer_to_qemu(event.x, event.y)
        if mapped is not None:
            self.client.send_mouse_abs(*mapped)
        qbtn = GDK_BUTTON_TO_QEMU.get(event.button)
        if qbtn is not None:
            self.client.send_mouse_button(qbtn, True)
        return True

    def _on_button_release(self, _widget, event):
        qbtn = GDK_BUTTON_TO_QEMU.get(event.button)
        if qbtn is not None:
            self.client.send_mouse_button(qbtn, False)
        return True

    def _on_scroll(self, _widget, event):
        if event.direction == Gdk.ScrollDirection.UP:
            self.client.send_mouse_button(3, True)
            self.client.send_mouse_button(3, False)
        elif event.direction == Gdk.ScrollDirection.DOWN:
            self.client.send_mouse_button(4, True)
            self.client.send_mouse_button(4, False)
        return True

    def _on_key_press(self, _widget, event):
        evdev = event.hardware_keycode - 8
        qcode = EVDEV_TO_XTKBD.get(evdev)
        if qcode is not None:
            self.pressed_qcodes.add(qcode)
            self.client.send_key(qcode, True)
        return True

    def _on_key_release(self, _widget, event):
        evdev = event.hardware_keycode - 8
        qcode = EVDEV_TO_XTKBD.get(evdev)
        if qcode is not None:
            self.pressed_qcodes.discard(qcode)
            self.client.send_key(qcode, False)
        return True

    def _on_focus_out(self, _widget, _event):
        for qcode in list(self.pressed_qcodes):
            self.client.send_key(qcode, False)
        self.pressed_qcodes.clear()
        return False

    def _on_destroy(self, _widget):
        self.client.close()
        Gtk.main_quit()


def run_dump_grid(out_path: str, timeout_s: float, rotation_mode: str) -> int:
    slots = build_slots()
    loop = GLib.MainLoop()
    deadline = time.monotonic() + timeout_s
    exit_code = 1
    first_all_ready_at: Optional[float] = None

    def check_done() -> bool:
        nonlocal exit_code, first_all_ready_at
        all_matched = all(
            s.surface is not None
            and s.fb_w == s.expected_fb_w
            and s.fb_h == s.expected_fb_h
            for s in slots
        )
        if all_matched:
            if first_all_ready_at is None:
                first_all_ready_at = time.monotonic()
            # Wait briefly after all 3 DRM modes arrive so autostart clients (foot + gefnag) paint.
            if time.monotonic() - first_all_ready_at >= 2.5:
                cw, ch = compute_grid_size(rotation_mode)
                out_surf = cairo.ImageSurface(cairo.FORMAT_RGB24, int(cw), int(ch))
                cr = cairo.Context(out_surf)
                render_grid(cr, slots, cw, ch, rotation_mode)
                os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
                out_surf.write_to_png(out_path)
                print(f"Saved 3-monitor grid PNG: {out_path} ({int(cw)}x{int(ch)})")
                for s in slots:
                    print(
                        f"  head {s.head} ({s.name}): {s.fb_w}x{s.fb_h}, frames={s.frame_count}"
                    )
                exit_code = 0
                loop.quit()
                return False

        if time.monotonic() >= deadline:
            print("ERROR: Timed out waiting for all 3 monitor scanouts:", file=sys.stderr)
            for s in slots:
                print(
                    f"  head {s.head} ({s.name}): {s.fb_w}x{s.fb_h} (expected {s.expected_fb_w}x{s.expected_fb_h}), frames={s.frame_count}",
                    file=sys.stderr,
                )
            loop.quit()
            return False
        return True

    client = QemuDBusDisplayClient(slots, on_frame=lambda _h: None)
    client.start()
    GLib.timeout_add(200, check_done)
    loop.run()
    client.close()
    return exit_code


def main() -> int:
    parser = argparse.ArgumentParser(description="Single-window 3-monitor grid viewer for QEMU")
    parser.add_argument(
        "--dump-grid",
        metavar="PNG_PATH",
        help="Capture all 3 live monitors in grid layout to a PNG and exit",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=45.0,
        help="Timeout in seconds for --dump-grid (default: 45)",
    )
    parser.add_argument(
        "--rotation",
        choices=["cw", "ccw", "raw"],
        default="cw",
        help="Display rotation for Virtual-3 (default: cw)",
    )
    args = parser.parse_args()

    if args.dump_grid:
        return run_dump_grid(args.dump_grid, args.timeout, args.rotation)

    slots = build_slots()
    _win = MonitorGridWindow(slots)
    Gtk.main()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
