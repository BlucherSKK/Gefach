# Gefach 0.1.7

0.1.7 lets X11 clients finish. Screenshots and `kate /path` were stuck in `xdg-mime`, and Super+Shift+R still reached the focused terminal when Reconfigure reloaded the keymap.

## X11

- Xwayland does not accept connections until a client owns the `WM_S0` selection. Gefach never claimed it, so `xprop` sat in the accept queue. `wl-copy` (the end of a grim screenshot) and Kate both call `xdg-mime`, which calls `xprop`, and both waited forever.
- The window manager now owns `WM_S0` as soon as it connects, and takes the selection back if another client clears it.

## Processes

- Spawned programs inherited the Wayland listen socket, input devices, DRM fds, and the compositor epoll. Those fds are now closed on exec. Xwayland still receives the listen, WM, and Wayland client fds it is given.

## Keyboard

- `W-S-r` matches on the Russian layout as well as English.
- Reconfigure no longer replaces the keymap when the layout list did not change, so a held Super+Shift chord is not dropped in the focused client. When the keymap does change, held modifiers are pressed again before the client is told.
- An input-method grab no longer receives a key the compositor already consumed.
- Reconfigure posts a notification on the session bus (`org.freedesktop.Notifications`), which mako displays. The action used to reload in silence. The daemon chooses how long it stays.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A running 0.1.6 session does not pick this up until it is replaced.
