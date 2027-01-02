// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Dockapp phrases for every language the Archinstall menu offers.
//!
//! Day and month names are CLDR abbreviations, clipped to the calendar column.
//! `<core><language>` wins. Otherwise the language is `LANG`, then `LC_ALL`,
//! then `LC_MESSAGES`.

use crate::{DockappParam, find_param};

include!("i18n_data.rs");

const FIELD_COUNT: usize = 29;

/// Phrases one dockapp draws. Every field is a non-empty static string.
#[derive(Clone, Copy, Debug)]
pub struct Phrases {
    pub id: &'static str,
    pub days: [&'static str; 7],
    pub months: [&'static str; 12],
    pub mute: &'static str,
    pub vol: &'static str,
    pub na: &'static str,
    pub cpu_temp: &'static str,
    pub gpu_temp: &'static str,
    pub cpu_load: &'static str,
    pub gpu_load: &'static str,
    pub ram_load: &'static str,
    pub vram_load: &'static str,
}

/// Archinstall language id for `configured`, or for `env_lang` when `configured` is empty.
pub fn resolve_lang_from(configured: Option<&str>, env_lang: &str) -> &'static str {
    let configured = configured.map(str::trim).filter(|value| !value.is_empty());
    canonical_lang(configured.unwrap_or(env_lang))
}

/// `<core><language>` when it is set, otherwise the process locale.
pub fn resolve_lang(configured: Option<&str>) -> &'static str {
    resolve_lang_from(configured, &lang_from_env())
}

/// `LANG`, then `LC_ALL`, then `LC_MESSAGES`. An empty value is skipped.
pub fn lang_from_env() -> String {
    for key in ["LANG", "LC_ALL", "LC_MESSAGES"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "en".to_string()
}

/// Language passed by the compositor, or the process locale when the param is absent.
///
/// # Safety
/// `params` must contain valid pointer/length pairs, as with [`find_param`].
pub unsafe fn lang_from_params(params: &[DockappParam]) -> &'static str {
    let raw = unsafe { find_param(params, "lang") }
        .or_else(|| unsafe { find_param(params, "language") })
        .unwrap_or("");
    if raw.is_empty() {
        canonical_lang(&lang_from_env())
    } else {
        canonical_lang(raw)
    }
}

/// Map a POSIX tag, an Archinstall code, or an English/native language name to an id.
pub fn canonical_lang(raw: &str) -> &'static str {
    let head = raw.trim().split(['.', '@']).next().unwrap_or("").trim();
    if head.is_empty() || head.eq_ignore_ascii_case("c") || head.eq_ignore_ascii_case("posix") {
        return "en";
    }
    let display = head.to_lowercase();
    if let Some(id) = alias_id(&display) {
        return id;
    }
    let lower = head.replace('-', "_").to_ascii_lowercase();
    match lower.as_str() {
        "zh_cn" | "zh_hans" | "zh_sg" => "zh-CN",
        "zh_tw" | "zh_hant" | "zh_hk" | "zh_mo" => "zh-TW",
        "pt_br" => "pt_BR",
        "iw" | "iw_il" => "he",
        "in" | "in_id" => "id",
        "ji" => "yi",
        "nb_no" => "nb",
        "nn_no" => "nn",
        "sh" | "sh_yu" | "sr_latn" => "sh",
        _ => {
            if let Some(id) = row_id_exact(&lower) {
                return id;
            }
            let primary = lower.split('_').next().unwrap_or(lower.as_str());
            if let Some(id) = row_id_exact(primary) {
                return id;
            }
            if primary == "zh" {
                "zh-CN"
            } else {
                "en"
            }
        }
    }
}

/// Short label for the microphone knob. Russian uses the full short word `МИКРО`;
/// other languages use the common abbreviation `MIC`.
pub fn microphone_label(lang: &str) -> &'static str {
    match canonical_lang(lang) {
        "ru" => "МИКРО",
        _ => "MIC",
    }
}

