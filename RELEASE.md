# Gefach 0.1.2

0.1.2 adds `xdg_toplevel_drag_v1` on top of the drag-and-drop from 0.1.1. A dragged tab can become a window that follows the pointer and stays where the button is released.

## A tab dragged onto the desktop becomes a window

Firefox and Chromium detach a tab by starting a normal drag and attaching a new toplevel to it. The compositor is what moves that toplevel. Gefach now advertises `xdg_toplevel_drag_manager_v1`.

While the button is held, the attached window tracks the pointer. The offset in `attach` is the point of the window that stays under the cursor, measured from the window geometry. The attached window is not a drop target, so the drag can still enter the window underneath and a tab can be dropped back onto a tab strip. Escape cancels the drag; the client deletes the new window. Releasing the button away from a surface that accepted the drop finishes the drag with `dnd_drop_performed` and `dnd_finished`, and the window remains where the move ended, including screen-edge snap.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins`.
