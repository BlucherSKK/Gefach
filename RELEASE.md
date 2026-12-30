# Gefach 1.0.8

1.0.8 keeps snapped and maximized windows clipped inside the target monitor until the client commits its new buffer, draws the snap preview above windows by default, and adds a configurable appear animation to the snap preview. An `rc.xml` from 1.0.0 through 1.0.7 still loads. A compositor that is already running does not pick this up until it is replaced.

## Snap maximize and clipping

- Snapping a window to the top edge (`SnapEdge::Maximize`) now maximizes onto the monitor under the pointer rather than the monitor containing the window center.
- Maximized, edge/region-snapped, and fullscreen windows clip their SSD frame, `outer_geometry`, hit-testing, and surface tree (including subsurfaces and CSD drop shadows) to their target bounds while the client renders the resized buffer, so an oversized buffer cannot spill onto neighboring monitors or panels.
- `xdg_surface.set_window_geometry` is now double-buffered until `wl_surface.commit`, and shrinking a window marks both previous and current damage bounds dirty.
- Unmaximizing by dragging a window without saved `natural_geometry` now sends an unmaximized configure and resets the drag anchor.
- Stale Xwayland `ConfigureNotify` (`HostEvent::Geometry`) and `ConfigureRequest` (`HostEvent::ClientConfigure`) events no longer pull maximized, snapped, fullscreen, or dragged X11 windows back to earlier drag coordinates.

## Snap preview overlay

- `<snapping><overlay>` now draws above windows by default; `<placement>below</placement>` draws it underneath windows.
- The snap preview animates in from half its target size and zero opacity, anchored at the midpoint of the snapped edge (or corner for corner snaps), growing to full size and restoring opacity over `200` ms along `cubic-bezier(0.5, 0.2, 0.8, 0.5)`.
- `<animation>` inside `<snapping>` or `<snapping><overlay>` can disable the animation (`enabled="no"` or `<animation>no</animation>`), set `duration` in ms (capped at `10000`), and override `curve` (CSS `cubic-bezier(...)`, 4 numbers, or `<curve x1="..." y1="..." x2="..." y2="..."/>`).

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
