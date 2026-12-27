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
//! Pure-Rust drop-in subset of `xkbcommon::xkb` used by Gefach.

pub mod ffi;
mod keymap_gen;
mod keysym_names;
pub mod keysyms;
mod layouts;

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::sync::Arc;

#[cfg(feature = "wayland")]
use std::os::unix::io::OwnedFd;

pub use xkeysym::KeyCode as Keycode;
pub use xkeysym::Keysym;

use self::keymap_gen::generate_keymap_text;
use self::keysym_names::{
    KEYSYM_ENTRIES, KEYSYM_LOWER_ORDER, KEYSYM_VALUE_ORDER, keysym_entry_name,
};
use self::layouts::{BuiltinLayout, COMMON_KEYS, KeyKind, lookup_layout};

pub type LayoutIndex = u32;
pub type LayoutMask = u32;
pub type LevelIndex = u32;
pub type ModIndex = u32;
pub type ModMask = u32;
pub type LedIndex = u32;
pub type LedMask = u32;

pub const KEYCODE_INVALID: u32 = 0xffff_ffff;
pub const LAYOUT_INVALID: u32 = 0xffff_ffff;
pub const LEVEL_INVALID: u32 = 0xffff_ffff;
pub const MOD_INVALID: u32 = 0xffff_ffff;
pub const LED_INVALID: u32 = 0xffff_ffff;
pub const KEYCODE_MAX: u32 = 0xffff_fffe;

pub type KeysymFlags = u32;
pub const KEYSYM_NO_FLAGS: u32 = 0;
pub const KEYSYM_CASE_INSENSITIVE: u32 = 1 << 0;

pub type ContextFlags = u32;
pub const CONTEXT_NO_FLAGS: u32 = 0;
pub const CONTEXT_NO_DEFAULT_INCLUDES: u32 = 1 << 0;
pub const CONTEXT_NO_ENVIRONMENT_NAMES: u32 = 1 << 1;

pub type KeymapCompileFlags = u32;
pub const KEYMAP_COMPILE_NO_FLAGS: u32 = 0;

pub type KeymapFormat = u32;
pub const KEYMAP_FORMAT_TEXT_V1: u32 = 1;
pub const KEYMAP_FORMAT_USE_ORIGINAL: u32 = 0xffff_ffff;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDirection {
    Up,
    Down,
}

pub type StateComponent = u32;
pub const STATE_MODS_DEPRESSED: u32 = 1 << 0;
pub const STATE_MODS_LATCHED: u32 = 1 << 1;
pub const STATE_MODS_LOCKED: u32 = 1 << 2;
pub const STATE_MODS_EFFECTIVE: u32 = 1 << 3;
pub const STATE_LAYOUT_DEPRESSED: u32 = 1 << 4;
pub const STATE_LAYOUT_LATCHED: u32 = 1 << 5;
pub const STATE_LAYOUT_LOCKED: u32 = 1 << 6;
pub const STATE_LAYOUT_EFFECTIVE: u32 = 1 << 7;
pub const STATE_LEDS: u32 = 1 << 8;

pub const MOD_NAME_SHIFT: &str = "Shift";
pub const MOD_NAME_CAPS: &str = "Lock";
pub const MOD_NAME_CTRL: &str = "Control";
pub const MOD_NAME_ALT: &str = "Mod1";
pub const MOD_NAME_NUM: &str = "Mod2";
pub const MOD_NAME_MOD3: &str = "Mod3";
pub const MOD_NAME_LOGO: &str = "Mod4";
pub const MOD_NAME_ISO_LEVEL3_SHIFT: &str = "Mod5";

pub const LED_NAME_CAPS: &str = "Caps Lock";
pub const LED_NAME_NUM: &str = "Num Lock";
pub const LED_NAME_SCROLL: &str = "Scroll Lock";

const MOD_IDX_SHIFT: usize = 0;
const MOD_IDX_LOCK: usize = 1;
const MOD_IDX_CTRL: usize = 2;
const MOD_IDX_MOD1: usize = 3;
const MOD_IDX_MOD2: usize = 4;
const MOD_IDX_MOD3: usize = 5;
const MOD_IDX_MOD4: usize = 6;
const MOD_IDX_MOD5: usize = 7;

