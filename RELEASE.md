# Gefach 1.0.29

1.0.29 adds glitch protection under CPU starvation and refreshes the dockapp documentation. `Cargo.toml` stays 0.1.0.

## Glitch protection

- `DockappManager::tick()` now returns the output indices whose panels changed, and `GefachState::tick_timers()` marks only those outputs dirty instead of repainting every output. Dockapp animations on one monitor no longer dirty an unrelated monitor.
- On a `page_flip_deadline` timeout, the old scanout buffer is kept in `CrtcSurface::retired_fronts` until a confirmed flip or up to 250 ms (at most two retired buffers). A confirmed page-flip clears the retired list, and CRTC reconfiguration drops it immediately.
- A missing page-flip event now logs a rate-limited warning (once per second per output) with the elapsed time and the output name; the previous `debug!` message was silent at default log levels.
- The DRM main loop warns when its work or wake-up overshoot exceeds 50 ms, rate-limited to once per second. This makes CPU starvation and slow operations visible in the log.
- Added the `dockapp_tick_marks_only_its_output_dirty` integration test covering the per-output dirty behaviour.

## Documentation

- The three READMEs now include a 20-GIF HD dockapp gallery covering every configured dockapp variation (`gfclock`, `gfsystemtray`, `gflayout`, `gfmix` volume/microphone, `gfeyes` default/furry-girl, `gfscreensaver` gears/donut/snow, and `gfinfo` metrics including °F and sandwich mode).
- Added custom `gfeyes` style guides in English, Russian, and German: `docs/gfeyes-styles.md`, `docs/gfeyes-styles.ru.md`, and `docs/gfeyes-styles.de.md`.
- Fixed nested XML comments in the example `docs/rc.xml` so `roxmltree` parses it cleanly.

## Install

### Arch Linux (AUR)

Keep `gefach-bin` if it is already installed, or install `gefach` if you build the compositor from source. Then add any dockapps (`gefach-dockapp-gfclock`, `gefach-dockapp-gfsystemtray`, `gefach-dockapp-gfinfo`, `gefach-dockapp-gfeyes`, `gefach-dockapp-gfscreensaver`, `gefach-dockapp-gfmix`, `gefach-dockapp-gflayout`). Do not install `gefach` and `gefach-bin` together.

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

The glitch protection does not include a live 1440p DRM starvation test or a sustained CPU-load soak; the new warnings only make page-flip timeouts and main-loop stalls visible in logs. There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Portal screen capture (`ext-image-copy-capture-v1` / `zwlr_screencopy_v1`) is still shared memory; zero-copy DMA-BUF export is implemented for `zwlr_export_dmabuf_v1` on DRM/GBM. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
