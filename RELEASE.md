# Gefach 0.1.1

0.1.1 is a fix release on top of 0.1.0. Two desktop gestures that 0.1.0 dropped on the floor now finish the way the client asked.

## Notifications stay in the notification daemon

A client can ask the compositor to raise a window through `xdg_activation_v1`. Telegram was doing that for an incoming notification, so the chat window unfolded and took focus, and mako never got to show the notification.

Gefach now accepts an activation token only when its serial belongs to a key or a pointer button from the last five seconds. A token that arrives with a notification is ignored: the window stays minimized, and it is not raised. A click or a key press still produces a token the compositor will honor, so a notification daemon can focus the chat when you activate that notification.

## File drag-and-drop

`wl_data_device` used to carry the clipboard only. `start_drag` was ignored, so a file dragged out of Nemo never entered the window under the pointer and Nemo never heard that the drop finished.

A held pointer button now runs the drag. The window under the cursor receives `enter`, `motion`, and, on release, `drop`. The source receives `dnd_drop_performed`, and `dnd_finished` after the target calls `finish`. Offered types such as `text/uri-list` and `x-special/gnome-copied-files` are passed through. Copy, Move, and Ask are chosen from the actions both sides offer. The target's preferred action wins. Ctrl selects Copy, Shift selects Move, and Ctrl+Shift selects Ask, when that action is one of the offered ones. The drag icon follows the pointer, using the surface offset as the grab point. Escape cancels the drag. A surface that rejects the type or the action cancels the source instead of reporting a successful drop.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins`.
