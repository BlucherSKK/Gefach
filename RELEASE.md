# Gefach 1.0.26

1.0.26 gives each `gfeyes` picture-theme eye its own pupil and its own arc. `Cargo.toml` stays 0.1.0.

## Eyes

- A picture theme no longer shares one `pupil.png` and one circle. Each `<eye cx cy pupil>` names that eye's PNG. Inside it, `<arc rx ry start end>` is the ellipse the pupil travels. `rest` is optional and defaults to the middle of the arc.
- `(cx, cy)` is where that pupil sits at rest. Angles are degrees from `atan2(dy, dx)`, with +y downward. `start` and `end` bound the arc. A full turn (`start="-180"` `end="180"`) is the whole ellipse.
- The quiet tile, `every` (also `interval` and `frequency`), the one-shot GIF, and the mask are unchanged from 1.0.25. The default quiet is still 15 seconds. `0` or `off` waits for a click. The pupils stay above the GIF, and the mask covers them while it plays.
- `data/eyes/furry-girl/` is the two-eye example: `pupil-left.png` travels left into the sclera, `pupil-right.png` travels right. `data/eyes/anime-uhh/` is still one eye, now on that same markup, resting at `(147, 68)` on an ellipse of radius 7.
- A theme written for 1.0.24 or 1.0.25, with one shared `<pupil>` and `<orbit>`, does not load. Copy a theme directory to `~/.local/share/gefach/eyes/<name>/` or `~/.config/gefach/eyes/<name>/`. The install script does not copy `data/eyes/`.
- The built-in eyes ignore `every` and this markup. They still blink on the same timer.
- The running compositor does not pick this up. Replace `gefach-dockapp-gfeyes` and start a new session.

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
