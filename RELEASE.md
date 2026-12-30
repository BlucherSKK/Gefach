# Gefach 1.0.10

1.0.10 adds optional burn-my-window open/close window animations via a top-level `<burnMyWindow>` block in `rc.xml` (disabled by default) with the `doom-fire` theme in both GLES2 and software renderers. An `rc.xml` from 1.0.0 through 1.0.9 still loads. A compositor that is already running does not pick this up until it is replaced.

## Burn-my-window

- Added top-level `<burnMyWindow>` configuration block (aliases `<burn-my-window>`, `<burnMyWindows>`, `<burn-my-windows>`) with `enable` (`no` by default, alias `enabled`), `theme` (`doom-fire`), and `duration` (`600` ms default, clamped to `10000`, `0` disables), accepted as attributes or child elements.
- Added the `doom-fire` GLSL ES 1.00 fragment shader in `GlesRenderer` with offscreen FBO capture (preserving the active FBO and viewport, pre-baking closing windows before dead-surface texture eviction on multi-monitor/multi-GPU setups) and a matching CPU fallback in `SoftwareRenderer`.
- Handled open and close lifecycles for Wayland (`xdg_toplevel`, subsurfaces, null-buffer unmap before destroy, client disconnects) and `Xwayland`, skipping minimized and off-workspace windows and clearing active effects on `Reconfigure`.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
