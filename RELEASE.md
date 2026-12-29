# Gefach 1.0.6

1.0.6 turns adaptive sync on for the monitor a fullscreen window covers, when `rc.xml` asks for it. An `rc.xml` from 1.0.0 through 1.0.5 still loads. A compositor that is already running does not pick this up until it is replaced.

## Adaptive sync

`<core><adaptiveSync>` defaults to off. `value="yes"`, or the element text `yes` (also `true`, `on`, or `1`), sets the DRM connector property `VRR_ENABLED` on an output only while a visible, unshaded fullscreen window covers that output. The other outputs stay off. Leaving fullscreen, shading the window, minimizing it, or switching to another workspace turns adaptive sync off on that output.

`notify` defaults to `no`. `notify="yes"` posts a session notification, on the same bus mako reads, when that output turns adaptive sync on or off. The text is `Adaptive sync on DP-1` or `Adaptive sync off DP-1`, with the output's own name.

`<adaptiveSync>yes</adaptiveSync>` is the same as `<adaptiveSync value="yes"/>`. When both the `value` attribute and the element text are present, the attribute wins. The old word `fullscreen` is not a separate mode and leaves adaptive sync off. A connector that does not expose `VRR_ENABLED` is left unchanged.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
