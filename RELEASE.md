# Gefach 1.0.16

1.0.16 introduces textured and per-side colored window borders and a Window Maker-style dockapps runtime with 6 modular `gefach-dockapp-*` applets running on a shared `mpsc` worker pool.

## Textured & per-side window borders

- Replaced the canonical `window.active.border.color` / `window.inactive.border.color` theme keys with `window.active.border` and `window.inactive.border` (Openbox-3 `themerc` files continue to map legacy `.border.color` keys via aliases).
- `<theme><overwrite>` now supports `<item name="window.active.border|window.inactive.border|dockapp.border" type="color|texture|sidecolor" color="hex|css-name" texture="unixpath|base64(png)" color-up="..." color-down="..." color-left="..." color-right="..." />`.
- When `type="texture"`, the `color` attribute is ignored and PNG textures (from a Unix path or raw / `data:image/png;base64,` PNG) are tiled using 3 size regimes:
  - Larger than `3 * border_width` in both dimensions: use the 4 texture corners and slice straight edges into sequential strips, wrapping to a copy of the texture when exhausted.
  - Between `border_width` and `3 * border_width`: extract a centered `border_width × border_width` square and tile copies across the border.
  - Smaller than `border_width`: crop to a centered square and tile it with deterministic per-tile scrambling.
- `type="sidecolor"` paints each border edge independently with clean diagonal corner miters in both SSD and burn-my-window snapshots.

## Window Maker-style dockapps

- Added the zero-dependency `gefach-dockapp-abi` C ABI crate and a dynamic `dlopen` host runtime in Gefach sharing the compositor's process and a bounded `mpsc` worker pool.
- Modules are named `gefach-dockapp-<name>` (packaged separately for AUR via `packaging/aur/generate_dockapp_aur.py` and also bundled in release tarballs/`.deb` archives) and must match Gefach's exact version.
- Added dockapp style keys (`dockapp.border`, `dockapp.border.width`, `dockapp.bg.color`, `dockapp.font.color`, `dockapp.font.name`, `dockapp.font.size`) that inherit from the Openbox-3 theme by default and can be overridden independently.
- Added the global `<dockapps>` block in `rc.xml` with `enabled`, `size` (square pixel size, default `64`), `position` (all 20 anchors: 4 side midpoints, 8 quarter / three-quarter points, and 8 start / end corners), optional `output`, `resistance` (adds `dock_size + resistance` to the dock edge and sums with `screenEdgeStrength`), and `gap`.
- Dragging the dock (middle-drag or `Alt`/`Super` + left-drag) moves it across outputs and reuses the window `snap_overlay` preview; dropping shifts floating, tiled, and maximized windows to clear the dock's reserved edge. Runtime dock moves are not persisted across sessions.
- Implemented 6 dockapp modules:
  - `gfclock` (`wmclock`-inspired 7-segment LCD clock + calendar card; click toggles 24h/12h).
  - `gfsystemtray` (`wmsystemtray`-inspired SNI system tray with 24-bit wrapping hex-offset gradient endpoints computed from `bg_color + offset`).
  - `gfinfo` (`wmifinfo`-inspired network interface status LED, dual RX/TX history graph, and rate readout; click cycles interfaces).
  - `gfeyes` (`wmeyes`-inspired cursor-tracking eyes with periodic blinking).
  - `gfscreensaver` (`wmxss`-inspired live runtime-rendered animations: `gears`, `donut`, and `snow` via `style="..."`; left-click cycles styles, right-click pauses).
  - `gfmix` (`wmix`-inspired rotary volume knob + vertical LED meter via `wpctl`/`pactl`/`amixer`; scroll changes volume, right-click or header click toggles mute).

## Install

### Arch Linux (AUR)

Install the compositor with `gefach` or `gefach-bin` and add any desired dockapps (`gefach-dockapp-gfclock`, `gefach-dockapp-gfsystemtray`, `gefach-dockapp-gfinfo`, `gefach-dockapp-gfeyes`, `gefach-dockapp-gfscreensaver`, `gefach-dockapp-gfmix`).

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
