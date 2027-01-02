<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Other languages

[Русский](README.ru.md) · [Deutsch](README.de.md)

# Gefach

Lightweight pure-Rust Wayland stacking compositor built on a **custom Wayland + DRM/GBM/EGL/GLES2 stack** (zero `libxkbcommon` / `xkb-data`, zero `pixman`), with inline `<environment>` and `<autostart>` blocks in `rc.xml`, declarative keyboard layout switching, and a Waybar-ready Unix domain socket.

<p align="center">
  <img src="demo.webp" alt="Gefach Demo" width="100%" />
</p>

## Contents

- [Philosophy](#philosophy)
- [Features](#features)
- [Running Gefach](#running-gefach)
- [Install & Out-of-the-Box Setup](#install--out-of-the-box-setup)
- [Configuration](#configuration)
  - [core](#core)
  - [placement](#placement)
  - [focus](#focus)
  - [theme](#theme)
  - [resistance](#resistance)
  - [resize](#resize)
  - [snapping](#snapping)
  - [desktops](#desktops)
  - [margin](#margin)
  - [regions](#regions)
  - [windowSwitcher](#windowswitcher)
  - [keyboard](#keyboard)
  - [mouse](#mouse)
  - [libinput](#libinput)
  - [windowRules](#windowrules)
  - [outputs](#outputs)
  - [environment](#environment)
  - [autostart](#autostart)
  - [burnMyWindow](#burnmywindow)
  - [dockapps](#dockapps)
- [Theme](#theme-1)
- [Window switcher](#window-switcher)
- [Actions](#actions)
- [Build & Test](#build--test)
- [Isolated 3-Monitor Debian 13 VM Test](#isolated-3-monitor-debian-13-vm-test)
- [License](#license)

## Philosophy

Gefach is inspired by **Openbox** — lightweight, fast, and configured with clean XML. At the same time, it puts **user convenience** above dogma, so we intentionally turn a blind eye to strict UNIX philosophy: instead of scattering settings across separate `environment` / `autostart` files and relying on `XKB_DEFAULT_OPTIONS` workarounds, Gefach keeps environment variables, autostart entries, monitor layouts, keyboard layouts, keybinds, and panel IPC together in a coherent setup anchored by `rc.xml`. After all, Linux is *"Linux Is Not Unix"*.

## Features

- **Pure-Rust XKB engine (`crates/xkbcommon`)** — drop-in `[patch.crates-io]` replacement for `xkbcommon 0.8.0` with **zero C FFI**, zero `libxkbcommon.so.0` linkage, and zero dependency on `/usr/share/X11/xkb`. Generates standards-compliant `XKB_KEYMAP_FORMAT_TEXT_V1` keymaps directly in memory (built-in `us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by` layouts with no `grp:*` hacks inside XKB).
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
- **Xwayland.** Gefach starts the `Xwayland` process and is its window manager. `<core><xwayland>yes|lazy|no</xwayland>` chooses when it runs (`yes` by default, same as `always`). `lazy` binds the X socket and starts the server when the first X client connects. Managed X windows are ordinary views with server-side decorations. Keyboard focus, the clipboard, the primary selection, and override-redirect windows (menus, tooltips, docks) are handled with the rest of the desktop.
- **Dragging.** `<core><disableFloatingRender>yes</disableFloatingRender>` (default `no`) paints only the frame of the window moved with the pointer. The client buffer stays hidden until the button is released. A window without server-side decorations gets a hollow outline in the border color. Resizing still draws the window contents.
- **Snap preview.** Drawn above windows by default (`<placement>below</placement>` puts it underneath). It animates in from half the target size and zero opacity, anchored at the midpoint of the snapped edge (or corner for corner snaps), over `200` ms along `cubic-bezier(0.5, 0.2, 0.8, 0.5)`. Disable or customize it with `<snapping><animation>` or `<snapping><overlay><animation>` (`enabled`, `duration`, `curve`). Snapped and maximized windows stay clipped to the target monitor's usable area until the client commits the new buffer.
- **Adaptive sync.** `<core><adaptiveSync value="yes" notify="yes"/>` (both default `no`) turns DRM `VRR_ENABLED` on only for an output covered by a visible, unshaded fullscreen window, and can post a D-Bus session notification when it switches on or off.
- **Burn-my-window.** Optional top-level `<burnMyWindow>` block with independent `<enable-on-open>` and `<enable-on-close>` toggles (both `no` by default) animates Wayland and Xwayland windows on open and close with `<theme>` set to `fire` (smooth fire, default), `doom-fire`, `rgbwarp`, `incinerate`, `matrix`, `glide`, `broken-glass`, `apparition`, or `aperture-panels` over `<duration>600</duration>` ms (up to `10000`) in both GLES2 and software renderers.
- **Textured & per-side window borders.** `window.active.border`, `window.inactive.border`, and `dockapp.border` support `type="color|texture|sidecolor"`, PNG textures (Unix path or base64 PNG) with 3-regime tiling, and per-edge colors (`color-up`, `color-down`, `color-left`, `color-right`) with diagonal corner miters.
- **Window Maker-style dockapps.** Optional top-level `<dockapps>` block loads version-matched `gefach-dockapp-<name>` modules in-process over a shared `mpsc` worker pool, supports multiple `<dock>` panels (no overlap; dragging snaps to the nearest free slot), 20 dock positions, drag-to-move with the shared `snap_overlay` preview, additive edge resistance, and 7 modules (`gfclock`, `gfsystemtray`, `gfinfo`, `gfeyes`, `gfscreensaver`, `gfmix`, `gflayout`). `gfclock` puts the day number on the left and the month above the weekday. `gfsystemtray` uses the same face as the other tiles, shows at most four Waybar-style icons, and keeps the last icon when a read fails. `gfinfo` draws `net-load` around the center (receive up, transmit down), draws a temperature or a load upward, and supports sandwich mode (one metric shown; RMB next, LMB previous). `gflayout` shows the active keyboard layout from the layout IPC socket in a dark well, with `CAPS` and `NUM` lit amber while Caps Lock / Num Lock are active, LMB next and RMB previous. Dockapp words follow `<core><language>` or `LANG`. `<dockapps behavior>` is a word: `reserve` (default), `reserve-below-fullscreen` (reserves space, drops below fullscreen on its monitor), `reserve-below-focused-fullscreen` (reserves space, drops below focused fullscreen on its monitor), `below`, or `above`.
- **Boot splash.** Until the first client commits a buffer after login, Gefach draws a spinning ASCII torus splash instead of an empty background and retires it permanently once the first client buffer arrives.
- **Multi-monitor DRM/KMS, Winit & Headless backends**, server-side decorations, window snapping/rules, Openbox-compatible menus, `gefnag` notification/prompt tool, and modern Wayland protocols including `wp_viewport`, synchronized `wl_subsurface` (`set_sync`/`set_desync`, `place_above`/`place_below`), `wp_fractional_scale_v1`, `wp_cursor_shape_v1`, `ext_session_lock_v1`, `ext_image_copy_capture_v1`, `ext_workspace_manager_v1`, `zwlr_foreign_toplevel_manager_v1`, `zwlr_data_control_v1` / `ext_data_control_v1`, `wp_tearing_control_v1`, `wp_drm_lease_device_v1`, `zwlr_gamma_control_manager_v1`, `zwlr_output_manager_v1`, `zwlr_screencopy_manager_v1`, and `zwlr_layer_shell_v1`.

## Running Gefach

- **From TTY (DRM/KMS):**
  ```bash
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
  gefach --backend drm
  ```
- **From Display Manager** (`sddm`, `gdm`, `greetd`, `ly`): AUR and `./install.sh` (system install) automatically install `data/gefach.desktop` into `/usr/share/wayland-sessions/gefach.desktop` — just select **Gefach** at login.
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
- Installs `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-config-wizard`, and `gefach-update-wizard`, desktop/portal/systemd files, and icons.
- `gefach-update-wizard` downloads the latest GitHub release, verifies its `.sha256` checksum, and installs or upgrades `gefach-bin` via `pacman -U` on Arch Linux.
- Installs system defaults to `/etc/xdg/gefach/` and copies default `rc.xml`, `menu.xml`, and `themerc-override` into `~/.config/gefach/` on first install. On upgrades (if any user config file already exists), auto-generation and the setup wizard are skipped automatically so your settings are never overwritten (use `--force-config` to override).
- On fresh installs, runs the interactive archinstall-style `gefach-config-wizard` wizard:
  1. Detects preferred monitor resolutions via `wlr-randr` (or DRM sysfs fallback) and asks you to pick the `primary` monitor by number.
  2. Opens a keyboard layout menu (`+ Add layout`, `- Remove layout`, `Done`) with up to 4 built-in layouts (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Lets you choose a layout switch shortcut from popular presets (or **Configure later**).
- On first start, `gefach` also automatically seeds `~/.config/gefach/` if missing.

Options: `--user-only`, `--force-config`, `--no-wizard`.

## Configuration

`rc.xml` lives in `~/.config/gefach/rc.xml`. The root element is `<gefach_config>` or `<openbox_config>`. A child whose name is not one of the blocks below is ignored. A boolean accepts `yes`, `true`, `on`, `1` and `no`, `false`, `off`, `0`. Any other text leaves the default written in the table. `Reconfigure` reloads the file. A line marked **not applied** is stored and does not change behavior yet.

### core

| Option | Default | Effect |
| --- | --- | --- |
| `decoration` | `server` | `server` draws the titlebar and tells the client to use server decorations. `client` leaves decorations to the client. `no`, `none`, `false`, `off`, or `0` draws no titlebar and still tells the client to use server decorations, so GTK and Firefox do not paint their own. |
| `gap` | `0` | Pixels kept between a newly placed or snapped window and the usable area. |
| `adaptiveSync` | `no` | `value="yes"` (or the element text `yes`, `true`, `on`, or `1`) sets the connector property `VRR_ENABLED` on an output only while a visible, unshaded fullscreen window covers that output. Other outputs stay off. `notify="yes"` posts a session notification when that output turns adaptive sync on or off. `notify` defaults to `no`. `<adaptiveSync>yes</adaptiveSync>` is `<adaptiveSync value="yes"/>`. Any other value leaves adaptive sync off. A connector without `VRR_ENABLED` is unchanged. |
| `allowTearing` | `no` | `yes` and `fullscreen` allow an async page flip when the client asks for tearing. `fullscreenforced` also allows it for any fullscreen window on that output. Anything else is `no`. |
| `autoEnableOutputs` | `yes` | **Not applied.** Connected outputs are enabled unless an `<output enable="no">` says otherwise. |
| `reuseOutputMode` | `no` | **Not applied.** |
| `primarySelection` | `yes` | `no` turns off the primary selection for Wayland and X11. |
| `xwayland` | `yes` | `yes` and `always` start `Xwayland` at login. `lazy` binds the X socket and starts the server on the first X client. `no`, `false`, `off`, `0`, `disabled`, or `never` does not listen and does not advertise `xwayland_shell_v1`. |
| `disableFloatingRender` | `no` | `yes` paints only the frame of the window being moved with the pointer, including a window moved by `xdg_toplevel_drag`. The client buffer returns when the drag ends. A window without server-side decorations gets a hollow outline in the border color. Resizing still draws the contents. A fullscreen window in this state no longer covers the background. |
| `language` | `LANG` | Dockapp text. Also `<lang>` and `<locale>`. Empty uses `LANG`, then `LC_ALL`, then `LC_MESSAGES`. A POSIX tag (`ru_RU.UTF-8`), an Archinstall code (`ru`, `pt_BR`, `zh-CN`), or that language's English or native name. An unknown value is English. The list is every language in the Archinstall menu. |

### placement

| Option | Default | Effect |
| --- | --- | --- |
| `policy` | `cascade` | `cascade` steps each new window by `cascadeOffset`. `automatic` searches a 32-pixel grid for the spot with the least overlap. `center` centers the window. `cursor` centers it on the pointer. Any other text is `cascade`. |
| `cascadeOffset` | `x="40" y="30"` | Step of `cascade`, in pixels. Each attribute is optional. A step below 12 is raised to 12. |

### focus

| Option | Default | Effect |
| --- | --- | --- |
| `followMouse` | `no` | `yes` focuses the window under the pointer when the pointer enters its client area. |
| `followMouseRequiresMovement` | `yes` | **Not applied.** Focus follows the pointer whenever `followMouse` is `yes`. |
| `raiseOnFocus` | `no` | `yes` raises the window when focus follows the pointer. |
| `raiseOnFocusDelay` | `0` | Milliseconds. A negative value becomes 0. **Not applied.** The raise is immediate. |

### theme

Colors, gradients, and the Openbox name table are in [Theme](#theme-1). The window-switcher OSD colors are there too.

| Option | Default | Effect |
| --- | --- | --- |
| `name` | none | Theme directory name. `default`, or omitting `name`, loads no theme file. |
| `icon` | none | Icon theme. With none set, the switcher uses the GTK icon theme, then hicolor. |
| `fallbackAppIcon` | `gefach` | Icon name used when the application icon is missing. |
| `overwrite` | empty | `<item name="...">` sets one Gefach theme key after the theme file. The value is the element text or the `value` attribute. |
| `cornerRadius` | `8` | Corner radius of the server-side titlebar, in pixels. Below 0 becomes 0. |
| `keepBorder` | `yes` | **Not applied.** |
| `maximizedDecoration` | anything but `none` | `none` hides the titlebar of a window maximized in both directions. The border stays. |
| `dropShadows` | `no` | **Not applied.** |
| `dropShadowsOnTiled` | `no` | **Not applied.** |
| `titlebar` / `showTitle` | `yes` | `no` hides the title text. The titlebar itself stays. |
| `titlebar` / `layout` | `icon:iconify,max,close` | Buttons left of `:` then buttons right of it. Names: `icon`/`menu`/`windowmenu`, `iconify`/`minimize`, `max`/`maximize`, `close`, `shade`, `desk`/`alldesktops`/`omnipresent`. |
| `font` | `sans`, size `10` | `place` is `ActiveWindow`, `InactiveWindow`, `MenuHeader`, `MenuItem`, or `OnScreenDisplay`/`OSD`. An empty `place` sets every one of those. `name`, `size` (at least 6), `weight` (`bold`), and `slant` (`italic`) are attributes or child elements. |

### resistance

| Option | Default | Effect |
| --- | --- | --- |
| `screenEdgeStrength` | `20` | Pixels of pointer travel needed to push a dragged window past a screen edge. |
| `windowEdgeStrength` | `20` | **Not applied.** |
| `unSnapThreshold` | `20` | **Not applied.** |
| `unMaximizeThreshold` | `150` | Pixels the pointer must travel before a drag pulls a maximized window back to its floating size. |

### resize

| Option | Default | Effect |
| --- | --- | --- |
| `popupShow` | `Never` | `Always` or `NonPixel`. **Not applied.** |
| `drawContents` | `yes` | **Not applied.** A resize always draws the window contents. `disableFloatingRender` affects moving only. |
| `cornerRange` | half the titlebar height, at least 12 | Pixels from a corner that count as that corner during a resize hit-test. |
| `minimumArea` | `8` | Hit margin around the frame, in pixels. It is at least the border width. Below 0 becomes 0. |

### snapping

| Option | Default | Effect |
| --- | --- | --- |
| `range` | inner `10`, outer `10` | Distance, in pixels, at which a dragged window snaps. Attributes `inner` and `outer` set each side. Text with neither attribute sets both. |
| `cornerRange` | `50` | Distance from a screen corner that selects a corner snap. |
| `overlay` | enabled `yes`, placement above windows | `enabled` is an attribute. `<placement>below</placement>` draws the preview below windows. `<placement>above</placement>` (or any other text) draws it above. |
| `animation` | enabled `yes`, duration `200`, curve `cubic-bezier(0.5, 0.2, 0.8, 0.5)` | Appear animation of the snap preview (starts at half size and zero opacity at the snapped edge midpoint, or corner for corner snaps). Allowed directly inside `<snapping>` or inside `<snapping><overlay>`. Accepts attributes `enabled`, `duration` (ms, capped at `10000`), and `curve`, plain text `<animation>no</animation>`, or child elements `<enabled>`, `<duration>`, and `<curve>` (CSS string or `x1`/`y1`/`x2`/`y2` attributes; `x1`/`x2` must be in `0..=1`). |
| `topMaximize` | `yes` | Snapping to the top edge maximizes the window. `no` snaps it to the top half. |
| `notifyClient` | `always` | `never`, `region`, `edge`, or `always`. **Not applied.** |

```xml
<snapping>
  <overlay enabled="yes">
    <placement>above</placement>
    <!-- Set enabled="no" to disable the appear animation -->
    <animation enabled="yes" duration="200" curve="cubic-bezier(0.5, 0.2, 0.8, 0.5)" />
  </overlay>
</snapping>
```

### desktops

Attributes on `<desktops>` and child elements of the same name both work. `number` below 1 means one workspace. A generated list is capped at 256 names. An explicit `<names>` list is not capped and replaces `number`.

| Option | Default | Effect |
| --- | --- | --- |
| `number` | one workspace named `Default` | Builds `prefix 1` … `prefix N` when `<names>` is absent. |
| `prefix` | `Workspace` | Prefix of a generated name. |
| `popupTime` | `1000` | Milliseconds the workspace OSD stays up. |
| `initial` | the first workspace | Name of the workspace selected at startup. |
| `names` / `name` | none | Explicit workspace names, in order. |

### margin

Each `<margin>` adds one inset of the usable area. Attributes, in pixels: `top`, `bottom`, `left`, `right` (default `0`), and `output` (every output when omitted).

### regions

`<regions dropIndicator="no">` wraps the list. `dropIndicator` is **not applied**. Each `<region>` needs `name`, `x`, `y`, `width`, and `height` as percentages of the output (`50` or `50%`). `SnapToRegion` uses `name`.

### windowSwitcher

Fields and behavior are in [Window switcher](#window-switcher). Defaults: `preview`, `outlines`, `unshade`, and `show` are `yes`. `order` is `focus`. OSD `style` is `classic` and `output` is `all`. `fontSize` is the OSD font size plus 2.

### keyboard

`<default/>` restores the built-in keybinds below. Without `<default/>`, the first `<keybind>` clears those built-in binds. A later `<keybind>` with the same key and the same press-or-release replaces the earlier one. An empty action list, or a single `None`, removes it.

| Option | Default | Effect |
| --- | --- | --- |
| `repeatRate` | `25` | Key repeat, in repeats per second. |
| `repeatDelay` | `600` | Delay before the first repeat, in milliseconds. |
| `layouts` | `us`, then `ru` | `<layout code="us" short="US" name="English (US)" />`, or a comma-separated text such as `us,ru`. `name` without `code` is the layout code. |
| `layoutSocket` | `$XDG_RUNTIME_DIR/gefach-layout.sock` | Filesystem path of the layout IPC socket. |
| `numlock` | unset | **Not applied.** |
| `keybind` | the table below | `key` is `W-Return` or a modifier chord such as `A-Shift`. Modifiers are `W` Super, `A` Alt, `S` Shift, `C` Ctrl, `M` Meta, `H` Hyper. `onRelease="yes"` runs the action on key-up. A modifier chord already runs on release. `allowWhenLocked="yes"` runs while the session is locked. |

Built-in keybinds: `A-Shift` next layout, `A-Tab` / `A-S-Tab` window switcher, `W-Return` terminal, `A-F4` close, `W-a` toggle maximize, `W-d` show desktop, `W-Left` / `W-Right` / `W-Up` / `W-Down` snap to that edge, `A-Space` client menu, and the volume and brightness keys via `pactl` and `brightnessctl`.

### mouse

`<default/>` restores the built-in mouse bindings. Without it, the first `<context>` clears them. A `<mousebind>` with the same context, modifiers, button, and event replaces the earlier one. An empty action list, or a single `None`, removes it.

| Option | Default | Effect |
| --- | --- | --- |
| `doubleClickTime` | `500` | Milliseconds between two clicks that count as a double-click. |
| `hideCursor` | `no` | `yes` hides the pointer after `hideCursorDelay` without movement. |
| `hideCursorDelay` | `5000` | Milliseconds before the pointer hides. |
| `context` | the list below | `name` is `Frame`, `Titlebar`, `Title`, `Border`, `Top`, `Bottom`, `Left`, `Right`, `TLCorner`, `TRCorner`, `BLCorner`, `BRCorner`, `Close`, `Maximize`, `Iconify`, `WindowMenu`, `Shade`, `AllDesktops`, `Client`, `Desktop`, `Root`, or `All`. |
| `mousebind` | | `button` is `Left`, `Middle`, `Right`, `Side`, `Extra`, with the same modifier prefixes as keys. `action` is `Press`, `Release`, `Click`, `DoubleClick`, `Drag`, or `Scroll`. Scroll uses `direction` `Up`, `Down`, `Left`, or `Right`. |

Built-in mouse bindings: drag a border with the left button to resize. Super or Alt with the left button moves, and with the right button resizes. The titlebar focuses and raises on press, opens the client menu on right-click, moves on drag, and maximizes on double-click. Scroll up on the titlebar shades. Scroll down unshades. The iconify, maximize, close, window-menu, shade, and all-desktops buttons run those actions. A press on the client focuses and raises. Right-click on the desktop opens the root menu. Scroll on the desktop changes workspace.

### libinput

Each `<device category="default">` matches that device name, or every device when the category is `default`. A category is used only when no category matches the device name. Fields that are omitted stay at the device default.

| Field | Effect |
| --- | --- |
| `naturalScroll` | `yes` or `no`. |
| `tap` | Tap-to-click. |
| `leftHanded` | Swaps the primary button. |
| `middleEmulation` | Emulates the middle button. |
| `accelSpeed` | From `-1` to `1`. |
| `scrollMethod` | `none`, `twofinger`, `edge`, or `onbutton`. |
| `accelProfile` | `flat` or `adaptive`. |

### windowRules

A `<windowRule>` needs `identifier` or `title` (globs) and at least one effect. `matchOnce="yes"` matches a single new window.

| Attribute | Effect |
| --- | --- |
| `serverDecoration` | `yes` or `no` forces server-side decorations for that window. |
| `skipTaskbar` | `yes` leaves the window out of the window switcher. |
| `fixedPosition` | `yes` keeps `place_window` from moving it. |
| `ignoreConfigureRequest` | **Not applied.** |
| child `<action>` | Runs when the window maps. The actions are the same as in [Actions](#actions). |

### outputs

One `<output>` per monitor. A later entry with the same `name` replaces the earlier one. The name match ignores case.

| Attribute | Default | Effect |
| --- | --- | --- |
| `name` | required | Connector name, such as `HDMI-A-1`. |
| `mode` | the preferred mode | `1920x1080`, `1920x1080@144`, or `1920x1080@59.94`. The refresh is in hertz. |
| `pos` | automatic | `x,y` in global logical pixels, such as `1920,0`. |
| `transform` | `normal` | `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, `flipped-270`. |
| `scale` | `1` | Fractional scale. A value at or below `0.1` is ignored. |
| `primary` | `no` | `yes` makes this the primary output. |
| `enable` | `yes` | `no` disables that output. |

### environment

`<var>`, `<env>`, and `<set>` set one variable. `name` is required. `value` is an attribute or the element text. `append="yes"` appends to the existing value. The variables are exported to the compositor and, on reconfigure, to the session bus.

### autostart

`<exec>`, `<command>`, `<run>`, and `<item>` start one program. The command is the `command` attribute or the element text. `delay` is milliseconds before it starts. The default is `0`.

### burnMyWindow

Top-level block enabling burn-my-window open/close animations. Also accepts `<burn-my-window>`, `<burnMyWindows>`, and `<burn-my-windows>`. Options may be passed as attributes or child elements (child elements win when both are present).

| Option | Default | Effect |
| --- | --- | --- |
| `enable-on-open` | `no` | `yes`/`no` toggle for window open animations (aliases `enableOnOpen`, `enable_on_open`). |
| `enable-on-close` | `no` | `yes`/`no` toggle for window close animations (aliases `enableOnClose`, `enable_on_close`). |
| `theme` | `fire` | Animation theme name. Supported: `fire` (smooth fire), `doom-fire` (pixelated `fire`; aliases `doom_fire`, `doomfire`), `rgbwarp` (aliases `rgb-warp`, `rgb_warp`), `incinerate`, `matrix`, `glide`, `broken-glass` (aliases `broken_glass`, `brokenglass`), `apparition`, and `aperture-panels` (aliases `aperture_panels`, `aperturepanels`). Unknown values keep the current theme and log a warning. |
| `duration` | `600` | Animation duration in milliseconds (optional `ms` suffix, clamped to `10000`). `0` disables playing the animation. |

```xml
<burnMyWindow>
  <enable-on-open>no</enable-on-open>
  <enable-on-close>no</enable-on-close>
  <theme>fire</theme>
  <duration>600</duration>
</burnMyWindow>
```

<table>
  <tr>
    <td align="center" width="33%"><img src="docs/animations/fire.gif" alt="fire" width="100%" /><br /><code>fire</code></td>
    <td align="center" width="33%"><img src="docs/animations/doom-fire.gif" alt="doom-fire" width="100%" /><br /><code>doom-fire</code></td>
    <td align="center" width="33%"><img src="docs/animations/rgbwarp.gif" alt="rgbwarp" width="100%" /><br /><code>rgbwarp</code></td>
  </tr>
  <tr>
    <td align="center" width="33%"><img src="docs/animations/incinerate.gif" alt="incinerate" width="100%" /><br /><code>incinerate</code></td>
    <td align="center" width="33%"><img src="docs/animations/matrix.gif" alt="matrix" width="100%" /><br /><code>matrix</code></td>
    <td align="center" width="33%"><img src="docs/animations/glide.gif" alt="glide" width="100%" /><br /><code>glide</code></td>
  </tr>
  <tr>
    <td align="center" width="33%"><img src="docs/animations/broken-glass.gif" alt="broken-glass" width="100%" /><br /><code>broken-glass</code></td>
    <td align="center" width="33%"><img src="docs/animations/apparition.gif" alt="apparition" width="100%" /><br /><code>apparition</code></td>
    <td align="center" width="33%"><img src="docs/animations/aperture-panels.gif" alt="aperture-panels" width="100%" /><br /><code>aperture-panels</code></td>
  </tr>
</table>

### dockapps

Optional top-level `<dockapps>` block (also accepts `<dockApps>` and `<dock-apps>`) loading Window Maker-style square applet modules (`gefach-dockapp-<name>.so`) in the compositor's runtime on a shared `mpsc` worker pool. Each module must match Gefach's exact version and is also packaged separately on AUR as `gefach-dockapp-<name>`.

| Option | Default | Description |
| --- | --- | --- |
| `enabled` | `no` | Enables loading dockapps (`yes` automatically when `<dockapp>` entries are listed without an explicit `enabled`). |
| `size` | `64` | Square pixel size of each dockapp tile (clamped to `24..=256`). |
| `position` | `right-center` | Initial dock anchor (one of 20 positions: 4 midpoints `top-center`, `bottom-center`, `left-center`, `right-center`; 8 quarter/three-quarter points `{top,bottom,left,right}-{quarter,three-quarters}`; 8 corner points `{top,bottom,left,right}-{start,end}`). |
| `output` | primary | Target output name. |
| `resistance` | `0` | Extra margin beyond the dock size. With reserving modes (`reserve`, `reserve-below-fullscreen`, `reserve-below-focused-fullscreen`) this reserves `size + resistance` along the dock edge and adds `resistance` to `screenEdgeStrength` on that edge. |
| `gap` | `0` | Pixel spacing between dockapp tiles. |
| `behavior` | `reserve` | `reserve` keeps the edge free and moves windows out of it. `reserve-below-fullscreen` keeps reserving space but drops below windows whenever a fullscreen window is open on that monitor. `reserve-below-focused-fullscreen` keeps reserving space and drops below windows only while a fullscreen window on that monitor is focused. `below` paints the dock under windows and does not reserve space. `above` paints the dock over windows and does not reserve space. Also accepted: `resist`, `resize`, `windows`, `default`; `below-fullscreen`, `under-fullscreen`, `fullscreen-below`, `reserve-under-fullscreen`; `below-focused-fullscreen`, `under-focused-fullscreen`, `focused-fullscreen-below`, `reserve-under-focused-fullscreen`, `reserve-below-active-fullscreen`, `below-active-fullscreen`; `under`, `bottom`; `over`, `top`. |

Use `<dock>` sub-tags inside `<dockapps>` to configure multiple dock panels; each `<dock>` inherits outer attributes (`size`, `position`, `output`, `resistance`, `gap`, `behavior`) and may override any of them. Two docks cannot share the same position on the same output: the second dock in config order is hidden with a warning log.

Drag a dock with the left mouse button (past the drag threshold), the middle mouse button, or `Alt`/`Super` + left button to move it across edges and monitors. Dragging reuses the window `snap_overlay` preview. If the hovered slot is occupied by another dock, the overlay snaps to the nearest free position instead. With reserving modes (`reserve`, `reserve-below-fullscreen`, `reserve-below-focused-fullscreen`), releasing shifts floating, tiled, and maximized windows to clear the dock's reserved edge, including a window stacked on one that moved. `behavior="below"` and `behavior="above"` leave window geometry alone. Runtime dock moves are not persisted to the next session.

Dockapp text follows `<core><language>`, or `LANG` when that is empty.

Available modules:

<table>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfclock.gif" alt="gfclock" width="128" /><br /><code>gfclock</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfsystemtray.gif" alt="gfsystemtray" width="128" /><br /><code>gfsystemtray</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gflayout.gif" alt="gflayout" width="128" /><br /><code>gflayout</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfmix-volume.gif" alt="gfmix-volume" width="128" /><br /><code>gfmix type="volume"</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfmix-microphone.gif" alt="gfmix-microphone" width="128" /><br /><code>gfmix type="microphone"</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfeyes-default.gif" alt="gfeyes-default" width="128" /><br /><code>gfeyes</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfeyes-furry-girl.gif" alt="gfeyes-furry-girl" width="128" /><br /><code>gfeyes theme="furry-girl"</code><br /><a href="https://github.com/BlucherSKK/Gefach/tree/main/data/eyes/furry-girl">download from GitHub</a></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfscreensaver-gears.gif" alt="gfscreensaver-gears" width="128" /><br /><code>gfscreensaver style="gears"</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfscreensaver-donut.gif" alt="gfscreensaver-donut" width="128" /><br /><code>gfscreensaver style="donut"</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfscreensaver-snow.gif" alt="gfscreensaver-snow" width="128" /><br /><code>gfscreensaver style="snow"</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-net-load.gif" alt="gfinfo-net-load" width="128" /><br /><code>gfinfo net-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-cpu-temp.gif" alt="gfinfo-cpu-temp" width="128" /><br /><code>gfinfo cpu-temp</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-cpu-temp-f.gif" alt="gfinfo-cpu-temp-f" width="128" /><br /><code>gfinfo cpu-temp °F</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-gpu-temp.gif" alt="gfinfo-gpu-temp" width="128" /><br /><code>gfinfo gpu-temp</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-gpu-temp-f.gif" alt="gfinfo-gpu-temp-f" width="128" /><br /><code>gfinfo gpu-temp °F</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-cpu-load.gif" alt="gfinfo-cpu-load" width="128" /><br /><code>gfinfo cpu-load</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-gpu-load.gif" alt="gfinfo-gpu-load" width="128" /><br /><code>gfinfo gpu-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-ram-load.gif" alt="gfinfo-ram-load" width="128" /><br /><code>gfinfo ram-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-vram-load.gif" alt="gfinfo-vram-load" width="128" /><br /><code>gfinfo vram-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-sandwich.gif" alt="gfinfo-sandwich" width="128" /><br /><code>gfinfo sandwich</code></td>
  </tr>
</table>

- `gfclock` — `wmclock`-style 7-segment LCD clock and calendar card (`format="24h|12h"`, click toggles 24h/12h). The day number sits vertically centered on the left. The month is above the weekday on the right.
- `gfsystemtray` — `wmsystemtray`-style SNI system tray on the same flat background and inset bevel as the other dockapps. Up to four icons sit in a 2×2 grid; further items are clipped. Icons follow Waybar's tray: `IconName` (an absolute file, then `IconThemePath`, then the icon theme), otherwise the largest `IconPixmap`, with an overlay in the corner. `Status=Passive` is hidden. A failed property read keeps the last icon while that service still owns its bus name, and a name that only briefly leaves the watcher stays for a few polls. A click activates the icon under the pointer.
- `gfinfo` — one trace in the `wmifinfo` well. `metric` (or the same name in `interface`) is `net-load` (default: receive rises from the center, transmit falls from it; a NIC name in `interface` and a click cycle interfaces), `cpu-temp`, `gpu-temp`, `cpu-load`, `gpu-load`, `ram-load`, or `vram-load`. The header is that name. The other metrics rise from the bottom. Loads use 0–100. Temperatures use Celsius by default (`unit="c"`); `unit="f"` shows Fahrenheit. Sandwich mode (`mode="sandwich"`, `sandwich="yes"`, `metric="all"`, or a comma-separated list like `metric="cpu-load,ram-load,gpu-temp"`) keeps all selected metrics updating while displaying only the current one: right-click advances to the next metric, left-click returns to the previous metric, and scrolling cycles network interfaces while `net-load` is active.
- `gfeyes` — `wmeyes`-style cursor-tracking eyes with periodic blinking. `theme="name"` loads a directory, the same way a cursor theme is a directory: `~/.local/share/gefach/eyes/<name>/`, `~/.config/gefach/eyes/<name>/`, then `gefach/eyes/<name>/` under `XDG_DATA_DIRS`. The directory holds `theme.xml`. `<background color>` is the flat color under the pupils. Each `<eye pupil size>` names that eye's PNG and a `<curve rest>` of `<point x y>` entries. The pupil rests at `rest` (0..1 along the path) and slides toward the end the pointer is looking along. `<top file>` is the layer above the pupils, clear in the eye sockets. `<frames>` lists the animation. Each `<frame file delay>` replaces that top layer for `delay` milliseconds; a missing delay is 80. The list can be longer than three frames. Until the animation starts, the tile is the color, the pupils, and the top layer. `every` (also `interval` and `frequency`) is how many seconds that lasts before the frames play once. The default is 15. `0` or `off` waits for a click. A click starts the same play. `default` keeps the built-in eyes, which ignore `every`. A directory that still has `animation.gif`, an `<arc>` on each eye, and `mask.svg` plays the older way: the GIF sits under the pupils and the mask covers them. `data/eyes/furry-girl/` is the theme shipped in the repository — download it from [GitHub](https://github.com/BlucherSKK/Gefach/tree/main/data/eyes/furry-girl). See [Custom gfeyes styles](docs/gfeyes-styles.md) for creating color styles and picture themes.
- `gfscreensaver` (alias `gfsreensaver`) — `wmxss`-style runtime-rendered mini screensaver (`style="gears|donut|snow"`, left-click cycles styles, right-click pauses). `gears` draws three extruded gears with thickness and lighting.
- `gfmix` — `wmix`-style rotary knob and segmented LED meter using `wpctl`/`pactl`/`amixer`. `type="volume"` (default) controls the default output sink; `type="microphone"` controls the default input source and shows `MIC` (Russian: `МИКРО`) above the knob instead of `VOL`. `step="5"`, scroll adjusts the level, right-click or header click toggles mute.
- `gflayout` — keyboard layout indicator following the layout IPC socket (`socket="..."`, otherwise `GEFACH_LAYOUT_SOCKET`, `XDG_RUNTIME_DIR/gefach-layout.sock`, or `/tmp/gefach-layout-<uid>.sock`). It shows the active layout short code (up to four characters) in a dark well and `CAPS` / `NUM` footer labels that light amber while Caps Lock / Num Lock are active (dim otherwise). Left-click asks for the next layout, right-click for the previous one, and scrolling also cycles. The layout IPC JSON line includes `"capslock": true|false` and `"numlock": true|false`; changes to either lock are broadcast immediately.

```xml
<dockapps enabled="yes" size="64" resistance="8" gap="2">
  <dock position="right-center" behavior="reserve-below-fullscreen">
    <dockapp name="gfclock" format="24h" />
    <dockapp name="gfsystemtray" />
    <dockapp name="gfinfo" mode="sandwich" />
  </dock>
  <dock position="left-center" behavior="reserve-below-focused-fullscreen">
    <dockapp name="gfeyes" />
    <dockapp name="gfscreensaver" style="gears" />
    <dockapp name="gfmix" step="5" />
    <dockapp name="gflayout" />
  </dock>
</dockapps>
```

## Theme

Gefach reads `openbox-3/themerc` (or `gefach/themerc`) for `<theme><name>`. The name `default` loads no theme file and no `themerc-override`. Every value stays at the built-in default, and `<overwrite>` is what changes them. Each line is `name: value`. A Gefach name sets that object directly. An Openbox-only name fills the Gefach objects in the table below, and only when that Gefach name is not already set. The first Openbox key that fills a name wins. A later line that uses the Gefach name replaces it.

`<theme><overwrite>` is applied after the theme file and after `themerc-override`. Each `<item>` sets one Gefach name and does not follow the Openbox aliases. `name` is the Gefach object. The value is the element text or the `value` attribute. An unknown name is ignored.

```xml
<theme>
  <name>default</name>
  <overwrite>
    <item name="window.active.border" type="color" color="#5e81ac" />
    <item name="window.inactive.border" type="sidecolor" color-up="#4c566a" color-down="#2e3440" color-left="#3b4252" color-right="#3b4252" />
    <item name="dockapp.border" type="texture" texture="/path/to/border.png" />
    <item name="osd.border.color">#4b4c65</item>
    <item name="osd.border.width" value="1" />
  </overwrite>
</theme>
```

For `window.active.border`, `window.inactive.border`, and `dockapp.border`, `<item>` accepts `type="color|texture|sidecolor"`, `color="hex|css-name"` (skipped when `type="texture"`), `texture="unixpath|base64(png)"`, and `color-up`/`color-down`/`color-left`/`color-right`. For `type="texture"`, PNGs larger than `3 * border_width` in both dimensions use the 4 corners and slice straight edges into repeating strips; textures between `border_width` and `3 * border_width` tile a centered `border_width × border_width` square; textures smaller than `border_width` crop to a centered square and fill with deterministic scrambling.

Color values are `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent`, or a CSS color name such as `red`, `blue`, `cyan`, `magenta`, `orange`, `purple`, `navy`, `teal`, `lime`, `gray`/`grey`. Letter case does not matter, and spaces, hyphens and underscores are ignored (`dark cyan` and `dark-cyan` are `darkcyan`). `green` is `#008000` and `lime` is `#00ff00`, as in CSS. Integers below the minimum in the table are raised to that minimum. `left`, `center`, and `right` are the text alignment. A background value that contains `splitvertical` is a split gradient, one that contains `vertical` is a vertical gradient, and any other text is a solid color.

| Gefach name | Value | Openbox-3 source, when the Gefach name is absent |
| --- | --- | --- |
| `border.width` | integer ≥ 0 | `borderWidth` |
| `window.active.border` | color / texture / sidecolor | `window.active.border.color`, then `border.color` |
| `window.inactive.border` | color / texture / sidecolor | `window.inactive.border.color`, then `border.color` |
| `window.active.title.bg.color` | color | |
| `window.inactive.title.bg.color` | color | |
| `window.active.title.bg` | gradient | |
| `window.inactive.title.bg` | gradient | |
| `window.*.title.bg` | gradient, both windows | |
| `window.active.title.bg.colorTo` | color | |
| `window.inactive.title.bg.colorTo` | color | |
| `window.active.title.bg.color.splitTo` | color | |
| `window.inactive.title.bg.color.splitTo` | color | |
| `window.active.title.bg.colorTo.splitTo` | color | |
| `window.inactive.title.bg.colorTo.splitTo` | color | |
| `window.active.label.text.color` | color | |
| `window.inactive.label.text.color` | color | |
| `window.label.text.justify` | `left`, `center`, `right` | |
| `window.titlebar.padding.width` | integer ≥ 0 | `padding.width` |
| `window.titlebar.padding.height` | integer ≥ 0 | |
| `window.button.width` | integer ≥ 12 | |
| `window.button.height` | integer ≥ 12 | |
| `window.button.spacing` | integer ≥ 0 | |
| `window.button.hover.bg.color` | color | |
| `window.button.hover.bg.corner-radius` | integer ≥ 0 | |
| `window.active.button.unpressed.image.color` | color | |
| `window.inactive.button.unpressed.image.color` | color | |
| `window.active.button.NAME.unpressed.image.color` | color | `NAME` is `icon`/`menu`/`windowmenu`, `iconify`/`minimize`, `max`/`maximize`, `close`, `shade`, `alldesktops`/`omnipresent` |
| `window.inactive.button.NAME.unpressed.image.color` | color | same `NAME` values |
| `window.active.shadow.size` | integer ≥ 0 | |
| `window.inactive.shadow.size` | integer ≥ 0 | |
| `window.active.shadow.color` | color | |
| `window.inactive.shadow.color` | color | |
| `window.active.indicator.toggled-keybind.color` | color | |
| `menu.overlap.x` | integer | |
| `menu.overlap.y` | integer | |
| `menu.width.min` | integer ≥ 20 | |
| `menu.width.max` | integer ≥ minimum width | |
| `menu.border.width` | integer ≥ 0 | |
| `menu.border.color` | color | `menu.title.bg.border.color`, then `border.color` |
| `menu.items.bg.color` | color | |
| `menu.items.text.color` | color | |
| `menu.items.active.bg.color` | color | |
| `menu.items.active.text.color` | color | |
| `menu.items.padding.x` | integer ≥ 0 | |
| `menu.items.padding.y` | integer ≥ 0 | |
| `menu.separator.width` | integer ≥ 1 | |
| `menu.separator.padding.width` | integer ≥ 0 | |
| `menu.separator.padding.height` | integer ≥ 0 | |
| `menu.separator.color` | color | |
| `menu.title.bg.color` | color | |
| `menu.title.text.color` | color | |
| `menu.title.text.justify` | `left`, `center`, `right` | |
| `osd.bg.color` | color | `window.active.title.bg.color` |
| `osd.border.color` | color | `window.active.border.color`, then `border.color` |
| `osd.border.width` | integer ≥ 0 | `border.width`, `borderWidth` |
| `osd.label.text.color` | color | `window.active.label.text.color` |
| `osd.hilight.bg.color` | color | `menu.items.active.bg.color` |
| `osd.unhilight.bg.color` | color | `menu.items.bg.color` |
| `osd.window-switcher.style-classic.width` | integer ≥ 200 | |
| `osd.window-switcher.style-classic.padding` | integer ≥ 0 | |
| `osd.window-switcher.style-classic.item.active.bg.color` | color | same field as `osd.hilight.bg.color` |
| `osd.window-switcher.style-classic.item.active.border.color` | color | `menu.items.active.bg.border.color` |
| `osd.window-switcher.style-classic.item.active.border.width` | integer ≥ 0 | |
| `osd.workspace-switcher.boxes.width` | integer ≥ 8 | |
| `osd.workspace-switcher.boxes.height` | integer ≥ 8 | |
| `osd.workspace-switcher.boxes.border.width` | integer ≥ 0 | |
| `snapping.overlay.region.bg.color` | color | |
| `snapping.overlay.edge.bg.color` | color | |
| `snapping.overlay.region.border.width` | integer ≥ 0 | |
| `snapping.overlay.edge.border.width` | integer ≥ 0 | |
| `snapping.overlay.region.border.color` | color | |
| `snapping.overlay.edge.border.color` | color | |
| `dockapp.border` | color / texture / sidecolor | `window.active.border`, then `window.active.border.color`, then `border.color` |
| `dockapp.border.width` | integer ≥ 0 | `border.width`, `borderWidth` |
| `dockapp.bg.color` | color | `window.active.title.bg.color` |
| `dockapp.font.color` | color | `window.active.label.text.color` |
| `dockapp.font.name` | font family | `<font place="DockApp">` / active window font |
| `dockapp.font.size` | float `6..=128` | `<font place="DockApp">` / active window font size |

`osd.hilight.bg.color` and `osd.window-switcher.style-classic.item.active.bg.color` are one color. On Breeze-Dark the switcher frame comes from `border.color` (`#000000`) and the selected-row frame from `menu.items.active.bg.border.color` (`#4b4c65`). When a theme has neither an OSD color nor one of these sources, the OSD frame still falls back to the active title text color.

## Window switcher

`<windowSwitcher>` in `rc.xml` controls `NextWindow` and `PreviousWindow`. Each field is an attribute of `<windowSwitcher>` or a child element with the same name. Booleans accept `yes`/`true`/`on`/`1` and `no`/`false`/`off`/`0`.

```xml
<windowSwitcher preview="yes" outlines="yes" unshade="yes" order="focus">
  <osd show="yes" style="classic" output="all" fontSize="18" />
</windowSwitcher>
```

| Field | Default | Values |
| --- | --- | --- |
| `preview` | `yes` | `yes`, `no` |
| `outlines` | `yes` | `yes`, `no` |
| `unshade` | `yes` | `yes`, `no` |
| `order` | `focus` | `focus`, `age` |
| `show` | `yes` | `yes`, `no` |
| `osd style` | `classic` | `classic`, `thumbnail` |
| `osd output` | `all` | `all`, `cursor`, `focused`, `primary`, or an output name |
| `osd fontSize` | the OSD font | number ≥ 6, size in pixels |

`preview="yes"` raises the highlighted window, unminimizes it, and gives it keyboard focus while the cycle is open. Releasing the cycle without choosing restores focus, stacking, shade, and minimize. `preview="no"` only moves the highlight in the OSD.

`outlines="yes"` draws a frame around the highlighted window on every monitor the window crosses. The frame is independent of `show` and `output`. `outlines="no"` draws no frame.

`unshade="yes"` rolls a shaded window down while it is highlighted. Choosing it leaves it unshaded. Cancelling the cycle shades it again. `NextWindowImmediate` and `PreviousWindowImmediate` also leave the chosen window unshaded when this is `yes`. They do not open the OSD and do not use `preview`.

`order="focus"` lists windows by focus history. Windows that were never focused follow, newest stacking position first. The first step moves to the previously focused window. `order="age"` lists windows by creation order, and the first step moves to the next one after the focused window. Both lists are the current workspace and skip windows with `skipTaskbar`. Minimized windows stay in the list.

`show="no"`, on `<windowSwitcher>` or on `<osd>`, hides the OSD. The cycle still runs.

`style="classic"` is a vertical list of window titles. Each row draws the application icon on the left. The name comes from the window icon, the app id, and the `Icon=` field of the `.desktop` file. It is looked up in `<theme><icon>`. With no theme set, the GTK icon theme is used, then hicolor. `org.mozilla.firefox` also tries `firefox`. A blank client image does not take the icon slot. A missing icon uses `<fallbackAppIcon>` (default `gefach`). When that name is also missing, the row has no icon. The gap between the icon and the title is half the icon size. The icon size is the line height of the OSD font.

`fontSize` on `<osd>` or on `<windowSwitcher>` sets that font in pixels and wins over a plain `<font>` and over `<font place="osd">`. A child `<fontSize>` element is also accepted. Without `fontSize`, the OSD font size plus 2 is used.

`style="thumbnail"` is a grid of up to four columns. Each cell shows the window's surface, scaled into a 160×96 well, with the title underneath. `style` is read only from `<osd>`. Any value other than `thumbnail` is `classic`. Any `order` other than `age` is `focus`.

`output` chooses which monitors draw the OSD:

- `all` draws it on every monitor.
- `cursor`, `pointer`, and `mouse` draw it on the monitor under the pointer. If the pointer is on no monitor, the primary monitor is used.
- `focused` and `active` draw it on the monitor of the focused window.
- `primary` draws it on the primary monitor.
- Any other text is an output name, matched without case. An unknown name falls back to the primary monitor.

`output` may sit on `<windowSwitcher>` or on `<osd>`. The cycle stays open while Alt or Super, whichever opened it, remains held.

## Actions

Actions are the commands in `<keybind>`, `<mousebind>`, and menu items. A window action uses the window from the pointer or the menu item. If that is missing, it uses the focused window. Each parameter is either an attribute or a child element with the same name.

### MoveToCenter

`MoveToCenter` places the window in the middle of one monitor. A maximized, snapped, or fullscreen window first returns to the floating size it had before that state.

The `outputs` value is a list separated by spaces or commas:

- An output name, such as `HDMI-A-1`, selects that monitor. A name that matches no enabled output is skipped.
- `cursor` moves the pointer to the center of the window. When no output name is present, it also selects the monitor under the pointer.
- `nocursor` leaves the pointer where it is and does not select the pointer's monitor.
- `focus` gives the window keyboard focus. When no output name is present and `cursor` is not selecting a monitor, it selects the monitor of the focused window.
- `nofocus` does not change focus and does not select the focused monitor.

The last copy of a keyword wins. Those four words are reserved, so an output with one of those names cannot be selected by this parameter. A named monitor wins over `cursor` and `focus`. `cursor` wins over `focus` when both would choose a monitor. With `outputs` omitted, the window stays on the monitor that already contains it, the pointer does not move, and the window is focused. If that monitor cannot be found, Gefach uses the monitor under the pointer, then the primary monitor.

```xml
<keybind key="W-c">
  <action name="MoveToCenter" outputs="HDMI-A-1 cursor nofocus" />
</keybind>
```

### Window

- `Close` asks the client to close. `Kill` does the same `send_close`. It does not destroy the client.
- `Focus` focuses the window and switches to its workspace when needed. `Unfocus` clears focus. `Raise` and `Lower` change stacking order.
- `Iconify` minimizes the window and focuses the next visible window on the current workspace.
- `Move` starts an interactive move. `Resize` starts an interactive resize from the border under the pointer, or from the corner nearest the pointer.
- `MoveTo` sets the client origin to `x` and `y`. `MoveRelative` adds `x` and `y` to that origin.
- `ResizeTo` sets the client size to `width` and `height`. A missing side keeps its current size. `ResizeRelative` shifts the edges by `left`, `right`, `top`, and `bottom`. The client stays at least 100 by 60.
- `MoveToEdge` moves the window against one side of the usable area under the pointer. `direction` is `left`, `right`, `up`/`top`, or `down`/`bottom`.
- `MoveToCursor` places the window center on the pointer.
- `MoveToOutput` moves the window to the center of another monitor without resizing it. `output` is a monitor name. Without a name, `direction` is `left`/`prev`/`previous` or anything else, which means the next monitor in list order. `wrap="yes"` wraps at the ends.
- `FitToOutput` shrinks the window until it fits the usable area under the pointer and clamps it inside that area.
- `AutoPlace` runs placement again. `policy` is `cascade`, `center`, `automatic`, or `cursor`. The configured policy is restored afterwards.
- `Maximize`, `UnMaximize`, and `ToggleMaximize` take `direction`: `both` (default), `horizontal`, or `vertical`.
- `ToggleFullscreen`, `SetFullscreen`, and `UnsetFullscreen` cover the whole output. Fullscreen hides server-side decorations.
- `Shade`, `Unshade`, and `ToggleShade` roll the window up to its titlebar.
- `ToggleDecorations` flips server-side decorations. `SetDecorations` turns them off when `decorations` is `none` and on for any other value.
- `ToggleAlwaysOnTop`, `ToggleAlwaysOnBottom`, and `ToggleOmnipresent` toggle the top layer, the bottom layer, and visibility on every workspace.
- `SnapToEdge` and `ToggleSnapToEdge` snap to `direction`: `left`, `right`, `up`/`top`, `down`/`bottom`, or a corner such as `top-left`. `combine="yes"` merges the new edge with the current snap. Neither action unsnaps. `UnSnap` clears maximize and snap and restores the saved geometry.
- `SnapToRegion` and `ToggleSnapToRegion` size the window to a `<region name="...">` from `rc.xml`. The region is found by `region`. Neither action unsnaps.
- `SendToDesktop` moves the window to another workspace. `to` is `left`/`prev`/`previous`, `right`/`next`, `current`, `last`, a 1-based number, or a workspace name. `follow` switches there too (default yes). `wrap` wraps at the ends (default yes).
- `NextWindow` and `PreviousWindow` open the window switcher and step through windows on the current workspace, including minimized ones. The cycle stays up while Alt or Super, whichever opened it, is held. `NextWindowImmediate` and `PreviousWindowImmediate` activate the next or previous window without the switcher.

`GrowToEdge` and `ShrinkToEdge` are accepted in the config and do nothing.

### Session, desktops, and input

- `None` does nothing. `Debug` writes outputs, views, the workspace, and the pointer position to the log.
- `Execute` runs `command` (or `execute`) asynchronously. `Exit` stops the compositor. `Reconfigure` reloads configuration, exports `<environment>` variables to the D-Bus/`systemd --user` activation environment, and posts a desktop notification (`org.freedesktop.Notifications`). `ShowMenu` opens `menu` (default `root-menu`). `atCursor` defaults to yes.
- `GoToDesktop` switches workspace. `to` and `wrap` use the same values as `SendToDesktop`.
- `ToggleShowDesktop` minimizes every visible window on the current workspace. The next call restores that set.
- `FocusOutput` moves the pointer to the center of a monitor. `MoveToOutput` uses the same `output`, `direction`, and `wrap` fields, but moves the focused or target window.
- `ToggleKeybinds` ignores keybinds until it is run again. `ToggleKeybinds` itself still runs while they are ignored.
- `WarpCursor` moves the pointer to absolute logical `x` and `y`. The `to` value is ignored. `HideCursor` hides the pointer until it moves.
- `NextLayout`, `PreviousLayout` (`PrevLayout` is the same), and `SetLayout` change the keyboard layout. `SetLayout` reads `layout` or `to`.
- `If` evaluates `<query>` (`<identifier>` and `<title>` globs, `<shaded>` and `<maximized>` booleans, where `maximized` also matches fullscreen) against the target window, running `<then>` when all specified conditions match (or when `<query>` is empty) and `<else>` otherwise. `ForEach` runs its nested actions, or the actions inside `<then>`, once for every window.

`VirtualOutputAdd` and `VirtualOutputRemove` are accepted in the config and do nothing.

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
