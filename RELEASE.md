# Gefach 0.1.6

0.1.6 keeps a compositor keybind inside Gefach. Super+Shift+R reconfigured the session and still reached the terminal.

## Keyboard

- A keybind such as `W-S-r` intercepted the key press and forwarded the key release. The focused client still had Super and Shift down, so the terminal handled the same chord.
- The release of a key whose press was taken by a keybind is no longer delivered. An unbound key is still sent on both press and release.
- Super and Shift themselves are still forwarded, so a modifier does not stay stuck in the client after the chord.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`).
