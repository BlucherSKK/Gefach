# Gefach 1.0.11

1.0.11 splits `<burnMyWindow>` activation into independent open and close toggles (`enable-on-open` and `enable-on-close`, both `no` by default), renames the smooth fire animation to `fire` (the new default theme), and turns `doom-fire` into a pixelated version of the same effect in both GLES2 and software renderers. An `rc.xml` from 1.0.0 through 1.0.10 still loads; if you enabled `<burnMyWindow>` in 1.0.10 with `<enable>yes</enable>`, switch to `<enable-on-open>yes</enable-on-open>` and/or `<enable-on-close>yes</enable-on-close>`. A compositor that is already running does not pick this up until it is replaced.

## Burn-my-window

- Removed the single `enable` (`enabled`) option and text-only `<burnMyWindow>yes</burnMyWindow>` shorthand in favor of independent `enable-on-open` and `enable-on-close` toggles (both `no` by default, aliases `enableOnOpen`/`enable_on_open` and `enableOnClose`/`enable_on_close`), accepted as attributes or child elements. `Reconfigure` now clears only animations of the disabled direction and drops pending close snapshots when `enable-on-close` is off.
- Renamed the previous smooth `doom-fire` animation to `fire` (`BurnMyWindowTheme::Fire`, now the default `<theme>`).
- Reworked `doom-fire` (aliases `doom_fire`, `doomfire`) into a pixelated version of `fire` with chunky `4–12` px blocks, crisp `step` burn/scorch edges, binary fire opacity, and a 7-band retro palette, sharing `FIRE_FRAG_SRC` (`u_pixelated`) in `GlesRenderer` and `eval_fire_pixel` in `SoftwareRenderer` (with `+0.5` pixel-center sampling).

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
