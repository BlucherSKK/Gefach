# Gefach 1.0.28

1.0.28 adds fullscreen-aware reserving dock modes, multiple `<dock>` panels with overlap skipping and nearest-free drag snapping, sandwich mode in `gfinfo`, link-click focus transfer to the browser, the new `gflayout` keyboard layout dockapp with Caps Lock / Num Lock indicators, and `gfmix` microphone mode. `Cargo.toml` stays 0.1.0.

## Dockapps

- Two new reserving `behavior` modes keep the `size + resistance` edge inset for normal windows while letting fullscreen windows cover the dock on that monitor:
  - `reserve-below-fullscreen` (aliases: `below-fullscreen`, `under-fullscreen`, `fullscreen-below`, `reserve-under-fullscreen`) — always reserves space, and drops below windows whenever any visible fullscreen window is open on that dock's monitor.
  - `reserve-below-focused-fullscreen` (aliases: `below-focused-fullscreen`, `under-focused-fullscreen`, `focused-fullscreen-below`, `reserve-under-focused-fullscreen`, `reserve-below-active-fullscreen`, `below-active-fullscreen`) — always reserves space, and drops below windows only while a visible fullscreen window on that dock's monitor has focus; when focus moves away, the dock stays above even an opaque unfocused fullscreen window.
  - `reserve`, `below`, and `above` remain unchanged.
- Multiple dock panels can now be configured using `<dock>` sub-tags inside `<dockapps>`. Each `<dock>` inherits outer defaults (`size`, `position`, `output`, `resistance`, `gap`, `behavior`) and may override any of them. Direct `<dockapp>` entries without `<dock>` continue to load as a single dock.
- Two docks cannot occupy the same position on the same output: the second dock in config order is hidden and a warning is logged telling you to choose another position.
- When dragging a dock onto a position already occupied by another dock, the snap overlay is not shown on the occupied slot; instead it snaps and draws the preview at the nearest free position (falling back to the nearest free slot on another enabled output if all 20 slots on the current one are taken).

## gflayout

- New `gefach-dockapp-gflayout` module (`gflayout`) displays the active keyboard layout from Gefach's layout IPC socket: `socket="..."` parameter, otherwise `GEFACH_LAYOUT_SOCKET`, `XDG_RUNTIME_DIR/gefach-layout.sock`, or `/tmp/gefach-layout-<uid>.sock`.
- The tile uses the same flat face and inset bevel as the other dockapps: a `LAYOUT` header, a dark well with the active layout short code (the label is capped at four characters), and `CAPS` / `NUM` footer labels that light amber while Caps Lock / Num Lock are active (dim otherwise).
- Left-click asks for the next layout, right-click for the previous one, and scrolling also cycles. The module retries the connection on its 100 ms tick if the layout socket is not up yet during startup.
- The layout IPC JSON line now carries `"capslock":true|false` and `"numlock":true|false`, and the compositor broadcasts them immediately when either lock changes. The rest of the Waybar-compatible protocol is unchanged. A running compositor needs the matching binary for live lock updates; the module still loads and shows the layout with an older compositor (both lock labels stay dim).
- The release workflow packages `gefach-dockapp-gflayout` in all tarballs and publishes it to AUR through `publish_dockapps_aur`.

## gfmix

- New `type` parameter: `type="volume"` (default) controls the default output sink as before, `type="microphone"` controls the default input source.
- Microphone mode keeps the same knob and LED meter but uses input backends (`wpctl @DEFAULT_AUDIO_SOURCE@`, `pactl get/set-source-* @DEFAULT_SOURCE@`, `amixer Capture`). The header shows the microphone abbreviation: `MIC` in English, `МИКРО` in Russian (mute header still uses the localized mute word).
- Aliases `mic`, `micro`, and `input` also select microphone mode; unknown values fall back to volume.

## gfinfo

- `gfinfo` supports sandwich mode (`mode="sandwich"`, `sandwich="yes"`, `metric="all"`, a comma-separated list in `metric`/`metrics`, or repeated `<metric>` tags). All selected metrics are polled in one batch while only the active metric is displayed: right-click advances to the next metric, left-click returns to the previous metric, and scrolling cycles network interfaces while `net-load` is active.
- Single-metric mode is unchanged. Right-clicking `gfinfo` no longer accidentally triggers a left-button dock drag on pointer movement.
- The running compositor does not pick this up. Install the matching `gefach` binary and `gefach-dockapp-gfinfo` module, then reconfigure or start a new session.

## Focus & activation

- Clicking a link in one application now transfers focus to the browser. Client and popup pointer press serials (along with touch and tablet tip serials) are now recorded as fresh user serials for `xdg_activation_v1`.
- `xdg_activation_token_v1.set_surface` from the currently focused surface is honored while a fresh user gesture is active; unprompted background notifications without a user gesture remain blocked.
- Activating a view resolves the subsurface root, dismisses grabbed popups, and calls `activate_view` (switching workspace if needed, unminimizing, clearing show-desktop, raising, and focusing).
- XWayland now advertises `_NET_SUPPORTED` on the root window and handles `_NET_ACTIVE_WINDOW` client messages.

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

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Portal screen capture (`ext-image-copy-capture-v1` / `zwlr_screencopy_v1`) is still shared memory; zero-copy DMA-BUF export is implemented for `zwlr_export_dmabuf_v1` on DRM/GBM. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
