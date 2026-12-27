# Gefach 1.0.0

1.0.0 is the first stable release. 0.1.0 was the near-stable cut. The 0.1 line after it is the session this tag ships. Nothing in the compositor changed past 0.1.11: this tag is that desktop, called stable. An `rc.xml` from the 0.1 releases loads the same way it did on 0.1.11.

Log in from ly or another display manager, or start it from a TTY. The session is a stacking desktop: frames, a panel, layouts, and both Wayland and X11 clients.

## The desktop

- Wayland compositor in Rust, with its own Wayland, DRM/GBM/EGL/GLES2, and xkb path. No `libxkbcommon`, `xkb-data`, or `pixman`.
- One `rc.xml` for environment, autostart, monitors, layouts, keybinds, and mousebinds. Menus stay in `menu.xml`. An Openbox `themerc` fills the matching Gefach colors, so a theme such as Breeze-Dark does not leave the window switcher white. The name `default` keeps the built-in colors. `<overwrite>` sets a Gefach color by name after the theme file.
- Layouts `us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, and `by` are built in memory. `Alt+Shift` changes layout once, on release, including between `us` and `ru`. A keybind such as `W-a` matches on every layout. The Waybar socket at `$XDG_RUNTIME_DIR/gefach-layout.sock` gets one JSON line on connect and on every change.
- Server-side frames. `decoration=no` draws no title and tells the client, so GTK and Firefox do not draw their own. `client` leaves the frame to the client.
- The window switcher stays up while Alt or Super is held. The classic list draws the application icon, or `fallbackAppIcon`. The thumbnail style shows the window. Order is focus history or creation order, on one monitor or all of them. `MoveToCenter` centers on a named output, the output under the pointer, or the focused output. `ResizeTo` keeps a side you leave out, and a following `MoveToCenter` uses the size the client commits.
- Xwayland is the X window manager (`yes` by default, or `lazy`, or `no`). X11 windows are ordinary views. Focus, the clipboard, and override-redirect menus sit with the rest of the desktop.
- Layer shell for a panel, screencopy, and the wlr portal for choosing a display to stream. The clipboard reaches the focused client. Over a window, the cursor is the one the client asked for.
- Electron clients such as Vesktop keep painting. mpv can ask for image-description info without taking the session down. `Super+Shift+R` reloads `rc.xml` and posts a notification once the panel can draw it.
- On Arch, `gefach-update-wizard` installs the newest GitHub release.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A compositor that is already running does not pick this up until it is replaced.
