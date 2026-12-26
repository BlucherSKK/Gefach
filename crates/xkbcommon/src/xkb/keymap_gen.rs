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
//! Pure-Rust generator for `XKB_KEYMAP_FORMAT_TEXT_V1` keymap strings.
//!
//! Intentionally emits ZERO `grp:*` layout-switching actions: layout switching
//! is controlled exclusively by Gefach (`rc.xml` keybinds and Unix socket IPC).

use std::fmt::Write;

use super::layouts::{BuiltinLayout, COMMON_KEYS, KeyDef, KeyKind};

pub fn generate_keymap_text(layouts: &[&'static BuiltinLayout]) -> String {
    let mut out = String::with_capacity(16 * 1024);
    out.push_str("xkb_keymap {\n");

    // 1. xkb_keycodes
    out.push_str("xkb_keycodes \"evdev_gefach\" {\n");
    out.push_str("    minimum = 8;\n");
    out.push_str("    maximum = 255;\n");
    for k in COMMON_KEYS {
        let _ = writeln!(out, "    <{}> = {};", k.xkb_name, k.keycode);
    }
    if let Some(first) = layouts.first() {
        for k in first.keys {
            let _ = writeln!(out, "    <{}> = {};", k.xkb_name, k.keycode);
        }
    }
    out.push_str("    indicator 1 = \"Caps Lock\";\n");
    out.push_str("    indicator 2 = \"Num Lock\";\n");
    out.push_str("    indicator 3 = \"Scroll Lock\";\n");
    out.push_str("};\n\n");

    // 2. xkb_types
    out.push_str(
        r#"xkb_types "complete" {
    virtual_modifiers NumLock,Alt,LevelThree,LAlt,RAlt,RControl,LControl,ScrollLock,LevelFive,AltGr,Meta,Super,Hyper;

    type "ONE_LEVEL" {
        modifiers= none;
        level_name[Level1]= "Any";
    };
    type "TWO_LEVEL" {
        modifiers= Shift;
        map[Shift]= Level2;
        level_name[Level1]= "Base";
        level_name[Level2]= "Shift";
    };
    type "ALPHABETIC" {
        modifiers= Shift+Lock;
        map[Shift]= Level2;
        map[Lock]= Level2;
        level_name[Level1]= "Base";
        level_name[Level2]= "Caps";
    };
    type "KEYPAD" {
        modifiers= Shift+NumLock;
        map[Shift]= Level2;
        map[NumLock]= Level2;
        level_name[Level1]= "Base";
        level_name[Level2]= "Number";
    };
};

"#,
    );

    // 3. xkb_compat (no LockGroup / grp:* actions)
    out.push_str(
        r#"xkb_compat "complete" {
    virtual_modifiers NumLock,Alt,LevelThree,LAlt,RAlt,RControl,LControl,ScrollLock,LevelFive,AltGr,Meta,Super,Hyper;

    interpret.useModMapMods= AnyLevel;
    interpret.repeat= False;
    interpret.locking= False;

    interpret Shift_L+AnyOfOrNone(all) {
        action= SetMods(modifiers=Shift,clearLocks);
    };
    interpret Shift_R+AnyOfOrNone(all) {
        action= SetMods(modifiers=Shift,clearLocks);
    };
    interpret Caps_Lock+AnyOfOrNone(all) {
        action= LockMods(modifiers=Lock);
    };
    interpret Control_L+AnyOfOrNone(all) {
        action= SetMods(modifiers=Control,clearLocks);
    };
    interpret Control_R+AnyOfOrNone(all) {
        action= SetMods(modifiers=Control,clearLocks);
    };
    interpret Alt_L+AnyOfOrNone(all) {
        virtualModifier= Alt;
        action= SetMods(modifiers=modMapMods,clearLocks);
    };
    interpret Alt_R+AnyOfOrNone(all) {
        virtualModifier= Alt;
        action= SetMods(modifiers=modMapMods,clearLocks);
    };
    interpret Meta_L+AnyOfOrNone(all) {
        virtualModifier= Meta;
        action= SetMods(modifiers=modMapMods,clearLocks);
    };
    interpret Meta_R+AnyOfOrNone(all) {
        virtualModifier= Meta;
        action= SetMods(modifiers=modMapMods,clearLocks);
    };
    interpret Num_Lock+AnyOfOrNone(all) {
        virtualModifier= NumLock;
        action= LockMods(modifiers=NumLock);
    };
    interpret Super_L+AnyOfOrNone(all) {
        virtualModifier= Super;
        action= SetMods(modifiers=modMapMods,clearLocks);
    };
    interpret Super_R+AnyOfOrNone(all) {
        virtualModifier= Super;
        action= SetMods(modifiers=modMapMods,clearLocks);
    };
    interpret Scroll_Lock+AnyOfOrNone(all) {
        virtualModifier= ScrollLock;
        action= LockMods(modifiers=ScrollLock);
    };

    indicator "Caps Lock" {
        whichModState= locked;
        modifiers= Lock;
    };
    indicator "Num Lock" {
        whichModState= locked;
        modifiers= NumLock;
    };
    indicator "Scroll Lock" {
        whichModState= locked;
        modifiers= ScrollLock;
    };
};

"#,
    );

    // 4. xkb_symbols
    let sym_name: String = layouts.iter().map(|l| l.code).collect::<Vec<_>>().join("+");
    let _ = writeln!(out, "xkb_symbols \"gefach_{sym_name}\" {{");
    for (idx, layout) in layouts.iter().enumerate() {
        let _ = writeln!(out, "    name[group{}]=\"{}\";", idx + 1, layout.name);
    }
    out.push('\n');

    // Common keys (shared across all groups). Clients look up the active group,
    // so modifier symbols have to exist on every group or Alt/Shift/Super stop
    // working after the layout changes.
    let group_count = layouts.len().max(1);
    for k in COMMON_KEYS {
        emit_common_key(&mut out, k, group_count);
    }

    // Layout-specific keys
    if let Some(first) = layouts.first() {
        for (ki, k0) in first.keys.iter().enumerate() {
            let mut per_group_kind = k0.kind;
            for l in layouts.iter().skip(1) {
                if let Some(kl) = l.keys.get(ki) {
                    if kl.kind == KeyKind::Alphabetic {
                        per_group_kind = KeyKind::Alphabetic;
                    }
                }
            }
            let _ = write!(
                out,
                "    key <{}> {{ type= \"{}\"",
                k0.xkb_name,
                per_group_kind.xkb_type_name()
            );
            for (gi, l) in layouts.iter().enumerate() {
                let kl = l.keys.iter().find(|d| d.keycode == k0.keycode).unwrap_or(k0);
                let _ = write!(
                    out,
                    ", symbols[Group{}]= [ {}, {} ]",
                    gi + 1,
                    kl.sym_normal,
                    kl.sym_shift
                );
            }
            out.push_str(" };\n");
        }
    }

    out.push_str(
        r#"
    modifier_map Shift { <LFSH>, <RTSH> };
    modifier_map Lock { <CAPS> };
    modifier_map Control { <LCTL>, <RCTL> };
    modifier_map Mod1 { <LALT>, <RALT> };
    modifier_map Mod2 { <NMLK> };
    modifier_map Mod4 { <LWIN>, <RWIN> };
};

};
"#,
    );

    out
}

fn emit_common_key(out: &mut String, k: &KeyDef, groups: usize) {
    let _ = write!(out, "    key <{}> {{ type= \"{}\"", k.xkb_name, k.kind.xkb_type_name());
    for gi in 1..=groups.max(1) {
        match k.kind {
            KeyKind::OneLevel => {
                let _ = write!(out, ", symbols[Group{gi}]= [ {} ]", k.sym_normal);
            }
            KeyKind::TwoLevel | KeyKind::Alphabetic | KeyKind::Keypad => {
                let _ = write!(out, ", symbols[Group{gi}]= [ {}, {} ]", k.sym_normal, k.sym_shift);
            }
        }
    }
    out.push_str(" };\n");
}
