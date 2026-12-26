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
//! Openbox-compatible keybinding parsing and matching for Gefach.

use bitflags::bitflags;
use xkbcommon::xkb::{KEYSYM_CASE_INSENSITIVE, KEYSYM_NO_FLAGS, Keysym, keysym_from_name, keysyms};

use crate::actions::Action;

/// Lightweight modifier state (replaces `smithay::input::keyboard::ModifiersState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModifiersState {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct Modifiers: u32 {
        const SHIFT = 1 << 0;
        const CTRL  = 1 << 1;
        const ALT   = 1 << 2;
        const SUPER = 1 << 3;
        const META  = 1 << 4;
        const HYPER = 1 << 5;
    }
}

impl Modifiers {
    pub fn from_state(m: &ModifiersState) -> Self {
        let mut out = Self::empty();
        if m.shift {
            out |= Self::SHIFT;
        }
        if m.ctrl {
            out |= Self::CTRL;
        }
        if m.alt {
            out |= Self::ALT;
        }
        if m.logo {
            out |= Self::SUPER;
        }
        out
    }

    /// Normalize Meta/Hyper aliases into Alt/Super for matching.
    pub fn normalized(self) -> Self {
        let mut out = self & (Self::SHIFT | Self::CTRL | Self::ALT | Self::SUPER);
        if self.contains(Self::META) {
            out |= Self::ALT;
        }
        if self.contains(Self::HYPER) {
            out |= Self::SUPER;
        }
        out
    }
}

