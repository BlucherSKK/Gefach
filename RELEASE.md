# Gefach 1.0.7

1.0.7 removes `gcc-libs` from the Arch packages `gefach` and `gefach-bin`. The compositor is the same as 1.0.6. An `rc.xml` from 1.0.0 through 1.0.6 still loads.

## Arch packages

`gefach` and `gefach-bin` no longer depend on `gcc-libs`. That package ships no files of its own and pulls in `libstdc++`, `libgfortran`, `libobjc`, `libgomp`, and the sanitizer runtimes `libasan`, `libubsan`, `libtsan`, `libhwasan`, and `liblsan`. `gefach` and `gefnag` do not link those libraries.

The binaries do link `libgcc_s.so.1` from `libgcc`. An Arch system already has that library, because `base` depends on `gcc-libs` and `gcc-libs` depends on `libgcc`.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
