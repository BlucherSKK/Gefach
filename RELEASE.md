# Gefach 1.0.12

1.0.12 fixes a severe VRAM/GTT leak and frame freezes when capturing the screen via `zwlr_export_dmabuf_v1` (such as OBS with `wlrobs-dmabuf`) by switching DRM/GBM export to zero-copy `gbm::BufferObject` export and destroying fallback dumb buffers, trims the Arch Linux AUR package dependencies down to the libraries `gefach` actually links at runtime, and adds Alpine-based `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` targets to the Linux release workflow. An `rc.xml` from 1.0.0 through 1.0.11 still loads. A compositor that is already running does not pick this up until it is replaced.

## Screen capture and DRM page-flips

- Fixed a VRAM/GTT leak in `zwlr_export_dmabuf_v1` (`send_dmabuf`) where every captured frame allocated a DRM dumb buffer without calling `destroy_dumb_buffer`, exhausting GPU memory under continuous capture (e.g., OBS `wlrobs-dmabuf`). Fallback dumb buffers are now always destroyed via an RAII guard immediately after PRIME fd export.
- Switched `zwlr_export_dmabuf_v1` on the DRM/GBM backend (`finish_exports_from_gbm`) to zero-copy export of the committed scanout `gbm::BufferObject` (preserving DRM format modifiers, multi-plane layouts, `lseek` DMA-BUF sizes, and `Flags::Transient`), removing the per-frame synchronous `glReadPixels` stall and CPU copy.
- Changed `zwlr_export_dmabuf_manager_v1.capture_output` to mark only the targeted output dirty (`mark_output_named_dirty`) instead of redrawing every monitor, and added `Dispatch::destroyed` cleanup for abruptly disconnected capture clients.
- Drained already-ready DRM page-flip events non-blockingly (`drain_drm_events`) before checking `page_flip_deadline` so a slow frame on one monitor cannot prematurely release a live scanout front buffer on another, and marked outputs dirty to retry after a failed `page_flip`.

## AUR packaging

- Trimmed `depends` in `gefach`, `gefach-bin`, and `gefach-update-wizard` to the direct runtime libraries (`glibc`, `libglvnd`, `libinput`, `mesa`, `seatd`, `systemd-libs`), dropping `foot`, `libdrm`, `wayland`, `ttf-dejavu`, and leftover `gcc-libs`.
- Moved `python`, `wlr-randr`, and `ttf-font` to `optdepends` (alongside `xorg-xwayland`, `waybar`, `socat`, and `xdg-desktop-portal-wlr`): the compositor runs without Python or `wlr-randr` and falls back to its built-in bitmap font when no system TTF/OTF font is installed.
- Reduced `gefach` `makedepends` to `rust`, removing unused `clang`, `base-devel` member `pkgconf`, and duplicate `cargo`.

## Linux musl builds

- Guarded glibc-only `mallopt` and `malloc_trim` calls in `src/runtime.rs` with `#[cfg(target_env = "gnu")]` while keeping `PR_SET_THP_DISABLE` active across all Linux builds.
- Added `build-linux-x86_64-musl` and `build-linux-aarch64-musl` jobs (`docker run` with `rust:1-alpine`, `RUSTFLAGS="-C target-feature=-crt-static"`) to `.github/workflows/build-linux-x86_64.yml`, running unit, GLES surfaceless (`llvmpipe`), and protocol FSM tests before packaging and uploading release archives.
- Updated `install.sh` to also detect binaries built under `target/{x86_64,aarch64}-unknown-linux-{gnu,musl}/release/`.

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