/// Map a modifier key's keysym to its corresponding [`Modifiers`] bit.
pub fn modifier_bit_for_keysym(sym: Keysym) -> Option<Modifiers> {
    match sym.raw() {
        keysyms::KEY_Shift_L | keysyms::KEY_Shift_R => Some(Modifiers::SHIFT),
        keysyms::KEY_Control_L | keysyms::KEY_Control_R => Some(Modifiers::CTRL),
        keysyms::KEY_Alt_L | keysyms::KEY_Alt_R | keysyms::KEY_Meta_L | keysyms::KEY_Meta_R => {
            Some(Modifiers::ALT)
        }
        keysyms::KEY_Super_L
        | keysyms::KEY_Super_R
        | keysyms::KEY_Hyper_L
        | keysyms::KEY_Hyper_R => Some(Modifiers::SUPER),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeysymSpec {
    pub raw: u32,
}

impl KeysymSpec {
    pub fn from_name(name: &str) -> Option<Self> {
        let raw = match name {
            "Return" | "Enter" => keysyms::KEY_Return,
            "Tab" => keysyms::KEY_Tab,
            "ISO_Left_Tab" => keysyms::KEY_ISO_Left_Tab,
            "Escape" | "Esc" => keysyms::KEY_Escape,
            "Space" | "space" => keysyms::KEY_space,
            "BackSpace" => keysyms::KEY_BackSpace,
            "Delete" => keysyms::KEY_Delete,
            "Left" => keysyms::KEY_Left,
            "Right" => keysyms::KEY_Right,
            "Up" => keysyms::KEY_Up,
            "Down" => keysyms::KEY_Down,
            "Home" => keysyms::KEY_Home,
            "End" => keysyms::KEY_End,
            "Page_Up" | "Prior" => keysyms::KEY_Prior,
            "Page_Down" | "Next" => keysyms::KEY_Next,
            "Super_L" => keysyms::KEY_Super_L,
            "Super_R" => keysyms::KEY_Super_R,
            "Alt_L" => keysyms::KEY_Alt_L,
            "Alt_R" => keysyms::KEY_Alt_R,
            "Shift_L" => keysyms::KEY_Shift_L,
            "Shift_R" => keysyms::KEY_Shift_R,
            "Control_L" => keysyms::KEY_Control_L,
            "Control_R" => keysyms::KEY_Control_R,
            "Caps_Lock" | "CapsLock" => keysyms::KEY_Caps_Lock,
            "F1" => keysyms::KEY_F1,
            "F2" => keysyms::KEY_F2,
            "F3" => keysyms::KEY_F3,
            "F4" => keysyms::KEY_F4,
            "F5" => keysyms::KEY_F5,
            "F6" => keysyms::KEY_F6,
            "F7" => keysyms::KEY_F7,
            "F8" => keysyms::KEY_F8,
            "F9" => keysyms::KEY_F9,
            "F10" => keysyms::KEY_F10,
            "F11" => keysyms::KEY_F11,
            "F12" => keysyms::KEY_F12,
            "minus" => keysyms::KEY_minus,
            "plus" => keysyms::KEY_plus,
            "equal" => keysyms::KEY_equal,
            "Print" => keysyms::KEY_Print,
            _ => {
                let ks = keysym_from_name(name, KEYSYM_NO_FLAGS);
                if ks.raw() != 0 {
                    ks.raw()
                } else {
                    let ks = keysym_from_name(name, KEYSYM_CASE_INSENSITIVE);
                    if ks.raw() != 0 {
                        ks.raw()
                    } else {
                        return None;
                    }
                }
            }
        };
        Some(Self {
            raw,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeybindTrigger {
    Keysym {
        modifiers: Modifiers,
        keysym: KeysymSpec,
    },
    /// Pure modifier chord (e.g. `A-Shift`, `C-Shift`) fired cleanly on release
    /// only when no non-modifier key was pressed while the chord was held.
    ModifierChord(Modifiers),
}

#[derive(Debug, Clone)]
pub struct Keybind {
    pub raw_spec: String,
    pub trigger: KeybindTrigger,
    pub modifiers: Modifiers,
    pub keysym: KeysymSpec,
    pub on_release: bool,
    pub allow_when_locked: bool,
    pub actions: Vec<Action>,
}

fn parse_modifier_token(token: &str) -> Option<Modifiers> {
    match token {
        "W" | "Super" | "Win" | "Logo" => Some(Modifiers::SUPER),
        "A" | "Alt" => Some(Modifiers::ALT),
        "S" | "Shift" => Some(Modifiers::SHIFT),
        "C" | "Ctrl" | "Control" => Some(Modifiers::CTRL),
        "M" | "Meta" => Some(Modifiers::META),
        "H" | "Hyper" => Some(Modifiers::HYPER),
        _ => None,
    }
}

impl Keybind {
    /// Parse an Openbox-style key combination, supporting both regular keysym binds
    /// (e.g. `"A-Tab"`, `"W-Return"`, `"C-S-q"`) and pure modifier chords (e.g. `"A-Shift"`, `"C-Shift"`).
    pub fn parse_trigger(combo: &str) -> Option<KeybindTrigger> {
        let mut mods = Modifiers::empty();
        let parts: Vec<&str> = combo.split('-').collect();
        if parts.is_empty() {
            return None;
        }
        let key_part = parts[parts.len() - 1];
        for &m in &parts[..parts.len() - 1] {
            let bit = match m {
                "W" => Modifiers::SUPER,
                "A" => Modifiers::ALT,
                "S" => Modifiers::SHIFT,
                "C" => Modifiers::CTRL,
                "M" => Modifiers::META,
                "H" => Modifiers::HYPER,
                _ => return None,
            };
            mods |= bit;
        }
        if let Some(last_mod) = parse_modifier_token(key_part) {
            mods |= last_mod;
            let norm = mods.normalized();
            if norm.is_empty() {
                return None;
            }
            return Some(KeybindTrigger::ModifierChord(norm));
        }
        let keysym = KeysymSpec::from_name(key_part)?;
        Some(KeybindTrigger::Keysym {
            modifiers: mods.normalized(),
            keysym,
        })
    }

    /// Parse a keysym key combination such as `"A-Tab"`, `"W-Return"`, `"C-S-q"`.
    pub fn parse_combo(combo: &str) -> Option<(Modifiers, KeysymSpec)> {
        match Self::parse_trigger(combo)? {
            KeybindTrigger::Keysym {
                modifiers,
                keysym,
            } => Some((modifiers, keysym)),
            KeybindTrigger::ModifierChord(_) => None,
        }
    }

    pub fn matches_modifier_chord(&self, peak_mods: Modifiers) -> bool {
        match self.trigger {
            KeybindTrigger::ModifierChord(target) => target == peak_mods.normalized(),
            KeybindTrigger::Keysym {
                ..
            } => false,
        }
    }

    pub fn matches_key(
        &self,
        mods: Modifiers,
        raw_keysym: Keysym,
        base_keysym: Keysym,
        latin_keysym: Keysym,
    ) -> bool {
        let (target_mods, wanted) = match self.trigger {
            KeybindTrigger::Keysym {
                modifiers,
                keysym,
            } => (modifiers.normalized(), keysym.raw),
            KeybindTrigger::ModifierChord(_) => return false,
        };
        let actual_mods = mods.normalized();
        if target_mods != actual_mods {
            return false;
        }
        if raw_keysym.raw() == wanted || base_keysym.raw() == wanted || latin_keysym.raw() == wanted
        {
            return true;
        }
        // Handle Shift+Tab -> ISO_Left_Tab equivalence.
        if wanted == keysyms::KEY_Tab
            && target_mods.contains(Modifiers::SHIFT)
            && (raw_keysym.raw() == keysyms::KEY_ISO_Left_Tab
                || base_keysym.raw() == keysyms::KEY_ISO_Left_Tab
                || latin_keysym.raw() == keysyms::KEY_ISO_Left_Tab)
        {
            return true;
        }
        // Case-insensitive single ASCII letter match (layout-independent via latin_keysym).
        let lower_raw = to_lower_keysym(raw_keysym.raw());
        let lower_base = to_lower_keysym(base_keysym.raw());
        let lower_latin = to_lower_keysym(latin_keysym.raw());
        let lower_wanted = to_lower_keysym(wanted);
        if (0x61..=0x7a).contains(&lower_wanted)
            && (lower_raw == lower_wanted
                || lower_base == lower_wanted
                || lower_latin == lower_wanted)
        {
            return true;
        }
        false
    }

    pub fn matches(&self, mods: Modifiers, raw_keysym: Keysym, base_keysym: Keysym) -> bool {
        self.matches_key(mods, raw_keysym, base_keysym, base_keysym)
    }
}

fn to_lower_keysym(ks: u32) -> u32 {
    if (0x41..=0x5a).contains(&ks) {
        ks + 0x20
    } else {
        ks
    }
}

/// Default keybindings for Gefach (including `Alt+Shift` layout switching).
pub fn default_keybinds() -> Vec<Keybind> {
    let entries: &[(&str, Action)] = &[
        ("A-Shift", Action::NextLayout),
        ("A-Tab", Action::NextWindow),
        ("A-S-Tab", Action::PreviousWindow),
        (
            "W-Return",
            Action::Execute {
                command: "gefach-sensible-terminal".to_string(),
            },
        ),
        ("A-F4", Action::Close),
        (
            "W-a",
            Action::ToggleMaximize {
                horizontal: true,
                vertical: true,
            },
        ),
        ("W-d", Action::ToggleShowDesktop),
        (
            "W-Left",
            Action::SnapToEdge {
                direction: "left".to_string(),
                combine: true,
            },
        ),
        (
            "W-Right",
            Action::SnapToEdge {
                direction: "right".to_string(),
                combine: true,
            },
        ),
        (
            "W-Up",
            Action::SnapToEdge {
                direction: "up".to_string(),
                combine: true,
            },
        ),
        (
            "W-Down",
            Action::SnapToEdge {
                direction: "down".to_string(),
                combine: true,
            },
        ),
        (
            "A-Space",
            Action::ShowMenu {
                menu: "client-menu".to_string(),
                at_cursor: false,
            },
        ),
        (
            "XF86AudioLowerVolume",
            Action::Execute {
                command: "pactl set-sink-volume @DEFAULT_SINK@ -5%".to_string(),
            },
        ),
        (
            "XF86AudioRaiseVolume",
            Action::Execute {
                command: "pactl set-sink-volume @DEFAULT_SINK@ +5%".to_string(),
            },
        ),
        (
            "XF86AudioMute",
            Action::Execute {
                command: "pactl set-sink-mute @DEFAULT_SINK@ toggle".to_string(),
            },
        ),
        (
            "XF86MonBrightnessUp",
            Action::Execute {
                command: "brightnessctl set +10%".to_string(),
            },
        ),
        (
            "XF86MonBrightnessDown",
            Action::Execute {
                command: "brightnessctl set 10%-".to_string(),
            },
        ),
    ];

    entries
        .iter()
        .filter_map(|(combo, action)| {
            let trigger = Keybind::parse_trigger(combo)?;
            let on_release = matches!(trigger, KeybindTrigger::ModifierChord(_));
            let (modifiers, keysym) = match trigger {
                KeybindTrigger::Keysym {
                    modifiers,
                    keysym,
                } => (modifiers, keysym),
                KeybindTrigger::ModifierChord(modifiers) => (
                    modifiers,
                    KeysymSpec {
                        raw: 0,
                    },
                ),
            };
            Some(Keybind {
                raw_spec: (*combo).to_string(),
                trigger,
                modifiers,
                keysym,
                on_release,
                allow_when_locked: false,
                actions: vec![action.clone()],
            })
        })
        .collect()
}
