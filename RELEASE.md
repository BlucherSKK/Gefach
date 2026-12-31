# Gefach 1.0.19

1.0.19 changes how the dock shares the screen with windows. `<dockapps behavior>` is a word: `reserve` (the default), `below`, or `above`. A window stacked on one the dock moved now follows that window. Dockapp modules are unchanged.

## Dock behavior and stacked windows

- `behavior="reserve"` keeps the previous edge inset. The dock still reserves `size + resistance` on its edge, added to the normal screen-edge resistance. Dropping the dock on another edge moves that strip with it.
- A floating window whose frame sat on the old usable edge follows that edge. A floating window stacked on a window that moved follows the same shift, including when its own frame is inset from the usable edge (a client-side window such as Firefox on a server-decorated window). An X11 client that reports the old position is held on the new one.
- Maximized and tiled windows are reconfigured into the new usable area when the dock is dropped. Fullscreen windows are left where they are.
- `behavior="below"` paints the dock under windows and does not reserve space. Windows cover the dock and keep their geometry. Clicks and scrolling go to the window on top. While the dock is being dragged it is drawn above windows so it can be placed.
- `behavior="above"` paints the dock over windows and does not reserve space. The dock stays on top and takes pointer events. Window geometry is left alone.
- The value is a word, as an attribute or as `<behavior>reserve</behavior>`. Also accepted: `resist`, `resize`, `windows`, and `default` for `reserve`; `under` and `bottom` for `below`; `over` and `top` for `above`. The numbers `1`, `2`, and `3` are not accepted.
- The running compositor does not pick this up. Replace the binary and start a new session.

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
