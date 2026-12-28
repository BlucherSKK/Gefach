# Gefach 1.0.5

1.0.5 can paint only the frame of a window while it is dragged, and the README now lists every block of `rc.xml`. An `rc.xml` from 1.0.0 through 1.0.4 still loads. A compositor that is already running does not pick this up until it is replaced.

## Dragging

`<core><disableFloatingRender>` defaults to `no`, and a drag paints the window as before. `yes` omits the client buffer of the window moved with the pointer. That includes a window attached through `xdg_toplevel_drag`. The server-side titlebar and border stay. A window without server-side decorations gets a hollow outline in the border color. Resizing still paints the contents. A fullscreen window whose buffer is hidden no longer covers the background, so what is behind it stays visible for the drag.

## Documentation

`README.md`, `README.ru.md`, and `README.de.md` open with a linked table of contents. Each file has a configuration section for every top-level block of `rc.xml`: `core`, `placement`, `focus`, `theme`, `resistance`, `resize`, `snapping`, `desktops`, `margin`, `regions`, `windowSwitcher`, `keyboard`, `mouse`, `libinput`, `windowRules`, `outputs`, `environment`, and `autostart`. Each option lists its default. An option that is parsed and not yet applied is marked.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. Adaptive sync is parsed and not sent to the driver. `<resize><drawContents>` is parsed and a resize still paints the window contents.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
