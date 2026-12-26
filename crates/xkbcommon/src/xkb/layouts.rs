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
//! Pure-Rust built-in keyboard layout tables (evdev+8 XKB keycodes).

use super::keysyms as k;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    OneLevel,
    TwoLevel,
    Alphabetic,
    Keypad,
}

impl KeyKind {
    pub fn xkb_type_name(self) -> &'static str {
        match self {
            Self::OneLevel => "ONE_LEVEL",
            Self::TwoLevel => "TWO_LEVEL",
            Self::Alphabetic => "ALPHABETIC",
            Self::Keypad => "KEYPAD",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct KeyDef {
    pub xkb_name: &'static str,
    pub keycode: u32,
    pub kind: KeyKind,
    pub normal: u32,
    pub shift: u32,
    pub sym_normal: &'static str,
    pub sym_shift: &'static str,
}

impl KeyDef {
    pub const fn one(
        xkb_name: &'static str,
        keycode: u32,
        sym: u32,
        sym_name: &'static str,
    ) -> Self {
        Self {
            xkb_name,
            keycode,
            kind: KeyKind::OneLevel,
            normal: sym,
            shift: sym,
            sym_normal: sym_name,
            sym_shift: sym_name,
        }
    }

    pub const fn two(
        xkb_name: &'static str,
        keycode: u32,
        normal: u32,
        shift: u32,
        sym_normal: &'static str,
        sym_shift: &'static str,
    ) -> Self {
        Self {
            xkb_name,
            keycode,
            kind: KeyKind::TwoLevel,
            normal,
            shift,
            sym_normal,
            sym_shift,
        }
    }

    pub const fn alpha(
        xkb_name: &'static str,
        keycode: u32,
        lower: u32,
        upper: u32,
        sym_lower: &'static str,
        sym_upper: &'static str,
    ) -> Self {
        Self {
            xkb_name,
            keycode,
            kind: KeyKind::Alphabetic,
            normal: lower,
            shift: upper,
            sym_normal: sym_lower,
            sym_shift: sym_upper,
        }
    }

    pub const fn keypad(
        xkb_name: &'static str,
        keycode: u32,
        nav: u32,
        digit: u32,
        sym_nav: &'static str,
        sym_digit: &'static str,
    ) -> Self {
        Self {
            xkb_name,
            keycode,
            kind: KeyKind::Keypad,
            normal: nav,
            shift: digit,
            sym_normal: sym_nav,
            sym_shift: sym_digit,
        }
    }
}

pub struct BuiltinLayout {
    pub code: &'static str,
    pub name: &'static str,
    pub keys: &'static [KeyDef],
}

pub static COMMON_KEYS: &[KeyDef] = &[
    KeyDef::one("ESC", 9, k::KEY_Escape, "Escape"),
    KeyDef::one("BKSP", 22, k::KEY_BackSpace, "BackSpace"),
    KeyDef::two("TAB", 23, k::KEY_Tab, k::KEY_ISO_Left_Tab, "Tab", "ISO_Left_Tab"),
    KeyDef::one("RTRN", 36, k::KEY_Return, "Return"),
    KeyDef::one("LCTL", 37, k::KEY_Control_L, "Control_L"),
    KeyDef::one("LFSH", 50, k::KEY_Shift_L, "Shift_L"),
    KeyDef::one("RTSH", 62, k::KEY_Shift_R, "Shift_R"),
    KeyDef::one("KPMU", 63, k::KEY_KP_Multiply, "KP_Multiply"),
    KeyDef::two("LALT", 64, k::KEY_Alt_L, k::KEY_Meta_L, "Alt_L", "Meta_L"),
    KeyDef::one("SPCE", 65, k::KEY_space, "space"),
    KeyDef::one("CAPS", 66, k::KEY_Caps_Lock, "Caps_Lock"),
    KeyDef::one("FK01", 67, k::KEY_F1, "F1"),
    KeyDef::one("FK02", 68, k::KEY_F2, "F2"),
    KeyDef::one("FK03", 69, k::KEY_F3, "F3"),
    KeyDef::one("FK04", 70, k::KEY_F4, "F4"),
    KeyDef::one("FK05", 71, k::KEY_F5, "F5"),
    KeyDef::one("FK06", 72, k::KEY_F6, "F6"),
    KeyDef::one("FK07", 73, k::KEY_F7, "F7"),
    KeyDef::one("FK08", 74, k::KEY_F8, "F8"),
    KeyDef::one("FK09", 75, k::KEY_F9, "F9"),
    KeyDef::one("FK10", 76, k::KEY_F10, "F10"),
    KeyDef::one("NMLK", 77, k::KEY_Num_Lock, "Num_Lock"),
    KeyDef::one("SCLK", 78, k::KEY_Scroll_Lock, "Scroll_Lock"),
    KeyDef::keypad("KP7", 79, k::KEY_KP_Home, k::KEY_KP_7, "KP_Home", "KP_7"),
    KeyDef::keypad("KP8", 80, k::KEY_KP_Up, k::KEY_KP_8, "KP_Up", "KP_8"),
    KeyDef::keypad("KP9", 81, k::KEY_KP_Prior, k::KEY_KP_9, "KP_Prior", "KP_9"),
    KeyDef::one("KPSU", 82, k::KEY_KP_Subtract, "KP_Subtract"),
    KeyDef::keypad("KP4", 83, k::KEY_KP_Left, k::KEY_KP_4, "KP_Left", "KP_4"),
    KeyDef::keypad("KP5", 84, k::KEY_KP_Begin, k::KEY_KP_5, "KP_Begin", "KP_5"),
    KeyDef::keypad("KP6", 85, k::KEY_KP_Right, k::KEY_KP_6, "KP_Right", "KP_6"),
    KeyDef::one("KPAD", 86, k::KEY_KP_Add, "KP_Add"),
    KeyDef::keypad("KP1", 87, k::KEY_KP_End, k::KEY_KP_1, "KP_End", "KP_1"),
    KeyDef::keypad("KP2", 88, k::KEY_KP_Down, k::KEY_KP_2, "KP_Down", "KP_2"),
    KeyDef::keypad("KP3", 89, k::KEY_KP_Next, k::KEY_KP_3, "KP_Next", "KP_3"),
    KeyDef::keypad("KP0", 90, k::KEY_KP_Insert, k::KEY_KP_0, "KP_Insert", "KP_0"),
    KeyDef::keypad("KPDL", 91, k::KEY_KP_Delete, k::KEY_KP_Decimal, "KP_Delete", "KP_Decimal"),
    KeyDef::two("LSGT", 94, k::KEY_less, k::KEY_greater, "less", "greater"),
    KeyDef::one("FK11", 95, k::KEY_F11, "F11"),
    KeyDef::one("FK12", 96, k::KEY_F12, "F12"),
    KeyDef::one("KPEN", 104, k::KEY_KP_Enter, "KP_Enter"),
    KeyDef::one("RCTL", 105, k::KEY_Control_R, "Control_R"),
    KeyDef::one("KPDV", 106, k::KEY_KP_Divide, "KP_Divide"),
    KeyDef::two("PRSC", 107, k::KEY_Print, k::KEY_Sys_Req, "Print", "Sys_Req"),
    KeyDef::two("RALT", 108, k::KEY_Alt_R, k::KEY_Meta_R, "Alt_R", "Meta_R"),
    KeyDef::one("HOME", 110, k::KEY_Home, "Home"),
    KeyDef::one("UP", 111, k::KEY_Up, "Up"),
    KeyDef::one("PGUP", 112, k::KEY_Prior, "Prior"),
    KeyDef::one("LEFT", 113, k::KEY_Left, "Left"),
    KeyDef::one("RGHT", 114, k::KEY_Right, "Right"),
    KeyDef::one("END", 115, k::KEY_End, "End"),
    KeyDef::one("DOWN", 116, k::KEY_Down, "Down"),
    KeyDef::one("PGDN", 117, k::KEY_Next, "Next"),
    KeyDef::one("INS", 118, k::KEY_Insert, "Insert"),
    KeyDef::one("DELE", 119, k::KEY_Delete, "Delete"),
    KeyDef::one("MUTE", 121, k::KEY_XF86AudioMute, "XF86AudioMute"),
    KeyDef::one("VOL-", 122, k::KEY_XF86AudioLowerVolume, "XF86AudioLowerVolume"),
    KeyDef::one("VOL+", 123, k::KEY_XF86AudioRaiseVolume, "XF86AudioRaiseVolume"),
    KeyDef::two("PAUS", 127, k::KEY_Pause, k::KEY_Break, "Pause", "Break"),
    KeyDef::one("LWIN", 133, k::KEY_Super_L, "Super_L"),
    KeyDef::one("RWIN", 134, k::KEY_Super_R, "Super_R"),
    KeyDef::one("MENU", 135, k::KEY_Menu, "Menu"),
    KeyDef::one("I232", 232, k::KEY_XF86MonBrightnessDown, "XF86MonBrightnessDown"),
    KeyDef::one("I233", 233, k::KEY_XF86MonBrightnessUp, "XF86MonBrightnessUp"),
];

pub static US_KEYS: &[KeyDef] = &[
    // Number row
    KeyDef::two("TLDE", 49, k::KEY_grave, k::KEY_asciitilde, "grave", "asciitilde"),
    KeyDef::two("AE01", 10, k::KEY_1, k::KEY_exclam, "1", "exclam"),
    KeyDef::two("AE02", 11, k::KEY_2, k::KEY_at, "2", "at"),
    KeyDef::two("AE03", 12, k::KEY_3, k::KEY_numbersign, "3", "numbersign"),
    KeyDef::two("AE04", 13, k::KEY_4, k::KEY_dollar, "4", "dollar"),
    KeyDef::two("AE05", 14, k::KEY_5, k::KEY_percent, "5", "percent"),
    KeyDef::two("AE06", 15, k::KEY_6, k::KEY_asciicircum, "6", "asciicircum"),
    KeyDef::two("AE07", 16, k::KEY_7, k::KEY_ampersand, "7", "ampersand"),
    KeyDef::two("AE08", 17, k::KEY_8, k::KEY_asterisk, "8", "asterisk"),
    KeyDef::two("AE09", 18, k::KEY_9, k::KEY_parenleft, "9", "parenleft"),
    KeyDef::two("AE10", 19, k::KEY_0, k::KEY_parenright, "0", "parenright"),
    KeyDef::two("AE11", 20, k::KEY_minus, k::KEY_underscore, "minus", "underscore"),
    KeyDef::two("AE12", 21, k::KEY_equal, k::KEY_plus, "equal", "plus"),
    // Top row (QWERTY)
    KeyDef::alpha("AD01", 24, k::KEY_q, k::KEY_Q, "q", "Q"),
    KeyDef::alpha("AD02", 25, k::KEY_w, k::KEY_W, "w", "W"),
    KeyDef::alpha("AD03", 26, k::KEY_e, k::KEY_E, "e", "E"),
    KeyDef::alpha("AD04", 27, k::KEY_r, k::KEY_R, "r", "R"),
    KeyDef::alpha("AD05", 28, k::KEY_t, k::KEY_T, "t", "T"),
    KeyDef::alpha("AD06", 29, k::KEY_y, k::KEY_Y, "y", "Y"),
    KeyDef::alpha("AD07", 30, k::KEY_u, k::KEY_U, "u", "U"),
    KeyDef::alpha("AD08", 31, k::KEY_i, k::KEY_I, "i", "I"),
    KeyDef::alpha("AD09", 32, k::KEY_o, k::KEY_O, "o", "O"),
    KeyDef::alpha("AD10", 33, k::KEY_p, k::KEY_P, "p", "P"),
    KeyDef::two("AD11", 34, k::KEY_bracketleft, k::KEY_braceleft, "bracketleft", "braceleft"),
    KeyDef::two("AD12", 35, k::KEY_bracketright, k::KEY_braceright, "bracketright", "braceright"),
    // Home row
    KeyDef::alpha("AC01", 38, k::KEY_a, k::KEY_A, "a", "A"),
    KeyDef::alpha("AC02", 39, k::KEY_s, k::KEY_S, "s", "S"),
    KeyDef::alpha("AC03", 40, k::KEY_d, k::KEY_D, "d", "D"),
    KeyDef::alpha("AC04", 41, k::KEY_f, k::KEY_F, "f", "F"),
    KeyDef::alpha("AC05", 42, k::KEY_g, k::KEY_G, "g", "G"),
    KeyDef::alpha("AC06", 43, k::KEY_h, k::KEY_H, "h", "H"),
    KeyDef::alpha("AC07", 44, k::KEY_j, k::KEY_J, "j", "J"),
    KeyDef::alpha("AC08", 45, k::KEY_k, k::KEY_K, "k", "K"),
    KeyDef::alpha("AC09", 46, k::KEY_l, k::KEY_L, "l", "L"),
    KeyDef::two("AC10", 47, k::KEY_semicolon, k::KEY_colon, "semicolon", "colon"),
    KeyDef::two("AC11", 48, k::KEY_apostrophe, k::KEY_quotedbl, "apostrophe", "quotedbl"),
    KeyDef::two("BKSL", 51, k::KEY_backslash, k::KEY_bar, "backslash", "bar"),
    // Bottom row
    KeyDef::alpha("AB01", 52, k::KEY_z, k::KEY_Z, "z", "Z"),
    KeyDef::alpha("AB02", 53, k::KEY_x, k::KEY_X, "x", "X"),
    KeyDef::alpha("AB03", 54, k::KEY_c, k::KEY_C, "c", "C"),
    KeyDef::alpha("AB04", 55, k::KEY_v, k::KEY_V, "v", "V"),
    KeyDef::alpha("AB05", 56, k::KEY_b, k::KEY_B, "b", "B"),
    KeyDef::alpha("AB06", 57, k::KEY_n, k::KEY_N, "n", "N"),
    KeyDef::alpha("AB07", 58, k::KEY_m, k::KEY_M, "m", "M"),
    KeyDef::two("AB08", 59, k::KEY_comma, k::KEY_less, "comma", "less"),
    KeyDef::two("AB09", 60, k::KEY_period, k::KEY_greater, "period", "greater"),
    KeyDef::two("AB10", 61, k::KEY_slash, k::KEY_question, "slash", "question"),
];

pub static RU_KEYS: &[KeyDef] = &[
    // Number row (Russian ЙЦУКЕН)
    KeyDef::alpha("TLDE", 49, k::KEY_Cyrillic_io, k::KEY_Cyrillic_IO, "Cyrillic_io", "Cyrillic_IO"),
    KeyDef::two("AE01", 10, k::KEY_1, k::KEY_exclam, "1", "exclam"),
    KeyDef::two("AE02", 11, k::KEY_2, k::KEY_quotedbl, "2", "quotedbl"),
    KeyDef::two("AE03", 12, k::KEY_3, k::KEY_numerosign, "3", "numerosign"),
    KeyDef::two("AE04", 13, k::KEY_4, k::KEY_semicolon, "4", "semicolon"),
    KeyDef::two("AE05", 14, k::KEY_5, k::KEY_percent, "5", "percent"),
    KeyDef::two("AE06", 15, k::KEY_6, k::KEY_colon, "6", "colon"),
    KeyDef::two("AE07", 16, k::KEY_7, k::KEY_question, "7", "question"),
    KeyDef::two("AE08", 17, k::KEY_8, k::KEY_asterisk, "8", "asterisk"),
    KeyDef::two("AE09", 18, k::KEY_9, k::KEY_parenleft, "9", "parenleft"),
    KeyDef::two("AE10", 19, k::KEY_0, k::KEY_parenright, "0", "parenright"),
    KeyDef::two("AE11", 20, k::KEY_minus, k::KEY_underscore, "minus", "underscore"),
    KeyDef::two("AE12", 21, k::KEY_equal, k::KEY_plus, "equal", "plus"),
    // Top row
    KeyDef::alpha(
        "AD01",
        24,
        k::KEY_Cyrillic_shorti,
        k::KEY_Cyrillic_SHORTI,
        "Cyrillic_shorti",
        "Cyrillic_SHORTI",
    ),
    KeyDef::alpha(
        "AD02",
        25,
        k::KEY_Cyrillic_tse,
        k::KEY_Cyrillic_TSE,
        "Cyrillic_tse",
        "Cyrillic_TSE",
    ),
    KeyDef::alpha("AD03", 26, k::KEY_Cyrillic_u, k::KEY_Cyrillic_U, "Cyrillic_u", "Cyrillic_U"),
    KeyDef::alpha("AD04", 27, k::KEY_Cyrillic_ka, k::KEY_Cyrillic_KA, "Cyrillic_ka", "Cyrillic_KA"),
    KeyDef::alpha("AD05", 28, k::KEY_Cyrillic_ie, k::KEY_Cyrillic_IE, "Cyrillic_ie", "Cyrillic_IE"),
    KeyDef::alpha("AD06", 29, k::KEY_Cyrillic_en, k::KEY_Cyrillic_EN, "Cyrillic_en", "Cyrillic_EN"),
    KeyDef::alpha(
        "AD07",
        30,
        k::KEY_Cyrillic_ghe,
        k::KEY_Cyrillic_GHE,
        "Cyrillic_ghe",
        "Cyrillic_GHE",
    ),
    KeyDef::alpha(
        "AD08",
        31,
        k::KEY_Cyrillic_sha,
        k::KEY_Cyrillic_SHA,
        "Cyrillic_sha",
        "Cyrillic_SHA",
    ),
    KeyDef::alpha(
        "AD09",
        32,
        k::KEY_Cyrillic_shcha,
        k::KEY_Cyrillic_SHCHA,
        "Cyrillic_shcha",
        "Cyrillic_SHCHA",
    ),
    KeyDef::alpha("AD10", 33, k::KEY_Cyrillic_ze, k::KEY_Cyrillic_ZE, "Cyrillic_ze", "Cyrillic_ZE"),
    KeyDef::alpha("AD11", 34, k::KEY_Cyrillic_ha, k::KEY_Cyrillic_HA, "Cyrillic_ha", "Cyrillic_HA"),
    KeyDef::alpha(
        "AD12",
        35,
        k::KEY_Cyrillic_hardsign,
        k::KEY_Cyrillic_HARDSIGN,
        "Cyrillic_hardsign",
        "Cyrillic_HARDSIGN",
    ),
    // Home row
    KeyDef::alpha("AC01", 38, k::KEY_Cyrillic_ef, k::KEY_Cyrillic_EF, "Cyrillic_ef", "Cyrillic_EF"),
    KeyDef::alpha(
        "AC02",
        39,
        k::KEY_Cyrillic_yeru,
        k::KEY_Cyrillic_YERU,
        "Cyrillic_yeru",
        "Cyrillic_YERU",
    ),
    KeyDef::alpha("AC03", 40, k::KEY_Cyrillic_ve, k::KEY_Cyrillic_VE, "Cyrillic_ve", "Cyrillic_VE"),
    KeyDef::alpha("AC04", 41, k::KEY_Cyrillic_a, k::KEY_Cyrillic_A, "Cyrillic_a", "Cyrillic_A"),
    KeyDef::alpha("AC05", 42, k::KEY_Cyrillic_pe, k::KEY_Cyrillic_PE, "Cyrillic_pe", "Cyrillic_PE"),
    KeyDef::alpha("AC06", 43, k::KEY_Cyrillic_er, k::KEY_Cyrillic_ER, "Cyrillic_er", "Cyrillic_ER"),
    KeyDef::alpha("AC07", 44, k::KEY_Cyrillic_o, k::KEY_Cyrillic_O, "Cyrillic_o", "Cyrillic_O"),
    KeyDef::alpha("AC08", 45, k::KEY_Cyrillic_el, k::KEY_Cyrillic_EL, "Cyrillic_el", "Cyrillic_EL"),
    KeyDef::alpha("AC09", 46, k::KEY_Cyrillic_de, k::KEY_Cyrillic_DE, "Cyrillic_de", "Cyrillic_DE"),
    KeyDef::alpha(
        "AC10",
        47,
        k::KEY_Cyrillic_zhe,
        k::KEY_Cyrillic_ZHE,
        "Cyrillic_zhe",
        "Cyrillic_ZHE",
    ),
    KeyDef::alpha("AC11", 48, k::KEY_Cyrillic_e, k::KEY_Cyrillic_E, "Cyrillic_e", "Cyrillic_E"),
    KeyDef::two("BKSL", 51, k::KEY_backslash, k::KEY_slash, "backslash", "slash"),
    // Bottom row
    KeyDef::alpha("AB01", 52, k::KEY_Cyrillic_ya, k::KEY_Cyrillic_YA, "Cyrillic_ya", "Cyrillic_YA"),
    KeyDef::alpha(
        "AB02",
        53,
        k::KEY_Cyrillic_che,
        k::KEY_Cyrillic_CHE,
        "Cyrillic_che",
        "Cyrillic_CHE",
    ),
    KeyDef::alpha("AB03", 54, k::KEY_Cyrillic_es, k::KEY_Cyrillic_ES, "Cyrillic_es", "Cyrillic_ES"),
    KeyDef::alpha("AB04", 55, k::KEY_Cyrillic_em, k::KEY_Cyrillic_EM, "Cyrillic_em", "Cyrillic_EM"),
    KeyDef::alpha("AB05", 56, k::KEY_Cyrillic_i, k::KEY_Cyrillic_I, "Cyrillic_i", "Cyrillic_I"),
    KeyDef::alpha("AB06", 57, k::KEY_Cyrillic_te, k::KEY_Cyrillic_TE, "Cyrillic_te", "Cyrillic_TE"),
    KeyDef::alpha(
        "AB07",
        58,
        k::KEY_Cyrillic_softsign,
        k::KEY_Cyrillic_SOFTSIGN,
        "Cyrillic_softsign",
        "Cyrillic_SOFTSIGN",
    ),
    KeyDef::alpha("AB08", 59, k::KEY_Cyrillic_be, k::KEY_Cyrillic_BE, "Cyrillic_be", "Cyrillic_BE"),
    KeyDef::alpha("AB09", 60, k::KEY_Cyrillic_yu, k::KEY_Cyrillic_YU, "Cyrillic_yu", "Cyrillic_YU"),
    KeyDef::two("AB10", 61, k::KEY_period, k::KEY_comma, "period", "comma"),
];

pub static LAYOUT_US: BuiltinLayout = BuiltinLayout {
    code: "us",
    name: "English (US)",
    keys: US_KEYS,
};

pub static LAYOUT_RU: BuiltinLayout = BuiltinLayout {
    code: "ru",
    name: "Russian",
    keys: RU_KEYS,
};

pub fn lookup_layout(code: &str) -> &'static BuiltinLayout {
    match code.trim().to_ascii_lowercase().as_str() {
        "ru" | "rus" | "russian" => &LAYOUT_RU,
        _ => &LAYOUT_US,
    }
}
