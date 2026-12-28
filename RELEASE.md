# Gefach 1.0.4

1.0.4 keeps client menus on the monitor that contains the button, and stops a malformed `rc.xml` from aborting the compositor. An `rc.xml` from 1.0.0 through 1.0.3 still loads. A compositor that is already running does not pick this up until it is replaced.

## Menus on two monitors

A popup whose button sits against the shared edge of two outputs opened across that edge. Firefox did this with an extension menu on a maximized window: the menu started on one screen and continued onto the next. `xdg_positioner.set_constraint_adjustment` was stored and never applied, so the popup kept the unconstrained anchor and gravity.

The adjustment is now applied in protocol order against the work area of the output that contains the anchor. Flip inverts that axis when the flipped rectangle fits, so a menu that would cross the seam opens back onto the same monitor. Slide then pulls a popup that still overhangs the edge back inside. Resize clips whatever remains, down to one pixel. A positioner that asks for no adjustment is placed exactly as before.

`set_reactive` is not implemented. A popup that is already open is not placed again when its parent window moves.

## Config parsing

`<desktops number>` with a huge integer asked for one generated workspace name per count. Building that list panicked with a capacity overflow, including under the fuzzer, which runs without overflow checks. Generated names are now capped at 256. An explicit list of `<name>` entries is not capped. A `number` below 1 still means one workspace.

Title-bar height is computed with saturating arithmetic. A theme that sets `window.button.height` or `padding.height` to a value near `i32::MAX` no longer panics in debug builds. The height is still at least 18.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. Adaptive sync is parsed and not sent to the driver.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
