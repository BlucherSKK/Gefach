# Gefach 1.0.27

1.0.27 keeps one `gfeyes` theme in the tree, `furry-girl`, and draws the `gfscreensaver` gears as solid objects. `Cargo.toml` stays 0.1.0.

## Eyes

- The repository ships `data/eyes/furry-girl/` only. `anime-uhh` and `blood` are gone.
- `furry-girl` is unchanged: a white `<background color>`, `left.png` and `right.png` on `<curve>` paths, `mask-default.png` on top, and `blink-1.png` through `blink-3.png` (100 ms, 233 ms, 100 ms). `<eye size>` is still the drawn width in theme pixels.
- A directory you already have, with `animation.gif`, an `<arc>` per eye, and `mask.svg`, still loads. The GIF sits under the pupils and the mask covers them.
- The built-in eyes ignore `every` and this markup. They still blink on the same timer.
- The running compositor does not pick this up. Replace `gefach-dockapp-gfeyes` and reconfigure, or start a new session.

## Screensaver

- `gfscreensaver` style `gears` draws three extruded gears. Each has a front, a back, a toothed rim, and a hole. The view is tilted, and the faces are lit, so the thickness shows. Tooth counts are 12, 8, and 8, and the gears stay meshed while they spin.
- `donut` and `snow` are unchanged. Left-click still cycles styles. Right-click still pauses.
- The running compositor does not pick this up. Replace `gefach-dockapp-gfscreensaver` and reconfigure, or start a new session.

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
