# Gefach 0.1.9

0.1.9 keeps the compositor alive when mpv opens a video, and it makes X11 windows show up as views.

## Video

- mpv asks for the output image description as soon as playback starts: `get_preferred`, then `get_information`. Gefach answered with `wp_image_description_info_v1.done` inside that same request. `done` destroys the new object. wayland-backend then tried to store user data on an id that was already gone and aborted. The last frame stayed on the primary output, and the login screen came up on the other one. `done` is sent after the request has been dispatched.

## X11

- Rootless Xwayland creates a `wl_surface` only after the window manager calls `CompositeRedirectSubwindows` with Manual. Gefach never sent that, so Steam and `xmessage` mapped in X and never became views. The redirect is set when the manager takes the screen. The composite overlay is unmapped and is not treated as a client window.

## Portals

- The file chooser goes to the GTK portal. Screen cast and screenshots stay on `xdg-desktop-portal-wlr`.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A compositor that is already running does not pick this up until it is replaced.
