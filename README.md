<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Other languages

[Русский](README.ru.md) · [Deutsch](README.de.md)

# Gefach

Lightweight pure-Rust Wayland stacking compositor powered by **Smithay 0.7.1**, with **zero `libxkbcommon` / `xkb-data` dependency** in the compositor binary, inline `<environment>` and `<autostart>` blocks in `rc.xml`, declarative keyboard layout switching, and a Waybar-ready Unix domain socket.

## Philosophy

Gefach is inspired by **Openbox** — lightweight, fast, and configured with clean XML. At the same time, it puts **user convenience** above dogma, so we intentionally turn a blind eye to strict UNIX philosophy: instead of scattering settings across separate `environment` / `autostart` files and relying on `XKB_DEFAULT_OPTIONS` workarounds, Gefach keeps environment variables, autostart entries, monitor layouts, keyboard layouts, keybinds, and panel IPC together in a coherent setup anchored by `rc.xml`. After all, Linux is *"Linux Is Not Unix"*.

## Features

- **Pure-Rust XKB engine (`crates/xkbcommon`)** — drop-in `[patch.crates-io]` replacement for `xkbcommon 0.8.0` with **zero C FFI**, zero `libxkbcommon.so.0` linkage, and zero dependency on `/usr/share/X11/xkb`. Generates standards-compliant `XKB_KEYMAP_FORMAT_TEXT_V1` keymaps directly in memory (with built-in `us` and `ru` layouts and no `grp:*` hacks inside XKB).
- **Single-file configuration in `~/.config/gefach/rc.xml`**:
  - No separate `environment` or `autostart` files — both live directly inside `rc.xml`:
    ```xml
    <gefach_config>
      <environment>
        <var name="XCURSOR_THEME" value="Adwaita" />
        <var name="XCURSOR_SIZE" value="24" />
        <var name="MOZ_ENABLE_WAYLAND" value="1" />
        <var name="PATH" value="$HOME/.local/bin" append="yes" />
      </environment>

      <autostart>
        <exec>waybar</exec>
        <exec delay="500" command="foot" />
      </autostart>

      <keyboard>
        <default />
        <layouts>
          <layout code="us" short="US" name="English (US)" />
          <layout code="ru" short="RU" name="Russian" />
        </layouts>
        <keybind key="A-Shift">
          <action name="NextLayout" />
        </keybind>
      </keyboard>
    </gefach_config>
    ```
  - Supports comma-separated `<layouts>us,ru</layouts>`, custom `<layout code="..." short="..." name="..." />`, actions `NextLayout`, `PreviousLayout`, `SetLayout`, layout-independent hotkeys (e.g. `W-a` works on both US and RU), and clean modifier-chord switching (`Alt+Shift` switches on release without triggering on `Alt+Shift+Tab`).
- **Waybar-ready Unix domain socket IPC (`$GEFACH_LAYOUT_SOCKET`)**:
  Defaults to `$XDG_RUNTIME_DIR/gefach-layout.sock` (configurable via `<layoutSocket>` in `rc.xml`). Pushes NDJSON on connect and on every layout change, and accepts `get`, `next`, `prev`, `set <code|index>` commands:
  ```json
  {"text":"US","alt":"us","tooltip":"English (US)","class":"us","index":0,"code":"us","name":"English (US)","layouts":["us","ru"]}
  ```
  Waybar module example:
  ```jsonc
  "custom/layout": {
    "exec": "socat -u UNIX-CONNECT:$GEFACH_LAYOUT_SOCKET -",
    "return-type": "json",
    "format": "{}",
    "tooltip": true,
    "on-click": "printf 'next\\n' | socat - UNIX-CONNECT:$GEFACH_LAYOUT_SOCKET"
  }
  ```
- **Multi-monitor DRM/KMS, Winit & Headless backends**, server-side decorations, window snapping/rules, Openbox-compatible menus, `gefnag` notification/prompt tool, and `zwlr_output_manager_v1` / `zwlr_screencopy_manager_v1` / `zwlr_layer_shell_v1`.

## Running Gefach

- **From TTY (DRM/KMS):**
  ```bash
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
  gefach --backend drm
  ```
- **From Display Manager** (`sddm`, `gdm`, `greetd`, `ly`): install `data/gefach.desktop` to `/usr/share/wayland-sessions/`.
- **Nested in a window (development):**
  ```bash
  gefach --backend winit
  ```

### Required & Optional System Services

- **Required (DRM/TTY):**
  - Seat manager: `systemd-logind` (default on systemd distros) **or** `seatd` (with user in `video`, `render`, `input` groups).
  - `udevd` (`systemd-udevd`) for DRM/libinput hotplug.
  - `XDG_RUNTIME_DIR` (usually created by `pam_systemd` / `pam_rundir`).
- **Optional (desktop integration):**
  - D-Bus user session (`dbus-broker` / `dbus-daemon`) for portals, GTK/Qt, notifications.
  - `xdg-desktop-portal` + `xdg-desktop-portal-wlr` (`data/gefach-portals.conf`).
  - `pipewire` + `wireplumber` for audio; `polkit` agent; `waybar` + `socat` for layout indicator.
- **Not required:** `libxkbcommon`, `xkb-data`, `Xorg`/`Xwayland`.

## Install & Out-of-the-Box Setup

Run `./install.sh` from either a built repository or an extracted release archive:

```bash
cargo build --release --bins
sudo ./install.sh          # or: ./install.sh --user-only
```

The installer:
- Installs `gefach`, `gefnag`, `gefach-sensible-terminal`, and `gefach-auto-outputs`, desktop/portal/systemd files, and icons.
- Installs system defaults to `/etc/xdg/gefach/` and copies default `rc.xml`, `menu.xml`, and `themerc-override` into `~/.config/gefach/` without overwriting existing user configs (use `--force-config` to overwrite).
- Runs `gefach-auto-outputs` (backed by `wlr-randr`), which selects each monitor's **preferred resolution**, sets the monitor with the **largest resolution** (`width * height`) as `primary` (picking **randomly** on ties), applies the layout, and saves `<outputs>` into `~/.config/gefach/rc.xml`.
- On first start, `gefach` also automatically seeds `~/.config/gefach/` if missing and applies the same largest/random primary selection when `<outputs>` is not explicitly set.

Options: `--user-only`, `--force-config`, `--no-auto-outputs`.

## Build & Test

```bash
cargo build --release --bins
cargo test
ldd target/release/gefach | grep -i xkb   # empty!
```

## Isolated 3-Monitor Debian 13 VM Test

Launches a Debian 13 (Trixie) QEMU/KVM VM with all 3 monitors rendered in a single grid window (QEMU D-Bus + GTK3), Waybar layout widget, and direct `Send Keys` menu:
- `Virtual-1` (Primary): `1280x720 @ 60Hz`, pos `(720, 0)`, `normal`
- `Virtual-2` (Left): `720x480 @ 75Hz`, pos `(0, 120)`, `normal`
- `Virtual-3` (Right, vertical): `720x360 @ 30Hz`, pos `(2000, 0)`, `transform=90`

```bash
chmod +x isolated_test/run_isolated_test.sh isolated_test/verify_vm.sh
# Interactive single-window 3-monitor grid:
./isolated_test/run_isolated_test.sh
# Automated headless E2E verification (includes zero-xkb ldd + Waybar + live Unix socket + Alt+Shift test):
./isolated_test/run_isolated_test.sh --verify
```

## License

Licensed under **GNU GPLv3** (`GPL-3.0-only`). See [LICENSE](LICENSE).
