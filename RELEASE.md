# Gefach 0.1.2

0.1.2 is the protocol release. A dragged tab can become a window, and Gefach now speaks the Wayland protocols labwc uses for panels, text input, gestures, color, and DRM. Two labwc pieces are not in this release: XWayland, which is an X11 server rather than a global, and `wl_drm`, which current Mesa replaces with `zwp_linux_dmabuf_v1`.

## A tab dragged onto the desktop becomes a window

Firefox and Chromium detach a tab by starting a normal drag and attaching a new toplevel to it. The compositor is what moves that toplevel. Gefach advertises `xdg_toplevel_drag_manager_v1`.

While the button is held, the attached window tracks the pointer. The offset in `attach` is the point of the window that stays under the cursor, measured from the window geometry. The attached window is not a drop target, so the drag can still enter the window underneath and a tab can be dropped back onto a tab strip. Escape cancels the drag; the client deletes the new window. Releasing the button away from a surface that accepted the drop finishes the drag with `dnd_drop_performed` and `dnd_finished`, and the window remains where the move ended, including screen-edge snap.

## Panels and windows

`zwlr_foreign_toplevel_manager_v1` lists normal windows for a taskbar. Activate, minimize, close, and fullscreen use the same actions as keybinds. `ext_workspace_manager_v1` lists Gefach workspaces; a panel can activate one, and the manager `commit` switches to it. `xdg_toplevel_icon_v1` stores a client icon and the window switcher prefers that icon. `xdg_wm_dialog_v1` marks a modal dialog so keyboard focus stays inside it. `zxdg_exporter` and `zxdg_importer`, versions 1 and 2, let one client parent a window to a surface exported by another.

## Text, pointing devices, and sandboxes

`zwp_text_input_v3` and `zwp_input_method_v2` relay the focused text field to one input method. While the method holds the keyboard grab, keybinds still run and the text client does not also receive those keys. `zwp_tablet_manager_v2` reports pen tools and pad buttons. `zwp_pointer_gestures_v1` forwards swipe, pinch, and hold from the touchpad to the surface under the pointer. A touchscreen adds the `wl_touch` seat capability on the first contact. `zwlr_virtual_pointer_v1` and `zwp_virtual_keyboard_v1` inject events through the normal pointer and keyboard path. `wp_security_context_manager_v1` records sandbox metadata and hides privileged globals from that client.

## Frames, color, and idle

`wp_presentation` reports each painted frame on the monotonic clock. `wp_alpha_modifier_v1` multiplies a surface, including in the GLES and software renderers. A fullscreen surface that asks `wp_tearing_control_v1` for asynchronous presentation skips the compositor's frame pacing. `wp_color_manager_v1` advertises sRGB with perceptual intent and rejects ICC profiles, scRGB, and BT.2100. `wp_color_representation_v1` accepts premultiplied electrical alpha with identity coefficients. `zwp_idle_inhibit_manager_v1` and `ext_idle_notifier_v1` track user input on a one-second timer, so an idle notification fires while the desktop is not redrawing. `wl_fixes` destroys a registry object the client no longer needs.

## DRM

After a DRM node is open, Gefach advertises `wp_linux_drm_syncobj_manager_v1` and waits on the acquire point before sampling a buffer, then signals the release point when the frame is presented. `wp_drm_lease_device_v1` hands the client a second, non-master fd for the same node and lists no connectors, so the desktop CRTC stays with the compositor. `zwlr_gamma_control_manager_v1` stores a gamma ramp and the DRM backend applies it. `zwlr_export_dmabuf_manager_v1` returns the same pixels as a screenshot, wrapped in a dumb buffer and a PRIME fd.

## Install

Download `gefach-<tag>-linux-x86_64.tar.gz` from this release and run `./install.sh`, or build from the tag with `cargo build --release --bins`.
