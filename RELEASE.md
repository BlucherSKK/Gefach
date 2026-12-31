# Gefach 1.0.17

1.0.17 is a packaging fix on top of 1.0.16. The compositor and dockapp modules are unchanged. Arch builds no longer replace `gefach-bin` with the source package, and they compile with the active `rustc` instead of a stale rustup `stable` channel.

## AUR: gefach and gefach-bin stay substitutes

- `gefach-dockapp-*` depends on `gefach`, with no version. An installed `gefach-bin` already provides that name, so `paru -S gefach-dockapp-gfclock` does not pull the source package `gefach` and does not ask to replace `gefach-bin`.
- `gefach-bin` now provides `gefach=$pkgver` (for 1.0.17, `gefach=1.0.17`). A plain `provides=('gefach')` does not satisfy a versioned dependency, which is what sent paru after the source package.
- The dockapp `.so` is still built from the Gefach tag tarball. It does not need the `gefach` source package at build time. At runtime the module still requires a compositor of the same version (`GEFACH_VERSION`).

## AUR: use the rustc already on PATH

- PKGBUILDs for `gefach`, and for every `gefach-dockapp-*`, no longer export `RUSTUP_TOOLCHAIN=stable`.
- On a rustup install the `stable` channel can lag the default toolchain. Here `stable` is rustc 1.92.0 and the default toolchain is rustc 1.95.0. Cargo then stops in `build()` because `rust-version` is 1.95.
- The build uses whichever `rustc` is on `PATH`. That compiler must be 1.95 or newer. The Arch `rust` package and a rustup default of 1.95 both qualify. A pinned older channel does not.

## Install

### Arch Linux (AUR)

Keep `gefach-bin` if it is already installed, or install `gefach` if you build the compositor from source. Then add any dockapps (`gefach-dockapp-gfclock`, `gefach-dockapp-gfsystemtray`, `gefach-dockapp-gfinfo`, `gefach-dockapp-gfeyes`, `gefach-dockapp-gfscreensaver`, `gefach-dockapp-gfmix`). Do not install `gefach` and `gefach-bin` together.

Published 1.0.16 PKGBUILDs still have the old dependency and the `stable` override. This release replaces them when the AUR publish step runs.

### Debian / Ubuntu / Armbian (`.deb`)

Download the package for your architecture and install it with `apt`:

- `gefach_<version>-1_amd64.deb` — Debian / Ubuntu (`x86_64` / `amd64`): `sudo apt install ./gefach_<version>-1_amd64.deb`
- `gefach_<version>-1_arm64.deb` — Armbian / Debian / Ubuntu (`aarch64` / `arm64`): `sudo apt install ./gefach_<version>-1_arm64.deb`

### Tarball archives

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-x86_64-musl.tar.gz` — musl, x86_64.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.
- `gefach-<tag>-linux-aarch64-musl.tar.gz` — musl, aarch64.

The musl binaries are dynamically linked against musl and the usual seat, input, and EGL libraries. They are not a static executable.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Portal screen capture (`ext-image-copy-capture-v1` / `zwlr_screencopy_v1`) is still shared memory; zero-copy DMA-BUF export is implemented for `zwlr_export_dmabuf_v1` on DRM/GBM. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
