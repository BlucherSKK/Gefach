<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Other languages

[Русский](README.ru.md) · [Deutsch](README.de.md)

# Gefach

Lightweight pure-Rust Wayland stacking compositor built on a **custom Wayland + DRM/GBM/EGL/GLES2 stack** (zero `libxkbcommon` / `xkb-data`, zero `pixman`), with inline `<environment>` and `<autostart>` blocks in `rc.xml`, declarative keyboard layout switching, and a Waybar-ready Unix domain socket.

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
- **Multi-monitor DRM/KMS, Winit & Headless backends**, server-side decorations, window snapping/rules, Openbox-compatible menus, `gefnag` notification/prompt tool, and `zwlr_output_manager_v1` / `zwlr_screencopy_manager_v1` / `zwlr_layer_shell_v1`.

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
- Installs `gefach`, `gefnag`, `gefach-sensible-terminal`, and `gefach-config-wizard`, desktop/portal/systemd files, and icons.
- Installs system defaults to `/etc/xdg/gefach/` and copies default `rc.xml`, `menu.xml`, and `themerc-override` into `~/.config/gefach/` on first install. On upgrades (if any user config file already exists), auto-generation and the setup wizard are skipped automatically so your settings are never overwritten (use `--force-config` to override).
- On fresh installs, runs the interactive archinstall-style `gefach-config-wizard` wizard:
  1. Detects preferred monitor resolutions via `wlr-randr` (or DRM sysfs fallback) and asks you to pick the `primary` monitor by number.
  2. Opens a keyboard layout menu (`+ Add layout`, `- Remove layout`, `Done`) with up to 4 built-in layouts (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Lets you choose a layout switch shortcut from popular presets (or **Configure later**).
- On first start, `gefach` also automatically seeds `~/.config/gefach/` if missing.

Options: `--user-only`, `--force-config`, `--no-wizard`.

## Theme

Gefach reads `openbox-3/themerc` (or `gefach/themerc`) for `<theme><name>`. The name `default` loads no theme file and no `themerc-override`. Every value stays at the built-in default, and `<overwrite>` is what changes them. Each line is `name: value`. A Gefach name sets that object directly. An Openbox-only name fills the Gefach objects in the table below, and only when that Gefach name is not already set. The first Openbox key that fills a name wins. A later line that uses the Gefach name replaces it.

`<theme><overwrite>` is applied after the theme file and after `themerc-override`. Each `<item>` sets one Gefach name and does not follow the Openbox aliases. `name` is the Gefach object. The value is the element text or the `value` attribute. An unknown name is ignored.

```xml
<theme>
  <name>default</name>
  <overwrite>
    <item name="osd.border.color">#4b4c65</item>
    <item name="osd.border.width" value="1" />
  </overwrite>
</theme>
```

Color values are `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent`, or a CSS color name such as `red`, `blue`, `cyan`, `magenta`, `orange`, `purple`, `navy`, `teal`, `lime`, `gray`/`grey`. Letter case does not matter, and spaces, hyphens and underscores are ignored (`dark cyan` and `dark-cyan` are `darkcyan`). `green` is `#008000` and `lime` is `#00ff00`, as in CSS. Integers below the minimum in the table are raised to that minimum. `left`, `center`, and `right` are the text alignment. A background value that contains `splitvertical` is a split gradient, one that contains `vertical` is a vertical gradient, and any other text is a solid color.

| Gefach name | Value | Openbox-3 source, when the Gefach name is absent |
| --- | --- | --- |
| `border.width` | integer ≥ 0 | `borderWidth` |
| `window.active.border.color` | color | `border.color` |
| `window.inactive.border.color` | color | `border.color` |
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
- `Execute` runs `command` (or `execute`) asynchronously. `Exit` stops the compositor. `Reconfigure` reloads configuration. `ShowMenu` opens `menu` (default `root-menu`). `atCursor` defaults to yes.
- `GoToDesktop` switches workspace. `to` and `wrap` use the same values as `SendToDesktop`.
- `ToggleShowDesktop` minimizes every visible window on the current workspace. The next call restores that set.
- `FocusOutput` moves the pointer to the center of a monitor. `MoveToOutput` uses the same `output`, `direction`, and `wrap` fields, but moves the focused or target window.
- `ToggleKeybinds` ignores keybinds until it is run again. `ToggleKeybinds` itself still runs while they are ignored.
- `WarpCursor` moves the pointer to absolute logical `x` and `y`. The `to` value is ignored. `HideCursor` hides the pointer until it moves.
- `NextLayout`, `PreviousLayout` (`PrevLayout` is the same), and `SetLayout` change the keyboard layout. `SetLayout` reads `layout` or `to`.
- `If` always runs the actions inside `<then>`. The condition is not evaluated, and `<else>` is ignored. `ForEach` runs its nested actions, or the actions inside `<then>`, once for every window.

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
