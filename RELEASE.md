# Gefach 1.0.21

1.0.21 changes the dockapps. Their words follow the session language. The tray keeps an icon when a read fails. The clock calendar puts the day on the left. `gfinfo` draws network traffic both ways and can show Fahrenheit. The tray face, the four-icon grid, and dock placement from 1.0.20 are unchanged. `Cargo.toml` stays 0.1.0.

## Language

- `<core><language>` sets dockapp text. `<lang>` and `<locale>` are the same element. An empty value follows `LANG`, then `LC_ALL`, then `LC_MESSAGES`.
- A POSIX tag (`ru_RU.UTF-8`), an Archinstall code (`ru`, `pt_BR`, `zh-CN`), or the English or native name of a language in the Archinstall menu is accepted. An unknown value is English.
- `gfclock` uses that language for the weekday and the month. `gfmix` uses it for mute and volume. `gfinfo` uses it for the metric header and for `N/A`. `gfeyes`, `gfscreensaver`, and `gfsystemtray` take the same language and draw no words.
- Rates stay `K`/`M`/`G`, and temperatures stay `°C` / `°F`. A font without the glyphs still shows boxes. An old `rc.xml` without `<language>` still loads and follows `LANG`.

## System tray

- A failed watcher read leaves the icons that are already shown.
- A failed property read keeps the last icon while that service still owns its bus name. A timeout on a busy Electron tray item no longer clears the tile.
- A name that leaves the watcher for a moment stays for three successful polls if it is still owned. A name with no owner is dropped at once.
- `Status=Passive` stays hidden. The flat face, the 2×2 grid, and the click actions from 1.0.20 are unchanged.

## Clock

- The day-of-month number sits on the left, vertically centered. The month is above the weekday on the right. The weekday uses the accent color.
- The 7-segment clock is unchanged. A click still toggles 12-hour and 24-hour time.

## Meters

- `net-load` draws receive upward in green and transmit downward in amber, both from a center line. The footer shows both rates. The scale follows the peak of either direction. A NIC name in `interface` still selects that interface, and a click still cycles interfaces.
- `cpu-temp`, `gpu-temp`, `cpu-load`, `gpu-load`, `ram-load`, and `vram-load` rise from the bottom of the well. Loads stay on a fixed 0–100 scale.
- `unit="c"` is the default. `unit="f"` (also `fahrenheit`) shows Fahrenheit. The bar is 0–100 °C or 32–212 °F.
- A metric name in `interface` selects that meter. Any other `interface` value is a NIC name for `net-load`. `metric` wins. Underscores match hyphens. An unknown `metric` stays `net-load`.
- In English the headers stay `cpu-temp`, `gpu-temp`, `cpu-load`, `gpu-load`, `ram-load`, and `vram-load`. Other languages use a short header. A missing sensor or a link that is down turns the mark red and the footer says `N/A` in the dockapp language. The last trace stays.
- CPU temperature comes from `coretemp`, `k10temp`, or `zenpower`. GPU temperature, GPU load, and VRAM come from the DRM card with the largest VRAM. RAM comes from `MemAvailable`.

The running compositor does not pick this up. Replace the dockapp modules and start a new session.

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
