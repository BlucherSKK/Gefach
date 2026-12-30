# Gefach 1.0.13

1.0.13 fixes a severe VRAM/GTT leak, frame freezes, and scanout flicker when capturing the screen via `zwlr_export_dmabuf_v1` (such as OBS with `wlrobs-dmabuf`) by switching DRM/GBM capture to zero-copy `gbm::BufferObject` export and destroying fallback dumb buffers. An `rc.xml` from 1.0.0 through 1.0.12 still loads. A compositor that is already running does not pick this up until it is replaced.

## Screen capture and DRM page-flips

- Fixed a VRAM/GTT leak in `zwlr_export_dmabuf_v1` (`send_dmabuf`) where every captured frame allocated a DRM dumb buffer without calling `destroy_dumb_buffer`, exhausting GPU memory under continuous capture (e.g., OBS `wlrobs-dmabuf`). Fallback dumb buffers are now always destroyed via an RAII guard immediately after PRIME fd export.
- Switched `zwlr_export_dmabuf_v1` on the DRM/GBM backend (`finish_exports_from_gbm`) to zero-copy export of the committed scanout `gbm::BufferObject` (preserving DRM format modifiers, multi-plane layouts, `lseek` DMA-BUF sizes, and `Flags::Transient`), removing the per-frame synchronous `glReadPixels` stall and CPU copy.
- Changed `zwlr_export_dmabuf_manager_v1.capture_output` to mark only the targeted output dirty (`mark_output_named_dirty`) instead of redrawing every monitor, and added `Dispatch::destroyed` cleanup for abruptly disconnected capture clients.
- Drained already-ready DRM page-flip events non-blockingly (`drain_drm_events`) before checking `page_flip_deadline` so a slow frame on one monitor cannot prematurely release a live scanout front buffer on another, and marked outputs dirty to retry after a failed `page_flip`.

## Snap preview curve

- Simplified `CubicBezier::eval` in `src/view/snap.rs` to a 32-step bisection solver (removing the redundant derivative/Newton path) and expanded unit test coverage for non-finite curve parameters and live `SnapPreview::frame_at` transitions.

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
