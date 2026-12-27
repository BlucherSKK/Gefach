# Gefach 0.1.3

0.1.3 runs X11 clients. Gefach starts the `Xwayland` process, becomes its window manager, and keeps those windows on the same desktop as Wayland clients.

## Xwayland

`<core><xwayland>yes|lazy|no</xwayland>` chooses when the server runs. The default is `yes`: Gefach binds a display, starts `Xwayland` before autostart, and exports `DISPLAY` and `XAUTHORITY`. `lazy` holds the X socket and starts the server when the first X client connects. `no` does not listen and does not advertise the Xwayland globals.

The X server stays a separate `Xwayland` process. Gefach speaks the X11 window-manager protocol on the `-wm` socket from its own thread and applies the results on the compositor thread.

Managed X windows become ordinary Gefach views, with server-side decorations, placement, focus, and the usual close and kill actions. Close sends `WM_DELETE_WINDOW`. Kill uses `KillClient`. Override-redirect windows such as menus, tooltips, and docks are drawn and hit-tested above panels. `xwayland_shell_v1` pairs each X window with its `wl_surface`. `zwp_xwayland_keyboard_grab_manager_v1` keeps keyboard focus on the grab surface while compositor keybinds still run. Both globals are visible only to the Xwayland client.

The clipboard and the primary selection move in both directions, including selections larger than a single property. An X selection that Gefach itself owns is not copied back to X11.

Drag-and-drop between X11 and Wayland is not in this release. Window positions are compositor logical pixels.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins`.
