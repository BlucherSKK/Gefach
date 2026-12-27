# Gefach 0.1.5

0.1.5 fixes input that reached the right window and then went nowhere: the pointer shape over client content, the keyboard for a layer-shell launcher, and X11 clients left hanging on a dead display socket. The window switcher loads Firefox and Vesktop icons, and Alt-Tab delivers the keyboard and the wheel without a click.

## Pointer

- Hovering a button in a browser updated the widget and left the cursor as the default arrow. Pointer motion replaced whatever the client had set with the compositor's `left_ptr`.
- `wp_cursor_shape_v1.set_shape` and `wl_pointer.set_cursor` are kept while the pointer is over client content, including a cursor surface and its hotspot. A null `set_cursor` surface hides the pointer.
- Window borders, titlebar buttons, the root menu, and an interactive move still use the compositor cursor. A cursor request is applied only when its serial matches the current `wl_pointer.enter` or a button serial.

## Keyboard

- Rofi opened from Super on release and typed into the previously focused window. An overlay or top layer surface with `keyboard_interactivity=exclusive` now takes the keyboard once it has a buffer, and focus returns to the previous window when that surface closes.
- Clicking a panel or other layer surface with on-demand keyboard interactivity focuses it. An Xwayland keyboard grab no longer steals the keyboard from an exclusive layer surface.

## Xwayland

- Startup blocked the compositor loop for up to 3 seconds waiting for the display number. Xwayland could not finish connecting, the window-manager handshake reset, and `:1` stayed bound with nobody accepting.
- `xdg-mime` does not recognize `XDG_CURRENT_DESKTOP=gefach:wlroots` and runs `xprop`. That call waited forever on the dead socket, so Kate never mapped a window.
- The display number is read from the event loop. Always-on mode no longer passes `-terminate`. A dead Xwayland is started again, and after five failures the listen socket is removed so new X clients fail immediately instead of hanging.

## Window switcher

- Firefox and Vesktop had an empty icon slot, and the `gefach` fallback did not fill it. The first hicolor directory on `XDG_DATA_DIRS` (Flatpak) hid the icons in `/usr/share`, a reverse-DNS app id was not shortened to the theme file, and a blank client icon buffer blocked the fallback.
- Icons are looked up in every theme directory, from the client name, the app id, its last component, the `Icon=` line of a `.desktop` file, and the GTK icon theme when `<theme><icon>` is unset. A fully transparent pixmap is skipped. The gap between the icon and the title is half the icon. The icon is the line height of the switcher font.
- `<windowSwitcher fontSize>` or `<osd fontSize>` (attribute or child element, at least 6) sets that font. It overrides the global `<font>` for the window-switcher OSD only.

## Alt-Tab

- After Alt-Tab, the keyboard and the wheel stayed on the previous window until that new window was clicked. An Xwayland keyboard grab took every key, including when the focused window was a Wayland client, and a raise under a still cursor never sent `wl_pointer.enter`.
- The grab receives keys only while an X11 window is focused. A Wayland window keeps the seat keyboard, and Xwayland is told that no X11 window is focused.
- Raising a window, changing focus, or committing the switcher retargets the pointer to the surface now under the cursor. The cursor itself is not moved. The wheel still goes to the window under the pointer.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`).