const MOD_BIT_SHIFT: ModMask = 1 << MOD_IDX_SHIFT;
const MOD_BIT_LOCK: ModMask = 1 << MOD_IDX_LOCK;
const MOD_BIT_MOD2: ModMask = 1 << MOD_IDX_MOD2;

const LED_IDX_CAPS: LedIndex = 0;
const LED_IDX_NUM: LedIndex = 1;
const LED_IDX_SCROLL: LedIndex = 2;

const SCROLL_LOCK_BIT: u32 = 1 << 0;

#[inline]
fn cmp_ignore_ascii_case(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let n = ab.len().min(bb.len());
    for i in 0..n {
        match ab[i].to_ascii_lowercase().cmp(&bb[i].to_ascii_lowercase()) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    ab.len().cmp(&bb.len())
}

/// Return the XKB name for a keysym using the packed pure-Rust table (no `xkeysym` name table).
pub fn keysym_get_name(keysym: Keysym) -> String {
    let raw = keysym.raw();
    if raw == 0 {
        return "NoSymbol".to_string();
    }
    if let Ok(pos) =
        KEYSYM_VALUE_ORDER.binary_search_by_key(&raw, |&idx| KEYSYM_ENTRIES[idx as usize].1)
    {
        let mut first = pos;
        while first > 0 && KEYSYM_ENTRIES[KEYSYM_VALUE_ORDER[first - 1] as usize].1 == raw {
            first -= 1;
        }
        return keysym_entry_name(KEYSYM_ENTRIES[KEYSYM_VALUE_ORDER[first] as usize].0).to_string();
    }
    if (0x0100_0000..=0x0110_ffff).contains(&raw) {
        return format!("U{:04X}", raw - 0x0100_0000);
    }
    format!("0x{raw:08x}")
}

/// Look up a keysym by XKB name (zero heap allocation, zero `libxkbcommon`).
pub fn keysym_from_name(name: &str, flags: KeysymFlags) -> Keysym {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Keysym::new(0);
    }
    if let Ok(idx) =
        KEYSYM_ENTRIES.binary_search_by(|&(packed, _)| keysym_entry_name(packed).cmp(trimmed))
    {
        return Keysym::new(KEYSYM_ENTRIES[idx].1);
    }
    if (flags & KEYSYM_CASE_INSENSITIVE) != 0 {
        if let Ok(pos) = KEYSYM_LOWER_ORDER.binary_search_by(|&idx| {
            cmp_ignore_ascii_case(keysym_entry_name(KEYSYM_ENTRIES[idx as usize].0), trimmed)
        }) {
            let mut first = pos;
            while first > 0 {
                let prev_idx = KEYSYM_LOWER_ORDER[first - 1] as usize;
                if cmp_ignore_ascii_case(keysym_entry_name(KEYSYM_ENTRIES[prev_idx].0), trimmed)
                    == Ordering::Equal
                {
                    first -= 1;
                } else {
                    break;
                }
            }
            return Keysym::new(KEYSYM_ENTRIES[KEYSYM_LOWER_ORDER[first] as usize].1);
        }
    }
    if let Some(hex) = trimmed.strip_prefix('U').or_else(|| trimmed.strip_prefix("u")) {
        if (4..=6).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Ok(cp) = u32::from_str_radix(hex, 16) {
                if let Some(ch) = char::from_u32(cp) {
                    return Keysym::from_char(ch);
                }
            }
        }
    }
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        if let Ok(raw) = u32::from_str_radix(hex, 16) {
            return Keysym::new(raw);
        }
    }
    let mut chars = trimmed.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        return Keysym::from_char(ch);
    }
    Keysym::new(0)
}

#[derive(Clone, Debug)]
struct KeyEntry {
    kind: KeyKind,
    levels: [Keysym; 2],
}

impl Default for KeyEntry {
    fn default() -> Self {
        Self {
            kind: KeyKind::OneLevel,
            levels: [Keysym::new(0), Keysym::new(0)],
        }
    }
}

#[derive(Debug)]
struct LayoutData {
    name: String,
    keys: Box<[KeyEntry; 256]>,
}

#[derive(Debug)]
struct KeymapInner {
    text: String,
    layouts: Vec<LayoutData>,
}

