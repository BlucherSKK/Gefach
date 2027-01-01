# Gefach 1.0.26

1.0.26 gives a `gfeyes` picture theme a flat background color, pupils that follow curves from the theme file, and a top layer that swaps frames. `Cargo.toml` stays 0.1.0.

## Eyes

- `<background color>` is the flat color under the pupils. `#fff` is white.
- Each `<eye pupil size>` names that eye's PNG and a `<curve rest>`. The curve is a list of `<point x y>`. `rest` is 0..1 along the path and defaults to the middle. The pupil sits on that point and slides toward the end the pointer looks along. `size` is the drawn width in theme pixels.
- `<top file>` is the layer above the pupils. Its eye sockets are clear, so the pupils show through.
- `<frames>` holds the animation. Each `<frame file delay>` replaces that top layer for `delay` milliseconds. A missing delay is 80. The list can be longer than three frames. `every` (also `interval` and `frequency`) is still the quiet time before the frames play once. The default is 15 seconds. `0` or `off` waits for a click. A click starts the same play.
- `data/eyes/furry-girl/` is that theme: white background, `left.png` and `right.png` on short curves, `mask-default.png` on top, and `blink-1.png` through `blink-3.png` (100 ms, 233 ms, 100 ms).
- A theme with `animation.gif`, an `<arc>` per eye, and `mask.svg` still loads. `data/eyes/anime-uhh/` is that older form.
- The built-in eyes ignore `every` and this markup. They still blink on the same timer.
- The running compositor does not pick this up. Replace `gefach-dockapp-gfeyes` and reconfigure, or start a new session.

## Install

### Arch Linux (AUR)

Keep `gefach-bin` if it is already installed, or install `gefach` if you build the compositor from source. Then add any dockapps (`gefach-dockapp-gfclock`, `gefach-dockapp-gfsystemtray`, `gefach-dockapp-gfinfo`, `gefach-dockapp-gfeyes`, `gefach-dockapp-gfscreensaver`, `gefach-dockapp-gfmix`). Do not install `gefach` and `gefach-bin` together.

`gefach-dockapp-*` depends on `gefach` with no version, so an installed `gefach-bin` satisfies it. `gefach-bin` provides `gefach=$pkgver`. PKGBUILDs use the `rustc` on `PATH` (1.95 or newer) and do not force the rustup `stable` channel.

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