pub fn phrases(lang: &str) -> Phrases {
    let id = canonical_lang(lang);
    let row = find_row(id).unwrap_or_else(|| find_row("en").expect("english dockapp phrases"));
    let fields = split_row(row);
    Phrases {
        id: fields[0],
        days: [fields[1], fields[2], fields[3], fields[4], fields[5], fields[6], fields[7]],
        months: [
            fields[8], fields[9], fields[10], fields[11], fields[12], fields[13], fields[14],
            fields[15], fields[16], fields[17], fields[18], fields[19],
        ],
        mute: fields[20],
        vol: fields[21],
        na: fields[22],
        cpu_temp: fields[23],
        gpu_temp: fields[24],
        cpu_load: fields[25],
        gpu_load: fields[26],
        ram_load: fields[27],
        vram_load: fields[28],
    }
}

fn alias_id(name: &str) -> Option<&'static str> {
    NAME_ALIASES
        .binary_search_by(|(alias, _)| (*alias).cmp(name))
        .ok()
        .map(|index| NAME_ALIASES[index].1)
        .and_then(row_id_exact)
}

fn row_id_exact(id: &str) -> Option<&'static str> {
    find_row(id).map(|row| row.split_once('\t').map(|(head, _)| head).unwrap_or(row))
}

fn find_row(id: &str) -> Option<&'static str> {
    let index = PHRASE_ROWS.binary_search_by(|row| row_id(row).cmp(id)).ok()?;
    Some(PHRASE_ROWS[index])
}

fn row_id(row: &str) -> &str {
    row.split_once('\t').map(|(id, _)| id).unwrap_or(row)
}

fn split_row(row: &'static str) -> [&'static str; FIELD_COUNT] {
    let mut out = [""; FIELD_COUNT];
    let mut rest = row;
    for slot in &mut out[..FIELD_COUNT - 1] {
        let Some((head, tail)) = rest.split_once('\t') else {
            *slot = rest;
            return out;
        };
        *slot = head;
        rest = tail;
    }
    out[FIELD_COUNT - 1] = rest;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_archinstall_language_has_a_complete_row() {
        let mut prev = "";
        assert!(PHRASE_ROWS.len() >= 180);
        for row in PHRASE_ROWS {
            let fields = split_row(row);
            assert!(fields.iter().all(|field| !field.is_empty()), "{row}");
            assert!(fields[0] > prev, "rows must be sorted, {} then {}", prev, fields[0]);
            prev = fields[0];
        }
        let mut prev_name = "";
        for (name, id) in NAME_ALIASES {
            assert!(name > &prev_name);
            assert!(row_id_exact(id).is_some(), "{name} -> {id}");
            prev_name = name;
        }
    }

    #[test]
    fn posix_tags_names_and_core_override_resolve() {
        assert_eq!(canonical_lang("ru_RU.UTF-8"), "ru");
        assert_eq!(canonical_lang("pt_BR.UTF-8"), "pt_BR");
        assert_eq!(canonical_lang("zh_CN.UTF-8"), "zh-CN");
        assert_eq!(canonical_lang("zh_TW"), "zh-TW");
        assert_eq!(canonical_lang("Deutsch"), "de");
        assert_eq!(canonical_lang("Русский"), "ru");
        assert_eq!(canonical_lang("C"), "en");
        assert_eq!(canonical_lang("not-a-language"), "en");
        assert_eq!(phrases("ru").days[0], "ВС");
        assert_eq!(phrases("ru").months[0], "ЯНВ");
        assert_eq!(phrases("en").mute, "MUTE");
        assert_eq!(microphone_label("en"), "MIC");
        assert_eq!(microphone_label("ru_RU.UTF-8"), "МИКРО");
        assert_eq!(phrases("en").cpu_temp, "cpu-temp");
        assert_eq!(phrases("ru").na, "Н/Д");
        assert_eq!(resolve_lang_from(None, "de_DE.UTF-8"), "de");
        assert_eq!(resolve_lang_from(Some("fr"), "de_DE.UTF-8"), "fr");
        assert_eq!(resolve_lang_from(Some("  "), "uk_UA.UTF-8"), "uk");
    }
}