#[derive(Debug, Clone)]
pub struct Context {
    _flags: ContextFlags,
}

impl Context {
    pub fn new(flags: ContextFlags) -> Self {
        Self {
            _flags: flags,
        }
    }

    pub fn get_raw_ptr(&self) -> *mut ffi::xkb_context {
        self as *const Self as *mut ffi::xkb_context
    }
}

#[derive(Debug, Clone)]
pub struct Keymap {
    inner: Arc<KeymapInner>,
}

impl Keymap {
    pub fn new_from_names<S: Borrow<str> + ?Sized>(
        _context: &Context,
        _rules: &S,
        _model: &S,
        layout: &S,
        _variant: &S,
        _options: Option<String>,
        _flags: KeymapCompileFlags,
    ) -> Option<Self> {
        let layout_str = layout.borrow().trim();
        let builtin_list: Vec<&'static BuiltinLayout> = if layout_str.is_empty() {
            vec![lookup_layout("us")]
        } else {
            layout_str
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(lookup_layout)
                .collect()
        };
        let builtin_list = if builtin_list.is_empty() {
            vec![lookup_layout("us")]
        } else {
            builtin_list
        };
        let text = generate_keymap_text(&builtin_list);
        let layouts = builtin_list.into_iter().map(build_layout_data).collect();
        Some(Self {
            inner: Arc::new(KeymapInner {
                text,
                layouts,
            }),
        })
    }

    pub fn new_from_string(
        _context: &Context,
        string: String,
        format: KeymapFormat,
        _flags: KeymapCompileFlags,
    ) -> Option<Self> {
        if format != KEYMAP_FORMAT_TEXT_V1 && format != KEYMAP_FORMAT_USE_ORIGINAL {
            return None;
        }
        let cleaned = string.trim_end_matches('\0').to_string();
        if !cleaned.contains("xkb_keymap") && !cleaned.contains("xkb_symbols") {
            return None;
        }
        let layouts = parse_minimal_layouts(&cleaned);
        Some(Self {
            inner: Arc::new(KeymapInner {
                text: cleaned,
                layouts,
            }),
        })
    }

    /// # Safety
    /// Caller must supply a valid readable file descriptor containing `size` bytes.
    #[cfg(feature = "wayland")]
    pub unsafe fn new_from_fd(
        context: &Context,
        fd: OwnedFd,
        size: usize,
        format: KeymapFormat,
        flags: KeymapCompileFlags,
    ) -> std::io::Result<Option<Self>> {
        use std::io::Read;
        let mut file = std::fs::File::from(fd);
        let mut buf = vec![0u8; size];
        let mut read_total = 0;
        while read_total < size {
            match file.read(&mut buf[read_total..]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        buf.truncate(read_total);
        if let Some(pos) = buf.iter().position(|&b| b == 0) {
            buf.truncate(pos);
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok(Self::new_from_string(context, text, format, flags))
    }

    pub fn get_as_string(&self, _format: KeymapFormat) -> String {
        self.inner.text.clone()
    }

    pub fn num_layouts(&self) -> LayoutIndex {
        self.inner.layouts.len().max(1) as LayoutIndex
    }

    pub fn num_layouts_for_key(&self, _key: Keycode) -> LayoutIndex {
        self.num_layouts()
    }

    pub fn layouts(&self) -> KeymapLayouts<'_> {
        KeymapLayouts {
            keymap: self,
            idx: 0,
        }
    }

    pub fn layout_get_name(&self, idx: LayoutIndex) -> &str {
        self.inner.layouts.get(idx as usize).map(|l| l.name.as_str()).unwrap_or("Unknown")
    }

    pub fn mod_get_index<S: Borrow<str> + ?Sized>(&self, name: &S) -> ModIndex {
        match name.borrow() {
            MOD_NAME_SHIFT => MOD_IDX_SHIFT as ModIndex,
            MOD_NAME_CAPS => MOD_IDX_LOCK as ModIndex,
            MOD_NAME_CTRL => MOD_IDX_CTRL as ModIndex,
            MOD_NAME_ALT => MOD_IDX_MOD1 as ModIndex,
            MOD_NAME_NUM => MOD_IDX_MOD2 as ModIndex,
            MOD_NAME_MOD3 => MOD_IDX_MOD3 as ModIndex,
            MOD_NAME_LOGO => MOD_IDX_MOD4 as ModIndex,
            MOD_NAME_ISO_LEVEL3_SHIFT => MOD_IDX_MOD5 as ModIndex,
            _ => MOD_INVALID,
        }
    }

    pub fn led_get_index<S: Borrow<str> + ?Sized>(&self, name: &S) -> LedIndex {
        match name.borrow() {
            LED_NAME_CAPS => LED_IDX_CAPS,
            LED_NAME_NUM => LED_IDX_NUM,
            LED_NAME_SCROLL => LED_IDX_SCROLL,
            _ => LED_INVALID,
        }
    }

    pub fn key_get_syms_by_level(
        &self,
        key: Keycode,
        layout: LayoutIndex,
        level: LevelIndex,
    ) -> &[Keysym] {
        let kc = key.raw() as usize;
        if kc >= 256 {
            return &[];
        }
        let Some(lay) =
            self.inner.layouts.get(layout as usize).or_else(|| self.inner.layouts.first())
        else {
            return &[];
        };
        let entry = &lay.keys[kc];
        let lvl = (level as usize).min(1);
        let sym = &entry.levels[lvl];
        if sym.raw() == 0 {
            &[]
        } else {
            std::slice::from_ref(sym)
        }
    }

    pub fn get_raw_ptr(&self) -> *mut ffi::xkb_keymap {
        Arc::as_ptr(&self.inner) as *mut ffi::xkb_keymap
    }
}

pub struct KeymapLayouts<'a> {
    keymap: &'a Keymap,
    idx: usize,
}

