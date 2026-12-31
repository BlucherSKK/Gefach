# Gefach 1.0.14

1.0.14 expands `<burnMyWindow>` with 7 new Burn-My-Windows open/close animations (`rgbwarp`, `incinerate`, `matrix`, `glide`, `broken-glass`, `apparition`, and `aperture-panels`) in both the GLES2 and CPU software renderers, alongside `fire` and `doom-fire`. An `rc.xml` from 1.0.0 through 1.0.13 still loads. A compositor that is already running does not pick this up until it is replaced.

## Burn-my-window animations

- Added 7 new `<burnMyWindow><theme>` effects (`rgbwarp` with aliases `rgb-warp`/`rgb_warp`, `incinerate`, `matrix`, `glide`, `broken-glass` with aliases `broken_glass`/`brokenglass`, `apparition`, and `aperture-panels` with aliases `aperture_panels`/`aperturepanels`) implemented as GLSL ES 1.00 fragment shaders in `GlesRenderer` (`BurnPrograms`) with matching pure-Rust CPU fallbacks (`eval_burn_pixel`) in `SoftwareRenderer`.
- Split `src/render/burn.rs` into `src/render/burn/{mod,shaders,cpu}.rs`, added per-theme `BurnPadding` expansion for effects that extend past window bounds, and passed cursor-relative `origin` (`normalized_origin`) into open/close animations so `incinerate` and `broken-glass` originate from the pointer when inside the window.
- Added unit tests for all 9 themes/aliases/padding/CPU pixel evaluation, `rc.xml` parsing tests, and a Mesa surfaceless GLES2 test verifying compilation, endpoints, distinct mid-frames, FBO restoration, and texture cache cleanup across all 9 themes.

## Documentation

- Added an animated demo (`demo.webp`) and documented all 9 `<burnMyWindow>` themes and aliases in `docs/rc.xml`, `README.md`, `README.ru.md`, and `README.de.md`.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-x86_64-musl.tar.gz` — musl, x86_64.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.
- `gefach-<tag>-linux-aarch64-musl.tar.gz` — musl, aarch64.

The musl binaries are dynamically linked against musl and the usual seat, input, and EGL libraries. They are not a static executable.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Portal screen capture (`ext-image-copy-capture-v1` / `zwlr_screencopy_v1`) is still shared memory; zero-copy DMA-BUF export is implemented for `zwlr_export_dmabuf_v1` on DRM/GBM. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
