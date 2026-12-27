# Gefach 0.1.4

0.1.4 is a performance, memory, and binary-size release. It stops idle redraw loops, fixes server-side decoration re-rasterization on every client commit, releases textures and DMA-BUF images promptly when surfaces disappear, removes hot-path clones and allocations, and trims dependencies and release ELF sizes.

## Event-Driven Redraw & Idle Power

- Rendering is now driven by per-output damage flags (`needs_redraw`) and dirty bits for taskbar/workspace and Xwayland synchronization instead of redrawing every 1–16 ms on a static desktop.
- When all outputs are clean and no page flip or capture request is pending, the DRM event loop sleeps until real input, Wayland traffic, or the next active timer (cursor auto-hide or workspace OSD expiration).
- DRM framebuffer handles are cached per GBM buffer object in `CrtcSurface::fb_cache` and destroyed only on modeset or shutdown, removing per-frame `add_framebuffer` / `destroy_framebuffer` ioctl churn.
- `wl_surface.frame` callbacks are sent only to surfaces actually presented on the rendered output (no longer waking minimized or off-workspace clients across every monitor).
- `xwayland` lazy mode now watches its listen socket directly inside `calloop` instead of spawning a polling thread (`gefach-xlisten`).

## SSD, GLES2, VRAM & Zero-Copy Buffers

- Removed unconditional `mark_ssd_dirty()` on every `wl_surface.commit`; the SSD titlebar cache now uses a `Copy` key driven by `title_serial` (incremented only when a window title actually changes), width, active/maximized/shaded state, hovered button, and decoration metrics.
- Side and bottom window borders are emitted as textureless `RenderItem::Solid` quads instead of three separate `Pixmap` uploads and GPU textures per window.
- `tiny-skia` surfaces (SSD titlebars, menus, workspace OSD, and window-switcher OSD) transfer ownership via `PixelBuffer::from_pixmap` (`Fourcc::ABGR8888`) with zero copies and zero byte-swapping; `SoftwareRenderer` supports `ABGR8888`/`XBGR8888` directly.
- `GlesRenderer` now caches attribute locations (`a_pos` on slot `0`, `a_uv`/`a_color` on slot `1`), batches contiguous `RenderItem::Solid` quads of any color into a single dynamic VBO draw call, uploads tightly packed `wl_shm` buffers via zero-copy `Cow::Borrowed`, and updates matching `wl_shm` textures in place with `glTexSubImage2D`.
- Texture and `EGLImageKHR` eviction now drops entries when a `PixelBuffer` owner is released (`Weak`) or a `WlSurface` is destroyed/idle instead of holding up to 256 stale entries and wiping the whole cache; explicit `cleanup()` runs on GPU and Winit shutdown.
- Output viewport culling skips off-screen items, and opaque fullscreen windows skip occluded background/bottom layers and covered views underneath.

## Hot Paths, Fonts, Icons & xkbcommon

- Eliminated per-frame `RcXml`, `Theme`, and `FontRenderer` clones in scene collection, per-frame `RcXml` clone in `refresh_outputs_and_notify`, per-key `keybinds` cloning in `handle_keyboard`, and unconditional `xwayland::sync_views` on pointer hover.
- Pointer motion now runs `view_under` once per event, avoids heap allocations in `output_index_at_point`, `clamp_cursor`, `layout_buttons` (fixed stack array), and `surface_hit_test` (no `RegionState` clone), and interactive resize only sends `xdg_toplevel.configure` when the rounded size actually changes.
- Removed `fontdb`: `FontRenderer` discovers a single system TTF/OTF file directly (filename match plus lightweight SFNT `name` table check), truncates labels with single-pass $O(N)$ `ellipsize_cow`, and caches rasterized glyph alpha masks (capped at 512 entries).
- `AppIconCache` shares parsed `ThemeIndex` values via `Arc` and decodes/scales/premultiplies PNG icons in a single pass.
- `crates/xkbcommon` now packs its 2,402 keysym names into zero-relocation static tables (`KEYSYM_STR_BLOB`, `KEYSYM_ENTRIES`, `KEYSYM_LOWER_ORDER`, `KEYSYM_VALUE_ORDER`), removing the heap-allocated `LOWER_KEYSYM_MAP` and avoiding `xkeysym` name-table lookups; `KeyboardState` caches a single sealed `memfd` for the active XKB keymap and shares it across clients.
- `gefnag` now renders directly into a `memfd_create` + `mmap` SHM buffer instead of creating a temporary file and copying via `write_all`.

## Dependencies & Binary Size

- Made `winit` optional behind the `winit-backend` feature (enabled by default, without `wayland-csd-adwaita`), disabled unused default features on `resvg`, replaced `clap` and regex-backed `tracing-subscriber/env-filter` with lightweight built-in CLI and `RUST_LOG` parsers, and unified event-loop setup in `src/main.rs`.
- Release profile now uses `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, and `strip = "symbols"`.
- Measured release binary sizes on `x86_64-unknown-linux-gnu`:
  - `gefach` (default, with `winit-backend`): **9.2 MiB → 6.5 MiB** (`6,720,560` bytes)
  - `gefach` (`--no-default-features`, pure DRM + headless): **9.2 MiB → 4.9 MiB** (`5,096,608` bytes)
  - `gefnag`: **2.4 MiB → 1.1 MiB** (`1,055,920` bytes)

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`).
