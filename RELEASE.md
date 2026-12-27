# Gefach 0.1.10

0.1.10 keeps Vesktop painting, and `ResizeTo` changes only the side you name.

## Vesktop

- Electron 45 (Vesktop, Chromium 156) switches every dmabuf to explicit sync when the compositor advertises `wp_linux_drm_syncobj_manager_v1`, and then it does not listen for `wl_buffer.release`. A frame with no acquire fence also has no release point, so that buffer never comes back. Once the pool is empty the window stays on the last picture. Clicks and sound still work. Gefach no longer advertises that global. Vesktop uses implicit sync again and receives `wl_buffer.release`.
- Electron will not commit the next frame until `wl_surface.frame` is answered. A callback on a surface this refresh did not paint is answered too, so a culled subsurface cannot stall the window.
- A missing page-flip event used to leave the output waiting. After three refreshes plus 40 ms Gefach paints again.

## ResizeTo

- `ResizeTo` with only `height`, or only `width`, filled the other side with 0 and then sent at least 1 pixel. `height="720"` made the window 1 pixel wide: off the screen, still listed in the switcher, still playing sound. The omitted side now keeps its current size. An explicit size stays at least 100 by 60. Maximize, fullscreen, and snap are cleared first, so a following `MoveToCenter` does not put the old size back.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins` (add `--no-default-features` for a pure DRM/headless build without `winit-backend`). A compositor that is already running does not pick this up until it is replaced.
