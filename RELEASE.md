# Gefach 0.1.8

0.1.8 lets the Reconfigure notice leave the screen. Super+Shift+R still posts it on the session bus, and mako still draws it. The bubble used to stay up after the daemon had already dropped it, and neither mouse button cleared the picture.

## Notifications

- Mako asks for a new layer-shell size when the toast grows or shrinks, then waits for `zwlr_layer_surface_v1.configure` before it draws again. Gefach sent that configure only on the first commit, so the old pixels stayed. A later size now gets its own configure.
- Mako keeps two shared-memory buffers and will not draw the frame that removes the toast until `wl_buffer.release`. The compositor copied the pixels into a texture and held the buffer until a different one replaced it, so both slots stayed busy. The buffer is released once, after that copy.
- A present that fails after the output was marked clean used to drop the frame callback. The output is marked dirty again, and a layer surface that was not in the presented scene still receives `wl_callback.done`.
- The `Notify` call waits one second after reconfigure, so it is not sent while outputs and layer surfaces are still settling. Another Super+Shift+R before that second elapses postpones the same notice. The daemon still chooses how long the toast stays. A missing bus or `dbus-send` does not fail the reload.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A compositor that is already running does not pick this up until it is replaced. A toast already stuck on screen goes away with that restart.
