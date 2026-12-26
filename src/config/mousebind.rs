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
