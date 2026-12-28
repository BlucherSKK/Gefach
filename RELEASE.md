# Gefach 1.0.2

1.0.2 is a maintenance update on the 1.0 line. An `rc.xml` from 1.0.0 or 1.0.1 still loads. A compositor that is already running does not pick this up until it is replaced.

## Session and protocol fixes

`<environment>` entries from `rc.xml` are now exported to D-Bus and `systemd --user` on startup and on `Reconfigure` (`W-S-r` / `SIGHUP`), alongside the built-in session variables. D-Bus- and systemd-activated applications now see overrides configured in `rc.xml` (such as `MANGOHUD=0` when `/etc/environment` sets `MANGOHUD=1`).

While a session is locked via `ext-session-lock-v1`, `sync_keyboard_focus` moves keyboard focus to a live lock surface (or clears it) instead of returning early and leaving focus on the desktop window behind the lock. Focus is re-synced on lock, `get_lock_surface`, and `unlock_and_destroy`.

`wl_output` and `zxdg_output_v1` updates are skipped when the output state has not changed, and `name`/`description` are sent only on initial bind. `wp_fractional_scale_v1.preferred_scale` is no longer re-sent when the preferred scale has not changed.

Internal Wayland back-references in `xdg_shell`, `layer_shell`, `output`, and `compositor` (subsurfaces and fractional-scale handles) now use weak resource references, breaking `Arc` cycles when a `Display` is dropped with clients still connected. `EglDevice::surfaceless()` falls back to `EGL_PBUFFER_BIT` configs when surfaceless Mesa exposes no window configs.

## Tests and QA

- **Surfaceless GLES2 (`tests/gles_surfaceless_tests.rs`, 5 tests, Mesa `llvmpipe`):** verifies that a released `wl_shm` texture stays visible after 150 idle frames on another workspace, pixel-exact output across all 8 `wl_output::Transform` values with `wp_viewport` source crop, `read_pixels_xrgb` buffer reuse and output-transform unrotation, `ext_image_copy_capture` full vs partial blit with single-output dirty tracking, and opaque fullscreen SHM occlusion after the SHM buffer is released.
- **Protocol FSM (`tests/protocol_fsm_tests.rs`, 6 tests):** verifies `<action name="If">` predicates and `<else>` fallback, pointer `enter` restoration after closing an overlay layer surface without mouse motion, cursor motion dirtying only intersected outputs (including across a two-monitor seam), `ext_idle_notify_v1` exact deadlines and minimized/other-workspace inhibitor scoping, the `page_flip_flags` tearing truth table, and `ext_session_lock_v1` security invariants (focus isolation and keeping the session locked if the locker disconnects without unlocking).
- **Release workflow checks (`.github/workflows/build-linux-x86_64.yml`, manual `workflow_dispatch`):** runs `rustfmt --check` on both the root crate and `crates/xkbcommon`, splits test execution into Unit tests (`--lib`, `--bins`, `core_tests`, `lifecycle_leak_tests`, `proptest_invariants`, plus `cargo check --features winit-backend` on `x86_64`), GLES surfaceless (`EGL_PLATFORM=surfaceless`, `LIBGL_ALWAYS_SOFTWARE=1`, `GALLIUM_DRIVER=llvmpipe` with `libgl1-mesa-dri`), and Protocol FSM on both `x86_64` and `aarch64`, and verifies via `ldd` that `gefach` and `gefnag` do not link `libxkbcommon` or `pixman`.
- **Manual QA workflow (`.github/workflows/qa.yml`, `workflow_dispatch`) and unit coverage:** adds a unified manual QA pipeline producing a single `QA-REPORT` artifact (4 `cargo-fuzz` targets, `llvm-cov` branch coverage HTML report, `ASan`/`LSan`, `Miri`, and a `cargo-mutants` matrix for `ssd`, `snap`, `input`, and `data_device`), along with expanded unit and leak-regression tests across those modules, `config::session`, `wayland::output`, and `wayland::compositor`.

## Install

Download one of these archives from the release and run `./install.sh`:

- `gefach-<tag>-linux-x86_64.tar.gz` — glibc, x86_64. This is the archive `gefach-bin` on the AUR installs.
- `gefach-<tag>-linux-aarch64.tar.gz` — glibc, aarch64. This is the architecture of an IdeaPad Slim 5 on Snapdragon X1.

## Not in this release

Screen capture is still shared memory. DMA-BUF capture is not advertised. The cursor is still drawn by the compositor, not by a DRM cursor plane. libinput, udev, and libseat are still the C libraries. resvg, tiny-skia, drm, gbm, and glow are still the drawing and modesetting stack. Adaptive sync is parsed and not sent to the driver.

Manual release checks do not yet include `clippy -D warnings`, `shellcheck`/`py_compile` for `clients/`, or a `readelf` `NEEDED` whitelist and ELF size ceiling; `vkms`/`uinput` DRM runs and QEMU soak/golden-image gates are not part of this release.
