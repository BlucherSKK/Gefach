# Gefach 0.1.6

0.1.6 keeps compositor shortcuts inside Gefach, lets X11 clients finish, and no longer closes Firefox when it copies. Super+Shift+R reconfigured the session and still reached the terminal. Screenshots and `kate /path` waited forever in `xdg-mime`.

## Keyboard

- A keybind such as `W-S-r` intercepted the key press and forwarded the key release. The focused client still had Super and Shift down, so the terminal handled the same chord.
- The release of a key whose press was taken by a keybind is no longer delivered. An unbound key is still sent on both press and release. Super and Shift themselves are still forwarded, so a modifier does not stay stuck.
- `W-S-r` matches on the Russian layout as well as English.
- Reconfigure no longer replaces the keymap when the layout list did not change, so a held Super+Shift chord is not dropped in the focused client. When the keymap does change, held modifiers are pressed again before the client is told.
- An input-method grab no longer receives a key the compositor already consumed.
- Reconfigure posts a notification on the session bus (`org.freedesktop.Notifications`), which mako displays. The action used to reload in silence. The daemon chooses how long the notice stays.

## X11

- Xwayland does not accept connections until a client owns the `WM_S0` selection. Gefach never claimed it, so `xprop` sat in the accept queue. `wl-copy` (the end of a grim screenshot) and Kate both call `xdg-mime`, which calls `xprop`, and both waited forever.
- The window manager now owns `WM_S0` as soon as it connects, and takes the selection back if another client clears it.

## Processes

- Spawned programs inherited the Wayland listen socket, input devices, DRM fds, and the compositor epoll. Those fds are now closed on exec. Xwayland still receives the listen, WM, and Wayland client fds it is given.

## Clipboard

- Copying in Firefox set the same `wl_data_source` on a second `wl_data_device`. Gefach answered with `data source already used`, and that protocol error closed Firefox.
- Setting the current clipboard source again keeps the selection. A source that is in a drag still cannot become the clipboard.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A compositor that is already running does not pick this up until it is replaced.
