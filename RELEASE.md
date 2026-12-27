# Gefach 0.1.11

0.1.11 centers a window on the size it actually shows after `ResizeTo`.

## ResizeTo and MoveToCenter

- `ResizeTo` followed by `MoveToCenter` placed the window using the size already on screen. The configure reaches the client later. mpv then commits the video frame, not the requested box: a vertical video keeps the height and narrows the width to the picture. The top-left corner stayed put, so the window sat up and to the left of the center. Naming a width as well moves both sides, which is why the window shifted left and up.
- The center now uses the size from that configure until the client applies it. For two seconds after `MoveToCenter`, a committed size that differs is centered again. That covers every client, not only mpv. Dragging the window, or any other action, cancels the correction. A later `MoveToCenter` uses the size on screen, not the old configure.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A compositor that is already running does not pick this up until it is replaced.
