# Gefach 1.0.31

1.0.31 is a hotfix for 1.0.30. The 1.0.30 release introduced a PZDCguard GL cache regression that hid the cursor and made dockapps flicker; upgrading from 1.0.30 is strongly recommended. It also carries all 1.0.30 changes: `PZDCguard`, `zwp_pointer_constraints_v1`, the `gfmix` login fix, parser hardening, and the headless/winit fixes below. `Cargo.toml` stays 0.1.0.

## PZDCguard degraded mode

- Added the `<PZDCguard>` section to `rc.xml`:
  ```xml
  <PZDCguard>
    <gracefulDegradation>yes</gracefulDegradation>
    <retryMs>2000</retryMs>
  </PZDCguard>
  ```
  `gracefulDegradation` defaults to `yes`; `retryMs` defaults to `2000` ms and is clamped to 100..3600000 ms.
- When a fallible allocation fails (retained CPU buffer pool / `PixelBuffer`, GL texture upload, readback buffer, software renderer), Gefach enters degraded mode immediately. It checks recovery every `retryMs`; recovery requires at least 256 MiB of `MemAvailable` and a successful probe allocation.
- Degraded mode switches directly to the second-stage visual profile:
  - burn-my-window, snap preview, switcher preview/thumbnails, workspace OSD and boot splash animations are disabled;
  - `disableFloatingRender` is forced on, so a moved or resized window is drawn as an outline without its client contents;
  - server-side window decorations use plain solid borders and titlebars instead of SSD textures, gradients, rounded corners and shadows;
  - every dockapp is switched through ABI v2 to PZDC mode, redrawn once with the built-in `CHECK RAM|VRAM` texture, and frozen until normal mode returns.
- Activation posts a D-Bus notification: `PZDCguard activated: CHECK RAM|VRAM`.
- Runtime control:
  - `gefach --debug=pzdc` forces PZDCguard on and holds it until released (uses `GEFACH_PID`, like `--exit` and `--reconfigure`);
  - `gefach --debug=nopzdc` leaves PZDCguard and restores normal rendering.
- Memory reuse: `PixelBytes`/`PixelBuffer` use a retained CPU free-list (internal 32 MiB cap), readback buffers are kept allocated for reuse, and optional GPU texture caches are tracked against an internal 128 MiB budget with LRU eviction of idle surface textures.
- Dockapp ABI is now version 2: `DockappDescriptor::set_pzdc_mode` plus `gefach_dockapp_abi::pzdc::PzdcState`. All seven bundled dockapps implement it; previously built dockapp `.so` files must be rebuilt for version 1.0.30.

## Fixes

- Fixed the 1.0.30 cursor and dockapp regression in the GL pixel cache. PZDCguard releases CPU pixel copies after uploading them to a GL texture; `draw_pixel_buffer` then skipped every cached `PixelBuffer` because its CPU bytes were empty, even though the texture was still cached. The cursor disappeared after its first frame and dockapp tiles flickered as they were redrawn. Cached textures now keep drawing after CPU copy release, and a surfaceless-EGL regression test renders the same released buffer on two consecutive frames.
- `zwp_pointer_constraints_v1` is now fully implemented (fixes #1). `lock_pointer` and `confine_pointer` track `locked`/`unlocked` and `confined`/`unconfined` state, honor oneshot and persistent lifetimes, enforce the intersection of the constraint region and the surface input region, apply double-buffered `set_region` and `set_cursor_position_hint` on `wl_surface.commit`, freeze the pointer while locked, clamp confined motion, and reject duplicate constraints with `already_constrained`. Relative motion is still delivered under pointer lock and is followed by `wl_pointer.frame`, so SDL3/gamescope relative mode works; unlock warps to the cursor position hint without emitting relative motion.
- `gfmix` no longer stays at 50% for volume and microphone after a reboot. The first audio poll during login can run before PipeWire/PulseAudio is ready; failed polls now explicitly emit an empty result, and `DockappWorkerPool` always delivers an empty `WorkerResult` if a task emits nothing, clearing `in_flight` so the next tick retries.
- Configuration parsers no longer panic on multibyte UTF-8 values found by fuzzing: `parse_duration_ms` (`<burnMyWindow duration>`) and `Rgba::parse` (`themerc` colors) now slice safely by bytes/ASCII.
- Headless backend now handles `pending_reconfigure`, so SIGHUP / `--reconfigure` reloads configuration and emits the reconfigure notification.
- The winit backend preserves and restores the outer `WAYLAND_DISPLAY`, `WAYLAND_SOCKET`, `DISPLAY`, and `XAUTHORITY` environment variables before creating its own event loop.

## QA and tests

- Added `gles_surfaceless_tests::released_pixel_buffer_texture_is_redrawn_from_cache`, which reproduces the 1.0.30 invisible-cursor/flickering-dockapp regression with a released CPU buffer and verifies the cached texture is drawn on the next frame.
- Added protocol-level regression tests for pointer lock/confine: relative motion and frame delivery while locked, frozen cursor and working buttons, double-buffered region and cursor hint commits, region/input-region intersection, region-change warping, oneshot/persistent reactivation, surface-destroy and focus-loss cleanup, and `already_constrained`.
- Added broad unit coverage for `rcxml`, `actions`, `keybind`, `mousebind`, `dockapps::layout`, `output::layout`, `view::placement`, `theme::color`, `input`, `view::ssd`, and `PZDCguard`/buffer-pool/ABI behavior.
- Equivalent mutants are documented and excluded in `.cargo/mutants.toml`; the manual QA workflow now builds mutants reports in an always-running step with a bounded mutation timeout.
- The manual QA workflow covers preflight, five fuzz targets, workspace coverage, ASan/LSan, Miri, runtime smoke tests (headless, Xwayland, D-Bus notification, winit under Xvfb), and cargo-mutants.
- Local heavy checks such as `cargo mutants` are intentionally not run on developer machines; they are CI/QA workflow only.
- For 1.0.31, `cargo fmt -- --check` (root and `crates/xkbcommon`), `gles_surfaceless_tests` (9 tests), and `cargo test --workspace --lib --locked` pass; the hotfix has not been manually verified on a live DRM session.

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

The 1.0.31 hotfix is covered by surfaceless EGL and workspace unit tests, but a live DRM session check of the cursor and dockapps was not performed as part of this release. 1.0.30 binaries remain affected by the pixel-cache regression and should not be used. PZDCguard does not reserve or lock memory with `mlock`; it reuses already allocated buffers and disables optional rendering rather than forcing the kernel to keep pages resident. Automatic recovery is conservative and stays degraded while less than 256 MiB is available or allocations fail. Live DRM/OOM stress testing, a real notification-daemon round-trip, and geometry/rendering checks on physical multi-GPU hardware are not part of this release. The existing limitations from 1.0.29 remain: there is no dumb-buffer or software-only compositor mode, EGL is not loaded with `dlopen`, portal screen capture is shared-memory based (zero-copy DMA-BUF export is implemented for `zwlr_export_dmabuf_v1` on DRM/GBM), the cursor is drawn by the compositor, and libinput/udev/libseat are still C libraries. Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
