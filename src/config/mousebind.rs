// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
//! Openbox-compatible mouse binding contexts, buttons, events, and defaults.

use crate::actions::Action;
use crate::config::keybind::Modifiers;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseContext {
    None,
    Frame,
    Titlebar,
    Title,
    Border,
    TLCorner,
    TRCorner,
    BLCorner,
    BRCorner,
    Top,
    Bottom,
    Left,
    Right,
    Close,
    Maximize,
    Iconify,
    WindowMenu,
    Shade,
    AllDesktops,
    Client,
    Desktop,
    Root,
    All,
}

impl MouseContext {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "frame" => Some(Self::Frame),
            "titlebar" => Some(Self::Titlebar),
            "title" => Some(Self::Title),
            "border" => Some(Self::Border),
            "tlcorner" => Some(Self::TLCorner),
            "trcorner" => Some(Self::TRCorner),
            "blcorner" => Some(Self::BLCorner),
            "brcorner" => Some(Self::BRCorner),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "close" => Some(Self::Close),
            "maximize" => Some(Self::Maximize),
            "iconify" => Some(Self::Iconify),
            "windowmenu" | "menu" => Some(Self::WindowMenu),
            "shade" => Some(Self::Shade),
            "alldesktops" | "omnipresent" | "desk" => Some(Self::AllDesktops),
            "client" => Some(Self::Client),
            "desktop" => Some(Self::Desktop),
            "root" => Some(Self::Root),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Returns whether a binding registered on `self` applies when the pointer hits `target`.
    pub fn matches_target(self, target: MouseContext) -> bool {
        if self == target || self == MouseContext::All {
            return true;
        }
        match (self, target) {
            (MouseContext::Titlebar, MouseContext::Title) => true,
            (
                MouseContext::Border,
                MouseContext::Top
                | MouseContext::Bottom
                | MouseContext::Left
                | MouseContext::Right
                | MouseContext::TLCorner
                | MouseContext::TRCorner
                | MouseContext::BLCorner
                | MouseContext::BRCorner,
            ) => true,
            (
                MouseContext::Frame,
                MouseContext::Client
                | MouseContext::Titlebar
                | MouseContext::Title
                | MouseContext::Border
                | MouseContext::Top
                | MouseContext::Bottom
                | MouseContext::Left
                | MouseContext::Right
                | MouseContext::TLCorner
                | MouseContext::TRCorner
                | MouseContext::BLCorner
                | MouseContext::BRCorner
                | MouseContext::Close
                | MouseContext::Maximize
                | MouseContext::Iconify
                | MouseContext::WindowMenu
                | MouseContext::Shade
                | MouseContext::AllDesktops,
            ) => true,
            (MouseContext::Root, MouseContext::Desktop) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Side,
    Extra,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
}

impl MouseButton {
    /// Convert a Linux evdev button code to `MouseButton`.
    pub fn from_evdev(code: u32) -> Option<Self> {
        match code {
            0x110 => Some(Self::Left),   // BTN_LEFT
            0x111 => Some(Self::Right),  // BTN_RIGHT
            0x112 => Some(Self::Middle), // BTN_MIDDLE
            0x113 => Some(Self::Side),   // BTN_SIDE
            0x114 => Some(Self::Extra),  // BTN_EXTRA
            _ => None,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "left" | "1" => Some(Self::Left),
            "middle" | "2" => Some(Self::Middle),
            "right" | "3" => Some(Self::Right),
            "side" | "4" => Some(Self::Side),
            "extra" | "5" => Some(Self::Extra),
            "up" => Some(Self::ScrollUp),
            "down" => Some(Self::ScrollDown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseAction {
    Press,
    Release,
    Click,
    DoubleClick,
    Drag,
    Scroll,
}

impl MouseAction {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "press" => Some(Self::Press),
            "release" => Some(Self::Release),
            "click" => Some(Self::Click),
            "doubleclick" => Some(Self::DoubleClick),
            "drag" => Some(Self::Drag),
            "scroll" => Some(Self::Scroll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MouseBind {
    pub context: MouseContext,
    pub modifiers: Modifiers,
    pub button: MouseButton,
    pub action: MouseAction,
    pub actions: Vec<Action>,
}

impl MouseBind {
    pub fn parse_button_spec(spec: &str) -> Option<(Modifiers, MouseButton)> {
        let mut mods = Modifiers::empty();
        let parts: Vec<&str> = spec.split('-').collect();
        if parts.is_empty() {
            return None;
        }
        let btn_part = parts[parts.len() - 1];
        for &m in &parts[..parts.len() - 1] {
            match m {
                "W" => mods |= Modifiers::SUPER,
                "A" => mods |= Modifiers::ALT,
                "S" => mods |= Modifiers::SHIFT,
                "C" => mods |= Modifiers::CTRL,
                "M" => mods |= Modifiers::META,
                "H" => mods |= Modifiers::HYPER,
                _ => return None,
            }
        }
        let button = MouseButton::from_name(btn_part)?;
        Some((mods, button))
    }

    pub fn parse_scroll_spec(direction: &str) -> Option<(Modifiers, MouseButton)> {
        let (mods, base) = Self::parse_button_spec(direction)?;
        let btn = match base {
            MouseButton::ScrollUp | MouseButton::ScrollDown => base,
            MouseButton::Left => MouseButton::ScrollLeft,
            MouseButton::Right => MouseButton::ScrollRight,
            _ => return None,
        };
        Some((mods, btn))
    }
}

/// Default mousebindings matching gefach.
pub fn default_mousebinds() -> Vec<MouseBind> {
    let mut binds = Vec::new();
    let mut add = |ctx: MouseContext, spec: &str, act: MouseAction, actions: Vec<Action>| {
        let parsed = if act == MouseAction::Scroll {
            MouseBind::parse_scroll_spec(spec)
        } else {
            MouseBind::parse_button_spec(spec)
        };
        if let Some((modifiers, button)) = parsed {
            binds.push(MouseBind {
                context: ctx,
                modifiers,
                button,
                action: act,
                actions,
            });
        }
    };

    // Window frame & border dragging
    add(MouseContext::Border, "Left", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Border, "Left", MouseAction::Drag, vec![Action::Resize]);
    add(MouseContext::Frame, "W-Left", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Frame, "W-Left", MouseAction::Drag, vec![Action::Move]);
    add(MouseContext::Frame, "W-Right", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Frame, "W-Right", MouseAction::Drag, vec![Action::Resize]);
    add(MouseContext::Frame, "A-Left", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Frame, "A-Left", MouseAction::Drag, vec![Action::Move]);
    add(MouseContext::Frame, "A-Right", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Frame, "A-Right", MouseAction::Drag, vec![Action::Resize]);

    // Titlebar interactions
    add(MouseContext::Titlebar, "Left", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(
        MouseContext::Titlebar,
        "Right",
        MouseAction::Click,
        vec![Action::ShowMenu {
            menu: "client-menu".to_string(),
            at_cursor: true,
        }],
    );
    add(MouseContext::Title, "Left", MouseAction::Drag, vec![Action::Move]);
    add(
        MouseContext::Title,
        "Left",
        MouseAction::DoubleClick,
        vec![Action::ToggleMaximize {
            horizontal: true,
            vertical: true,
        }],
    );
    add(MouseContext::Titlebar, "Up", MouseAction::Scroll, vec![Action::Unfocus, Action::Shade]);
    add(MouseContext::Titlebar, "Down", MouseAction::Scroll, vec![Action::Unshade, Action::Focus]);

    // Titlebar buttons
    add(MouseContext::Iconify, "Left", MouseAction::Click, vec![Action::Iconify]);
    add(
        MouseContext::Maximize,
        "Left",
        MouseAction::Click,
        vec![Action::ToggleMaximize {
            horizontal: true,
            vertical: true,
        }],
    );
    add(MouseContext::Close, "Left", MouseAction::Click, vec![Action::Close]);
    add(
        MouseContext::WindowMenu,
        "Left",
        MouseAction::Click,
        vec![Action::ShowMenu {
            menu: "client-menu".to_string(),
            at_cursor: true,
        }],
    );
    add(MouseContext::Shade, "Left", MouseAction::Click, vec![Action::ToggleShade]);
    add(MouseContext::AllDesktops, "Left", MouseAction::Click, vec![Action::ToggleOmnipresent]);

    // Client click focuses/raises
    add(MouseContext::Client, "Left", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Client, "Right", MouseAction::Press, vec![Action::Focus, Action::Raise]);
    add(MouseContext::Client, "Middle", MouseAction::Press, vec![Action::Focus, Action::Raise]);

    // Desktop / root menu & workspace scroll
    add(
        MouseContext::Root,
        "Right",
        MouseAction::Click,
        vec![Action::ShowMenu {
            menu: "root-menu".to_string(),
            at_cursor: true,
        }],
    );
    add(
        MouseContext::Root,
        "Up",
        MouseAction::Scroll,
        vec![Action::GoToDesktop {
            to: "left".to_string(),
            wrap: true,
        }],
    );
    add(
        MouseContext::Root,
        "Down",
        MouseAction::Scroll,
        vec![Action::GoToDesktop {
            to: "right".to_string(),
            wrap: true,
        }],
    );

    binds
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_CONTEXTS: [MouseContext; 23] = [
        MouseContext::None,
        MouseContext::Frame,
        MouseContext::Titlebar,
        MouseContext::Title,
        MouseContext::Border,
        MouseContext::TLCorner,
        MouseContext::TRCorner,
        MouseContext::BLCorner,
        MouseContext::BRCorner,
        MouseContext::Top,
        MouseContext::Bottom,
        MouseContext::Left,
        MouseContext::Right,
        MouseContext::Close,
        MouseContext::Maximize,
        MouseContext::Iconify,
        MouseContext::WindowMenu,
        MouseContext::Shade,
        MouseContext::AllDesktops,
        MouseContext::Client,
        MouseContext::Desktop,
        MouseContext::Root,
        MouseContext::All,
    ];

    #[test]
    fn every_mouse_context_name_maps_and_unknown_is_none() {
        for (name, expected) in [
            ("frame", MouseContext::Frame),
            ("titlebar", MouseContext::Titlebar),
            ("title", MouseContext::Title),
            ("border", MouseContext::Border),
            ("tlcorner", MouseContext::TLCorner),
            ("trcorner", MouseContext::TRCorner),
            ("blcorner", MouseContext::BLCorner),
            ("brcorner", MouseContext::BRCorner),
            ("top", MouseContext::Top),
            ("bottom", MouseContext::Bottom),
            ("left", MouseContext::Left),
            ("right", MouseContext::Right),
            ("close", MouseContext::Close),
            ("maximize", MouseContext::Maximize),
            ("iconify", MouseContext::Iconify),
            ("windowmenu", MouseContext::WindowMenu),
            ("menu", MouseContext::WindowMenu),
            ("shade", MouseContext::Shade),
            ("alldesktops", MouseContext::AllDesktops),
            ("omnipresent", MouseContext::AllDesktops),
            ("desk", MouseContext::AllDesktops),
            ("client", MouseContext::Client),
            ("desktop", MouseContext::Desktop),
            ("root", MouseContext::Root),
            ("all", MouseContext::All),
        ] {
            assert_eq!(MouseContext::from_name(name), Some(expected), "{name}");
            assert_eq!(MouseContext::from_name(&name.to_uppercase()), Some(expected), "{name}");
        }
        for bad in ["", "none", "frame-x", "title-bar", "everything"] {
            assert_eq!(MouseContext::from_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn mouse_context_matches_target_exact_equal_and_all_plus_compatibility() {
        for &ctx in &ALL_CONTEXTS {
            for &target in &ALL_CONTEXTS {
                let expected = ctx == target
                    || ctx == MouseContext::All
                    || matches!(
                        (ctx, target),
                        (MouseContext::Titlebar, MouseContext::Title)
                            | (
                                MouseContext::Border,
                                MouseContext::Top
                                    | MouseContext::Bottom
                                    | MouseContext::Left
                                    | MouseContext::Right
                                    | MouseContext::TLCorner
                                    | MouseContext::TRCorner
                                    | MouseContext::BLCorner
                                    | MouseContext::BRCorner
                            )
                            | (
                                MouseContext::Frame,
                                MouseContext::Client
                                    | MouseContext::Titlebar
                                    | MouseContext::Title
                                    | MouseContext::Border
                                    | MouseContext::Top
                                    | MouseContext::Bottom
                                    | MouseContext::Left
                                    | MouseContext::Right
                                    | MouseContext::TLCorner
                                    | MouseContext::TRCorner
                                    | MouseContext::BLCorner
                                    | MouseContext::BRCorner
                                    | MouseContext::Close
                                    | MouseContext::Maximize
                                    | MouseContext::Iconify
                                    | MouseContext::WindowMenu
                                    | MouseContext::Shade
                                    | MouseContext::AllDesktops
                            )
                            | (MouseContext::Root, MouseContext::Desktop)
                    );
                assert_eq!(ctx.matches_target(target), expected, "{ctx:?} -> {target:?}");
            }
        }
    }

    #[test]
    fn mouse_buttons_map_from_evdev_and_names_completely() {
        for (code, expected) in [
            (0x110, MouseButton::Left),
            (0x111, MouseButton::Right),
            (0x112, MouseButton::Middle),
            (0x113, MouseButton::Side),
            (0x114, MouseButton::Extra),
        ] {
            assert_eq!(MouseButton::from_evdev(code), Some(expected));
        }
        assert_eq!(MouseButton::from_evdev(0), None);
        assert_eq!(MouseButton::from_evdev(0x10f), None);
        assert_eq!(MouseButton::from_evdev(0x115), None);

        for (name, expected) in [
            ("left", MouseButton::Left),
            ("1", MouseButton::Left),
            ("middle", MouseButton::Middle),
            ("2", MouseButton::Middle),
            ("right", MouseButton::Right),
            ("3", MouseButton::Right),
            ("side", MouseButton::Side),
            ("4", MouseButton::Side),
            ("extra", MouseButton::Extra),
            ("5", MouseButton::Extra),
            ("up", MouseButton::ScrollUp),
            ("down", MouseButton::ScrollDown),
        ] {
            assert_eq!(MouseButton::from_name(name), Some(expected), "{name}");
            assert_eq!(MouseButton::from_name(&name.to_uppercase()), Some(expected), "{name}");
        }
        assert_eq!(MouseButton::from_name("leftmost"), None);
        assert_eq!(MouseButton::from_name(""), None);
    }

    #[test]
    fn every_mouse_action_name_maps_and_unknown_is_none() {
        for (name, expected) in [
            ("press", MouseAction::Press),
            ("release", MouseAction::Release),
            ("click", MouseAction::Click),
            ("doubleclick", MouseAction::DoubleClick),
            ("drag", MouseAction::Drag),
            ("scroll", MouseAction::Scroll),
        ] {
            assert_eq!(MouseAction::from_name(name), Some(expected), "{name}");
            assert_eq!(MouseAction::from_name(&name.to_uppercase()), Some(expected), "{name}");
        }
        assert_eq!(MouseAction::from_name("double"), None);
    }

    #[test]
    fn button_and_scroll_specs_parse_every_modifier_and_reject_bad_parts() {
        for (token, bit) in [
            ("W", Modifiers::SUPER),
            ("A", Modifiers::ALT),
            ("S", Modifiers::SHIFT),
            ("C", Modifiers::CTRL),
            ("M", Modifiers::META),
            ("H", Modifiers::HYPER),
        ] {
            assert_eq!(
                MouseBind::parse_button_spec(&format!("{token}-Left")),
                Some((bit, MouseButton::Left))
            );
        }
        assert_eq!(
            MouseBind::parse_button_spec("W-A-S-C-M-H-Right"),
            Some((
                Modifiers::SUPER
                    | Modifiers::ALT
                    | Modifiers::SHIFT
                    | Modifiers::CTRL
                    | Modifiers::META
                    | Modifiers::HYPER,
                MouseButton::Right,
            ))
        );
        assert_eq!(
            MouseBind::parse_button_spec("Left"),
            Some((Modifiers::empty(), MouseButton::Left))
        );
        assert_eq!(MouseBind::parse_button_spec("X-Left"), None);
        assert_eq!(MouseBind::parse_button_spec("W-Nope"), None);
        assert_eq!(MouseBind::parse_button_spec(""), None);

        assert_eq!(
            MouseBind::parse_scroll_spec("Left"),
            Some((Modifiers::empty(), MouseButton::ScrollLeft))
        );
        assert_eq!(
            MouseBind::parse_scroll_spec("Right"),
            Some((Modifiers::empty(), MouseButton::ScrollRight))
        );
        assert_eq!(
            MouseBind::parse_scroll_spec("up"),
            Some((Modifiers::empty(), MouseButton::ScrollUp))
        );
        assert_eq!(
            MouseBind::parse_scroll_spec("down"),
            Some((Modifiers::empty(), MouseButton::ScrollDown))
        );
        assert_eq!(
            MouseBind::parse_scroll_spec("W-Left"),
            Some((Modifiers::SUPER, MouseButton::ScrollLeft))
        );
        assert_eq!(
            MouseBind::parse_scroll_spec("A-Right"),
            Some((Modifiers::ALT, MouseButton::ScrollRight))
        );
        assert_eq!(MouseBind::parse_scroll_spec("Middle"), None);
        assert_eq!(MouseBind::parse_scroll_spec("bad"), None);
    }

    #[test]
    fn default_mousebinds_cover_all_bindings_and_scroll_conversion() {
        let binds = default_mousebinds();
        assert_eq!(binds.len(), 28);
        let row = |b: &MouseBind| (b.context, b.modifiers, b.button, b.action, b.actions.clone());
        let expected = vec![
            row(&MouseBind {
                context: MouseContext::Border,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Border,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Drag,
                actions: vec![Action::Resize],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::SUPER,
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::SUPER,
                button: MouseButton::Left,
                action: MouseAction::Drag,
                actions: vec![Action::Move],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::SUPER,
                button: MouseButton::Right,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::SUPER,
                button: MouseButton::Right,
                action: MouseAction::Drag,
                actions: vec![Action::Resize],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::ALT,
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::ALT,
                button: MouseButton::Left,
                action: MouseAction::Drag,
                actions: vec![Action::Move],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::ALT,
                button: MouseButton::Right,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Frame,
                modifiers: Modifiers::ALT,
                button: MouseButton::Right,
                action: MouseAction::Drag,
                actions: vec![Action::Resize],
            }),
            row(&MouseBind {
                context: MouseContext::Titlebar,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Titlebar,
                modifiers: Modifiers::empty(),
                button: MouseButton::Right,
                action: MouseAction::Click,
                actions: vec![Action::ShowMenu {
                    menu: "client-menu".to_string(),
                    at_cursor: true,
                }],
            }),
            row(&MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Drag,
                actions: vec![Action::Move],
            }),
            row(&MouseBind {
                context: MouseContext::Title,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::DoubleClick,
                actions: vec![Action::ToggleMaximize {
                    horizontal: true,
                    vertical: true,
                }],
            }),
            row(&MouseBind {
                context: MouseContext::Titlebar,
                modifiers: Modifiers::empty(),
                button: MouseButton::ScrollUp,
                action: MouseAction::Scroll,
                actions: vec![Action::Unfocus, Action::Shade],
            }),
            row(&MouseBind {
                context: MouseContext::Titlebar,
                modifiers: Modifiers::empty(),
                button: MouseButton::ScrollDown,
                action: MouseAction::Scroll,
                actions: vec![Action::Unshade, Action::Focus],
            }),
            row(&MouseBind {
                context: MouseContext::Iconify,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::Iconify],
            }),
            row(&MouseBind {
                context: MouseContext::Maximize,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::ToggleMaximize {
                    horizontal: true,
                    vertical: true,
                }],
            }),
            row(&MouseBind {
                context: MouseContext::Close,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::Close],
            }),
            row(&MouseBind {
                context: MouseContext::WindowMenu,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::ShowMenu {
                    menu: "client-menu".to_string(),
                    at_cursor: true,
                }],
            }),
            row(&MouseBind {
                context: MouseContext::Shade,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::ToggleShade],
            }),
            row(&MouseBind {
                context: MouseContext::AllDesktops,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Click,
                actions: vec![Action::ToggleOmnipresent],
            }),
            row(&MouseBind {
                context: MouseContext::Client,
                modifiers: Modifiers::empty(),
                button: MouseButton::Left,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Client,
                modifiers: Modifiers::empty(),
                button: MouseButton::Right,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Client,
                modifiers: Modifiers::empty(),
                button: MouseButton::Middle,
                action: MouseAction::Press,
                actions: vec![Action::Focus, Action::Raise],
            }),
            row(&MouseBind {
                context: MouseContext::Root,
                modifiers: Modifiers::empty(),
                button: MouseButton::Right,
                action: MouseAction::Click,
                actions: vec![Action::ShowMenu {
                    menu: "root-menu".to_string(),
                    at_cursor: true,
                }],
            }),
            row(&MouseBind {
                context: MouseContext::Root,
                modifiers: Modifiers::empty(),
                button: MouseButton::ScrollUp,
                action: MouseAction::Scroll,
                actions: vec![Action::GoToDesktop {
                    to: "left".to_string(),
                    wrap: true,
                }],
            }),
            row(&MouseBind {
                context: MouseContext::Root,
                modifiers: Modifiers::empty(),
                button: MouseButton::ScrollDown,
                action: MouseAction::Scroll,
                actions: vec![Action::GoToDesktop {
                    to: "right".to_string(),
                    wrap: true,
                }],
            }),
        ];
        let actual: Vec<_> = binds.iter().map(row).collect();
        assert_eq!(actual, expected);
    }
}
