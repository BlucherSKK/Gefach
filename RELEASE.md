# Gefach 1.0.15

1.0.15 is a packaging release that adds ready-to-install Debian (`amd64`) and Armbian / Debian (`arm64`) `.deb` packages to GitHub Releases. There are no compositor runtime or `rc.xml` changes since 1.0.14; existing 1.0.0 through 1.0.14 configurations continue to load unchanged.

## Debian & Armbian packaging

- Added `build-deb-debian` (`amd64`) and `build-deb-armbian` (`arm64`) jobs to the release workflow (`.github/workflows/build-linux-x86_64.yml`), building and install-verifying `gefach_<version>-1_amd64.deb` and `gefach_<version>-1_arm64.deb` (plus `.sha256` files) inside `rust:1-bookworm` (Debian 12 Bookworm / glibc 2.36) for compatibility with Debian Bookworm/Trixie/Sid, Ubuntu 24.04+, and Armbian Bookworm/Trixie/Noble.
- Added `packaging/debian/` (`build_deb.py`, `generate_debian.py`, `common.py`, `send_bts_mail.py`, and `man(1)` pages for `gefach`, `gefnag`, `gefach-sensible-terminal`, and `gefach-config-wizard`): `.deb` packages resolve exact runtime shared-library dependencies via `dpkg-shlibdeps`, mark `/etc/xdg/gefach/{rc.xml,menu.xml,themerc-override}` as conffiles, and omit the Arch-only `gefach-update-wizard`.
- Added the manual `Publish Debian Mentors / BTS` workflow (`.github/workflows/publish-debian-mentors.yml`) for `3.0 (quilt)` Debian `sid` source packaging, `lintian` checks, GPG-signed uploads to `mentors.debian.net`, and Debian BTS ITP/RFS emails.

## Documentation

- Added labeled animated GIF previews for 8 `<burnMyWindow>` themes (`docs/animations/*.gif`) to `README.md`, `README.ru.md`, and `README.de.md`.

## Install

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
