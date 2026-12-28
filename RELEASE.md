# Gefach 1.0.3

1.0.3 lowers the compositor's own resident memory. GPU compositing, frame timing, input, and client behavior are unchanged. An `rc.xml` from 1.0.0, 1.0.1, or 1.0.2 still loads. A compositor that is already running does not pick this up until it is replaced.

On a 1.0.2 session that had been up for several hours with ordinary clients, `gefach` RSS was about 325 MiB. About 156 MiB of that was client `wl_shm` pools still mapped in the compositor (about 87 MiB PSS: GTK, wallpaper, cursors, panels, notifications). About 46 MiB was anonymous buffers the size of a 1440p frame. Shared `libLLVM` and `libgallium` were about 79 MiB RSS and 8 MiB PSS. This release drops the idle shm mappings and those frame buffers. The shared Mesa pages stay.

## Memory

Client `wl_shm` pools are no longer mapped for as long as the client keeps the pool. Gefach stores the memfd and the pool length. A buffer is mapped only while its pixels are copied into a GL texture, or while a screencopy / image-copy buffer is written, and the mapping is removed as soon as that copy returns. Reads use `PROT_READ`, so a memfd sealed with `F_SEAL_WRITE` still opens. Wallpaper, panel, notification, and cursor pools no longer stay in the compositor's page tables between frames. DMA-BUF clients never used this path.

Before the display and EGL are opened, the compositor disables transparent huge pages and caps the glibc allocator (two arenas, 64 KiB mmap threshold). Every process it spawns, including Xwayland, turns huge pages back on in `pre_exec`, so browsers, games, and other clients are unaffected. The boot-splash donut reuses one pixmap instead of allocating a new one each frame. `malloc_trim` runs when the splash ends, when a menu or the Alt-Tab OSD closes, and on `Reconfigure`.

On a single GPU, the CPU copy of a `PixelBuffer` is dropped after the pixels are uploaded. Title bars, menus, and OSD text no longer keep a second copy next to the GL texture. A second GPU still keeps the bytes, so its renderer can upload them. The software renderer keeps them as well. If an image-copy client wants the cursor, those bytes are snapshotted before the frame discards them.

Upright screen capture flips rows in one buffer. Both readback buffers are freed after four frames with no capture client.

A theme font is mapped read-only instead of being read into the heap. The SFNT family name is read from the `name` table only. The classic Alt-Tab icon cache is cleared when the OSD closes and on `Reconfigure`, and it keeps at most 64 decoded images. A client window icon is scaled down to 64×64. The XKB keymap string is no longer kept beside the sealed keymap memfd. The `gefach-xwm` thread stack is 256 KiB.

A GPU with no connected output is closed after the connector check, before GBM and EGL. Gamma and DRM leases duplicate the fd libseat already holds instead of opening the node again. If libseat fails to close a skipped card, the fd is closed directly, so an unplugged GPU is not kept awake by the compositor.

`libLLVM` and `libgallium` stay mapped. Most of that resident size is clean pages already shared with other Mesa processes (the browser, the terminal). That is the cost of GLES compositing.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

There is no dumb-buffer or software-only compositor mode, and EGL is not loaded with `dlopen`. Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. Adaptive sync is parsed and not sent to the driver.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
