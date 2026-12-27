# Gefach 0.1.0

0.1.0 is the first near-stable release of Gefach. The compositor is usable as a daily stacking desktop: it starts from a display manager or a TTY, reads one XML config, draws its own window frames, and talks to a panel. It is still young, so treat the config names and the smaller actions as something that can still move.

Gefach takes its configuration habits from Openbox and leaves the X11 window manager behind. It is a Wayland compositor written in Rust, with its own Wayland, DRM, GBM, EGL, and GLES2 path.

## What is not Openbox

- **Wayland, not X11.** Clients speak Wayland. There is no X server in the stack and no dependency on `libxkbcommon`, `xkb-data`, or `pixman`.
- **Keyboard maps are built in.** Layouts `us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, and `by` are generated in memory. `Alt+Shift` changes layout when the modifiers are released, and `Alt+Shift+Tab` does not also change the layout. A keybind such as `W-a` matches on every layout.
- **One config file.** `rc.xml` holds the environment, autostart commands, monitors, keyboard layouts, keybinds, mousebinds, menus are still `menu.xml`, and the theme name. Openbox splits environment and autostart into separate files and does not describe monitors at all.
- **A layout socket for Waybar.** On connect, and on every layout change, Gefach writes one JSON line to `$XDG_RUNTIME_DIR/gefach-layout.sock`. The panel can show the layout and send `next`, `prev`, or `set`.
- **Openbox themes, plus a way to ignore them.** A theme name loads `openbox-3/themerc`. Openbox color keys fill the matching Gefach colors, including the window-switcher frame, so a theme like Breeze-Dark does not leave that frame white. The name `default` loads nothing: built-in colors stay, and `<overwrite>` in `rc.xml` sets each Gefach color by name. Colors accept `#rrggbb` and CSS names such as `cyan` or `dark cyan`.
- **A window switcher.** `NextWindow` keeps an on-screen list while Alt or Super is held. The classic list draws each application's icon, or `fallbackAppIcon` when the icon theme has none. The thumbnail style shows the window itself. The list can follow focus order or creation order, and it can be limited to one monitor.
- **`MoveToCenter`.** The action centers a window on a named monitor, on the monitor under the pointer, or on the focused monitor, and can move the pointer and focus with `cursor`/`nocursor` and `focus`/`nofocus`.
- **First-run setup.** `install.sh` can ask for the primary monitor, up to four layouts, and a layout shortcut, then write `rc.xml`. Openbox has no installer step like that.
- **Desktop protocols Openbox never had.** Layer shell for panels, output management, screencopy and portal capture, server-side decorations that honor `decoration=none`, and a clipboard that delivers selections.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins`.