impl<'a> Iterator for KeymapLayouts<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let lay = self.keymap.inner.layouts.get(self.idx)?;
        self.idx += 1;
        Some(lay.name.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct State {
    keymap: Keymap,
    mod_refcounts: [u32; 8],
    depressed_mods: ModMask,
    latched_mods: ModMask,
    locked_mods: ModMask,
    depressed_layout: LayoutIndex,
    latched_layout: LayoutIndex,
    locked_layout: LayoutIndex,
    scroll_lock: bool,
}

impl State {
    pub fn new(keymap: &Keymap) -> Self {
        Self {
            keymap: keymap.clone(),
            mod_refcounts: [0; 8],
            depressed_mods: 0,
            latched_mods: 0,
            locked_mods: 0,
            depressed_layout: 0,
            latched_layout: 0,
            locked_layout: 0,
            scroll_lock: false,
        }
    }

    pub fn get_keymap(&self) -> Keymap {
        self.keymap.clone()
    }

    pub fn get_raw_ptr(&self) -> *mut ffi::xkb_state {
        self as *const Self as *mut ffi::xkb_state
    }

    fn effective_mods(&self) -> ModMask {
        self.depressed_mods | self.latched_mods | self.locked_mods
    }

    fn effective_layout(&self) -> LayoutIndex {
        let n = self.keymap.num_layouts();
        (self.depressed_layout + self.latched_layout + self.locked_layout) % n
    }

    fn led_bits(&self) -> u32 {
        let mut bits = 0u32;
        if (self.effective_mods() & MOD_BIT_LOCK) != 0 {
            bits |= 1 << LED_IDX_CAPS;
        }
        if (self.effective_mods() & MOD_BIT_MOD2) != 0 {
            bits |= 1 << LED_IDX_NUM;
        }
        if self.scroll_lock {
            bits |= 1 << LED_IDX_SCROLL;
        }
        bits
    }

    pub fn update_key(&mut self, key: Keycode, direction: KeyDirection) -> StateComponent {
        let prev_dep = self.depressed_mods;
        let prev_lock = self.locked_mods;
        let prev_eff = self.effective_mods();
        let prev_leds = self.led_bits();

        let sym = self
            .keymap
            .key_get_syms_by_level(key, 0, 0)
            .first()
            .copied()
            .unwrap_or(Keysym::new(0))
            .raw();

        let (dep_idx, lock_bit, is_scroll) = match sym {
            keysyms::KEY_Shift_L | keysyms::KEY_Shift_R => (Some(MOD_IDX_SHIFT), 0, false),
            keysyms::KEY_Control_L | keysyms::KEY_Control_R => (Some(MOD_IDX_CTRL), 0, false),
            keysyms::KEY_Alt_L | keysyms::KEY_Alt_R | keysyms::KEY_Meta_L | keysyms::KEY_Meta_R => {
                (Some(MOD_IDX_MOD1), 0, false)
            }
            keysyms::KEY_Super_L
            | keysyms::KEY_Super_R
            | keysyms::KEY_Hyper_L
            | keysyms::KEY_Hyper_R => (Some(MOD_IDX_MOD4), 0, false),
            keysyms::KEY_Caps_Lock => (None, MOD_BIT_LOCK, false),
            keysyms::KEY_Num_Lock => (None, MOD_BIT_MOD2, false),
            keysyms::KEY_Scroll_Lock => (None, 0, true),
            _ => (None, 0, false),
        };

        if let Some(idx) = dep_idx {
            let bit = 1u32 << idx;
            match direction {
                KeyDirection::Down => {
                    self.mod_refcounts[idx] = self.mod_refcounts[idx].saturating_add(1);
                    self.depressed_mods |= bit;
                }
                KeyDirection::Up => {
                    self.mod_refcounts[idx] = self.mod_refcounts[idx].saturating_sub(1);
                    if self.mod_refcounts[idx] == 0 {
                        self.depressed_mods &= !bit;
                    }
                }
            }
        }
        if lock_bit != 0 && direction == KeyDirection::Down {
            self.locked_mods ^= lock_bit;
        }
        if is_scroll && direction == KeyDirection::Down {
            self.scroll_lock = !self.scroll_lock;
            let _ = SCROLL_LOCK_BIT;
        }

        let mut changed = 0;
        if self.depressed_mods != prev_dep {
            changed |= STATE_MODS_DEPRESSED;
        }
        if self.locked_mods != prev_lock {
            changed |= STATE_MODS_LOCKED;
        }
        if self.effective_mods() != prev_eff {
            changed |= STATE_MODS_EFFECTIVE;
        }
        if self.led_bits() != prev_leds {
            changed |= STATE_LEDS;
        }
        changed
    }

    pub fn update_mask(
        &mut self,
        depressed_mods: ModMask,
        latched_mods: ModMask,
        locked_mods: ModMask,
        depressed_layout: LayoutIndex,
        latched_layout: LayoutIndex,
        locked_layout: LayoutIndex,
    ) -> StateComponent {
        let prev_dep = self.depressed_mods;
        let prev_lat = self.latched_mods;
        let prev_lock = self.locked_mods;
        let prev_eff = self.effective_mods();
        let prev_dlay = self.depressed_layout;
        let prev_llay = self.latched_layout;
        let prev_klay = self.locked_layout;
        let prev_elay = self.effective_layout();
        let prev_leds = self.led_bits();

        let n = self.keymap.num_layouts();
        self.depressed_mods = depressed_mods;
        self.latched_mods = latched_mods;
        self.locked_mods = locked_mods;
        self.depressed_layout = depressed_layout % n;
        self.latched_layout = latched_layout % n;
        self.locked_layout = locked_layout % n;

        // Keep refcounts roughly coherent if a modifier was force-cleared.
        for i in 0..8 {
            if (self.depressed_mods & (1 << i)) == 0 {
                self.mod_refcounts[i] = 0;
            }
        }

        let mut changed = 0;
        if self.depressed_mods != prev_dep {
            changed |= STATE_MODS_DEPRESSED;
        }
        if self.latched_mods != prev_lat {
            changed |= STATE_MODS_LATCHED;
        }
        if self.locked_mods != prev_lock {
            changed |= STATE_MODS_LOCKED;
        }
        if self.effective_mods() != prev_eff {
            changed |= STATE_MODS_EFFECTIVE;
        }
        if self.depressed_layout != prev_dlay {
            changed |= STATE_LAYOUT_DEPRESSED;
        }
        if self.latched_layout != prev_llay {
            changed |= STATE_LAYOUT_LATCHED;
        }
        if self.locked_layout != prev_klay {
            changed |= STATE_LAYOUT_LOCKED;
        }
        if self.effective_layout() != prev_elay {
            changed |= STATE_LAYOUT_EFFECTIVE;
        }
        if self.led_bits() != prev_leds {
            changed |= STATE_LEDS;
        }
        changed
    }

    pub fn mod_name_is_active<S: Borrow<str> + ?Sized>(
        &self,
        name: &S,
        type_: StateComponent,
    ) -> bool {
        let idx = self.keymap.mod_get_index(name);
        if idx == MOD_INVALID {
            return false;
        }
        let bit = 1u32 << idx;
        let mut mask = 0;
        if (type_ & STATE_MODS_DEPRESSED) != 0 {
            mask |= self.depressed_mods;
        }
        if (type_ & STATE_MODS_LATCHED) != 0 {
            mask |= self.latched_mods;
        }
        if (type_ & STATE_MODS_LOCKED) != 0 {
            mask |= self.locked_mods;
        }
        if (type_ & STATE_MODS_EFFECTIVE) != 0 {
            mask |= self.effective_mods();
        }
        (mask & bit) != 0
    }

    pub fn led_index_is_active(&self, idx: LedIndex) -> bool {
        if idx >= 32 {
            return false;
        }
        (self.led_bits() & (1 << idx)) != 0
    }

    pub fn layout_index_is_active(&self, idx: LayoutIndex, type_: StateComponent) -> bool {
        if (type_ & STATE_LAYOUT_EFFECTIVE) != 0 && self.effective_layout() == idx {
            return true;
        }
        if (type_ & STATE_LAYOUT_LOCKED) != 0 && self.locked_layout == idx {
            return true;
        }
        if (type_ & STATE_LAYOUT_LATCHED) != 0 && self.latched_layout == idx {
            return true;
        }
        if (type_ & STATE_LAYOUT_DEPRESSED) != 0 && self.depressed_layout == idx {
            return true;
        }
        false
    }

    pub fn serialize_mods(&self, components: StateComponent) -> ModMask {
        let mut mask = 0;
        if (components & STATE_MODS_DEPRESSED) != 0 {
            mask |= self.depressed_mods;
        }
        if (components & STATE_MODS_LATCHED) != 0 {
            mask |= self.latched_mods;
        }
        if (components & STATE_MODS_LOCKED) != 0 {
            mask |= self.locked_mods;
        }
        if (components & STATE_MODS_EFFECTIVE) != 0 {
            mask |= self.effective_mods();
        }
        mask
    }

    pub fn serialize_layout(&self, components: StateComponent) -> LayoutIndex {
        if (components & STATE_LAYOUT_EFFECTIVE) != 0 {
            self.effective_layout()
        } else if (components & STATE_LAYOUT_LOCKED) != 0 {
            self.locked_layout
        } else if (components & STATE_LAYOUT_LATCHED) != 0 {
            self.latched_layout
        } else if (components & STATE_LAYOUT_DEPRESSED) != 0 {
            self.depressed_layout
        } else {
            0
        }
    }

    pub fn key_get_layout(&self, _key: Keycode) -> LayoutIndex {
        self.effective_layout()
    }

    fn effective_level(&self, key: Keycode) -> LevelIndex {
        let kc = key.raw() as usize;
        if kc >= 256 {
            return 0;
        }
        let lay_idx = self.effective_layout() as usize;
        let Some(lay) =
            self.keymap.inner.layouts.get(lay_idx).or_else(|| self.keymap.inner.layouts.first())
        else {
            return 0;
        };
        let eff = self.effective_mods();
        let shift = (eff & MOD_BIT_SHIFT) != 0;
        let caps = (eff & MOD_BIT_LOCK) != 0;
        let num = (eff & MOD_BIT_MOD2) != 0;
        match lay.keys[kc].kind {
            KeyKind::OneLevel => 0,
            KeyKind::TwoLevel => usize::from(shift) as LevelIndex,
            KeyKind::Alphabetic => usize::from(shift ^ caps) as LevelIndex,
            KeyKind::Keypad => usize::from(shift ^ num) as LevelIndex,
        }
    }

    pub fn key_get_syms(&self, key: Keycode) -> &[Keysym] {
        let layout = self.key_get_layout(key);
        let level = self.effective_level(key);
        self.keymap.key_get_syms_by_level(key, layout, level)
    }

    pub fn key_get_one_sym(&self, key: Keycode) -> Keysym {
        self.key_get_syms(key).first().copied().unwrap_or(Keysym::new(0))
    }
}

fn build_layout_data(builtin: &BuiltinLayout) -> LayoutData {
    let mut keys = Box::new([(); 256].map(|()| KeyEntry::default()));
    for k in COMMON_KEYS {
        if (k.keycode as usize) < 256 {
            keys[k.keycode as usize] = KeyEntry {
                kind: k.kind,
                levels: [Keysym::new(k.normal), Keysym::new(k.shift)],
            };
        }
    }
    for k in builtin.keys {
        if (k.keycode as usize) < 256 {
            keys[k.keycode as usize] = KeyEntry {
                kind: k.kind,
                levels: [Keysym::new(k.normal), Keysym::new(k.shift)],
            };
        }
    }
    LayoutData {
        name: builtin.name.to_string(),
        keys,
    }
}

fn parse_minimal_layouts(text: &str) -> Vec<LayoutData> {
    let mut names: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("name[group") {
            if let Some(eq_idx) = rest.find('=') {
                let raw_val = trimmed[("name[group".len() + eq_idx + 1)..]
                    .trim()
                    .trim_end_matches(';')
                    .trim()
                    .trim_matches('"');
                if !raw_val.is_empty() {
                    names.push(raw_val.to_string());
                }
            }
        }
    }
    if names.is_empty() {
        return vec![build_layout_data(lookup_layout("us"))];
    }
    names
        .into_iter()
        .map(|name| {
            let builtin = if name.to_ascii_lowercase().contains("russian")
                || name.eq_ignore_ascii_case("ru")
            {
                lookup_layout("ru")
            } else {
                lookup_layout("us")
            };
            let mut data = build_layout_data(builtin);
            data.name = name;
            data
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_keysym_lookup_exact_case_insensitive_and_reverse() {
        assert_eq!(keysym_from_name("Return", KEYSYM_NO_FLAGS).raw(), keysyms::KEY_Return);
        assert_eq!(keysym_from_name("return", KEYSYM_CASE_INSENSITIVE).raw(), keysyms::KEY_Return);
        assert_eq!(
            keysym_from_name("cyrillic_ef", KEYSYM_CASE_INSENSITIVE).raw(),
            keysyms::KEY_Cyrillic_EF
        );
        assert_eq!(
            keysym_from_name("Cyrillic_ef", KEYSYM_NO_FLAGS).raw(),
            keysyms::KEY_Cyrillic_ef
        );
        assert_eq!(
            keysym_from_name("Cyrillic_EF", KEYSYM_NO_FLAGS).raw(),
            keysyms::KEY_Cyrillic_EF
        );
        assert_eq!(keysym_from_name("U00E4", KEYSYM_NO_FLAGS).raw(), 0x0000_00e4);
        assert_eq!(keysym_from_name("0xff0d", KEYSYM_NO_FLAGS).raw(), keysyms::KEY_Return);
        assert_eq!(keysym_from_name("Tab", KEYSYM_NO_FLAGS).raw(), keysyms::KEY_Tab);
        assert_eq!(keysym_from_name("Alt_L", KEYSYM_NO_FLAGS).raw(), keysyms::KEY_Alt_L);
        assert_eq!(keysym_get_name(Keysym::new(0)), "NoSymbol");
        assert_eq!(keysym_get_name(Keysym::new(keysyms::KEY_Return)), "Return");
        assert_eq!(keysym_get_name(Keysym::new(keysyms::KEY_Escape)), "Escape");
        assert_eq!(keysym_get_name(Keysym::new(0x0100_1234)), "U1234");
    }

    #[test]
    fn packed_keysym_table_roundtrips_all_entries() {
        for &(packed, val) in KEYSYM_ENTRIES {
            let name = keysym_entry_name(packed);
            assert_eq!(keysym_from_name(name, KEYSYM_NO_FLAGS).raw(), val);
            if val != 0 {
                let lower = name.to_ascii_lowercase();
                let ci = keysym_from_name(&lower, KEYSYM_CASE_INSENSITIVE).raw();
                assert!(ci != 0, "case-insensitive lookup failed for {name}");
            }
        }
    }
}
