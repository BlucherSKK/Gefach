# Gefach 1.0.9

1.0.9 fixes momentary cropped-and-stretched buffer flashes on Chromium/Electron windows (such as Vesktop) during dragging and maximizing by properly honoring `wp_viewport` source sizing, post-transform/post-scale viewport UVs, and synchronized `wl_subsurface` commits. An `rc.xml` from 1.0.0 through 1.0.8 still loads. A compositor that is already running does not pick this up until it is replaced.

## Viewport and subsurface synchronization

- `wp_viewport.set_source` without `set_destination` now sets the surface logical size to the source rectangle (and detaching the buffer resets logical size to `0x0`), preventing oversized pool buffers cropped via `wp_viewport` from stretching across their full buffer dimensions.
- `wp_viewport.set_source` UV sampling in `GlesRenderer` now applies `buffer_transform` and `buffer_scale` before mapping the source rectangle, and `draw_wl_buffer` avoids stretching a stale cached texture whose dimensions do not match the committed buffer.
- `wl_subsurface` now implements synchronized mode (`set_sync`/`set_desync`, enabled by default on new subsurfaces): child commits are cached until the parent commits (releasing superseded cached buffers immediately), and `set_position`, `place_above`, and `place_below` are double-buffered on parent commit.
- Subsurfaces ordered below their parent (`place_below`) now render and hit-test behind the parent, and `View::damage_bounds` includes the full subsurface tree so moving or shrinking multi-surface windows clears neighboring outputs cleanly.
- Unmaximizing or leaving fullscreen without saved `natural_geometry` now clears stale `pending_size` before sending `configure` so clients receive `(0, 0)` instead of the previous maximized/fullscreen size, and drag-unmaximize consumes `natural_geometry`.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
