# Gefach 1.0.1

1.0.1 is the first update after the stable 1.0.0 tag. An `rc.xml` from 1.0.0 still loads. A compositor that is already running does not pick this up until it is replaced.

## Session

Between ly and the first client buffer, the first DRM frame draws an ASCII donut. The first committed window, panel, or lock surface removes it for the rest of the session.

Memory from closed clients is released. A surface no longer keeps its `wl_buffer` after the shared-memory pixels are copied into a texture, and the Wayland objects for layer surfaces, xdg surfaces, outputs, and icons no longer point at themselves. The uploaded texture stays for as long as the surface is alive, so a static window or wallpaper that is covered, or that sits on another workspace, does not go blank. Screencopy and image-copy read the framebuffer into reused buffers and mark only the captured output dirty. A full-frame copy does not clear the destination first. Moving the pointer marks the cursor rectangle, not both monitors.

`wl_surface.set_buffer_transform` and a `wp_viewport` source rectangle are applied when the buffer is drawn. A 90 or 270 degree buffer uses the swapped size. `<action name="If">` runs `<else>` when its `<query>` does not match the target window. An empty query still runs `<then>`. The query reads `<identifier>`, `<title>`, `<shaded>`, and `<maximized>`. Closing a layer surface returns the pointer as well as the keyboard. If that client is killed without destroying the layer, keyboard focus returns to the window underneath. Idle notifications wake the loop at their deadline instead of once a second. The DRM loop no longer reads the Wayland socket a second time on every wake.

Killing a client drops its toplevel, popup, activation token, text-input, and DRM syncobj timeline. `FitToOutput` places a window that is larger than the usable area instead of aborting.

`<libinput>` categories are applied when a device is added, and again when the configuration is reloaded. `default` matches every device that has no category of its own. `tap`, `naturalScroll`, `accelSpeed`, `leftHanded`, `middleEmulation`, `scrollMethod`, and `accelProfile` are the fields that are read. `allowTearing` requests an asynchronous page flip for a fullscreen surface that asked for tearing. `fullscreenForced` does that for any fullscreen surface. Adaptive sync is still ignored.

Protocol maps for icons, activation tokens, text-input state, and DRM timelines are keyed by the Wayland object id, so two clients cannot share one slot. Destroying an X11 window drops the serial maps for that window.

The release build does not link winit. `cargo build --release --bins` is the DRM binary. `--features winit-backend` puts the nested backend back.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. Adaptive sync is parsed and not sent to the driver.
