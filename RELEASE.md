# Gefach 1.0.20

1.0.20 changes two dockapps. `gfsystemtray` uses the same face as the other tiles and shows at most four icons. `gfinfo` draws one metric, upward. Dock placement from 1.0.19 is unchanged. `Cargo.toml` stays 0.1.0.

## System tray

- The hex-offset background is gone. `gradient-start-offset` and `gradient-end-offset` are ignored. The tile is `dockapp.bg` with the same inset bevel as `gfclock`.
- At most four Status Notifier items are drawn, in a 2×2 grid from the top left. Further items are clipped. There is no page bar.
- `Status=Passive` is hidden. `NeedsAttention` prefers the attention icon. An `IconName` is loaded as a file, then from `IconThemePath`, then from the icon theme. Otherwise the largest `IconPixmap` is used (ARGB bytes, then premultiplied RGBA). An overlay sits in the bottom-right corner.
- A click still activates the icon under the pointer (left), the secondary action (middle), or the context menu (right).
- An SVG named as a file by the item is not decoded. PNG files, theme names, and pixmaps are.

## One metric

- `<dockapp name="gfinfo" metric="net-load"/>` is the default. Also accepted: `cpu-temp`, `gpu-temp`, `cpu-load`, `gpu-load`, `ram-load`, `vram-load`. Underscores match hyphens. An unknown name stays `net-load`.
- The trace rises from the bottom of the well. There is no RX-up / TX-down split.
- `net-load` is receive plus transmit on one interface. `interface` still selects it, and a click still cycles interfaces. The scale follows the peak in the trace.
- Temperatures and loads use a fixed 0–100 scale (degrees or percent). The header is a short name (`CPU°`, `GPU%`, `RAM`, `VRAM`, or the interface). The footer is one value.
- A green mark means a reading is present. A missing sensor or a link that is down turns it red and the footer says `N/A`. The last trace stays.
- CPU temperature comes from `coretemp`, `k10temp`, or `zenpower`. GPU temperature, GPU load, and VRAM come from the DRM card with the largest VRAM (`gpu_busy_percent`, `mem_info_vram_*`, hwmon). RAM comes from `MemAvailable`.
- The running compositor does not pick this up. Replace the dockapp modules and start a new session. An old `rc.xml` still loads: the gradient attributes are ignored, and `gfinfo` without `metric` is `net-load`.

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
