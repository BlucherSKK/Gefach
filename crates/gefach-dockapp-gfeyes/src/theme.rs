// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Eye themes. A theme is a directory on the same kind of search path as a
//! cursor theme, with one text file named `eyes`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gefach_dockapp_abi::DockappRgba;

/// Colors and iris proportions for one pair of eyes.
/// `None` outline or lid follows the dockapp style at draw time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeTheme {
    pub sclera: DockappRgba,
    pub outline: Option<DockappRgba>,
    pub iris: DockappRgba,
    pub pupil: DockappRgba,
    pub highlight: DockappRgba,
    pub lid: Option<DockappRgba>,
    pub iris_scale: f32,
    pub pupil_scale: f32,
}

impl EyeTheme {
    pub fn builtin() -> Self {
        Self {
            sclera: DockappRgba::rgb(0xf4, 0xf6, 0xf8),
            outline: None,
            iris: DockappRgba::rgb(0x4c, 0x6f, 0x99),
            pupil: DockappRgba::rgb(0x10, 0x12, 0x16),
            highlight: DockappRgba::rgb(0xff, 0xff, 0xff),
            lid: None,
            iris_scale: 0.44,
            pupil_scale: 0.62,
        }
    }
}

/// Load `name`. `default`, `builtin`, and an empty name stay the built-in look.
/// A missing or unreadable theme does too.
pub fn load(name: &str) -> EyeTheme {
    load_from(name, &search_roots())
}

pub fn load_from(name: &str, roots: &[PathBuf]) -> EyeTheme {
    let name = name.trim();
    if name.is_empty()
        || name.eq_ignore_ascii_case("default")
        || name.eq_ignore_ascii_case("builtin")
        || !theme_name_ok(name)
    {
        return EyeTheme::builtin();
    }
    for root in roots {
        let dir = root.join(name);
        let nested = dir.join("eyes");
        if nested.is_file() {
            if let Some(theme) = read_theme(&nested) {
                return theme;
            }
        } else if dir.is_file() {
            if let Some(theme) = read_theme(&dir) {
                return theme;
            }
        }
    }
    EyeTheme::builtin()
}

pub fn parse(text: &str) -> EyeTheme {
    let mut theme = EyeTheme::builtin();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "sclera" => {
                if let Some(color) = parse_color(value) {
                    theme.sclera = color;
                }
            }
            "iris" => {
                if let Some(color) = parse_color(value) {
                    theme.iris = color;
                }
            }
            "pupil" => {
                if let Some(color) = parse_color(value) {
                    theme.pupil = color;
                }
            }
            "highlight" => {
                if let Some(color) = parse_color(value) {
                    theme.highlight = color;
                }
            }
            "outline" => {
                if value.eq_ignore_ascii_case("theme") {
                    theme.outline = None;
                } else if let Some(color) = parse_color(value) {
                    theme.outline = Some(color);
                }
            }
            "lid" => {
                if value.eq_ignore_ascii_case("theme") {
                    theme.lid = None;
                } else if let Some(color) = parse_color(value) {
                    theme.lid = Some(color);
                }
            }
            "iris-scale" => {
                if let Some(scale) = parse_scale(value) {
                    theme.iris_scale = scale;
                }
            }
            "pupil-scale" => {
                if let Some(scale) = parse_scale(value) {
                    theme.pupil_scale = scale;
                }
            }
            _ => {}
        }
    }
    theme
}

pub(crate) fn search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = env::var_os("HOME").filter(|h| !h.is_empty()) {
        let home = PathBuf::from(home);
        roots.push(home.join(".local/share/gefach/eyes"));
        roots.push(home.join(".config/gefach/eyes"));
    }
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            let path = PathBuf::from(xdg).join("gefach/eyes");
            if !roots.contains(&path) {
                roots.insert(0, path);
            }
        }
    }
    let data_dirs =
        env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for part in data_dirs.split(':').filter(|s| !s.is_empty()) {
        roots.push(PathBuf::from(part).join("gefach/eyes"));
    }
    for extra in ["/usr/local/share/gefach/eyes", "/usr/share/gefach/eyes"] {
        let path = PathBuf::from(extra);
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    roots
}

pub(crate) fn theme_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

fn read_theme(path: &Path) -> Option<EyeTheme> {
    let text = fs::read_to_string(path).ok()?;
    Some(parse(&text))
}

fn parse_scale(value: &str) -> Option<f32> {
    let scale: f32 = value.parse().ok()?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    Some(scale.clamp(0.15, 0.9))
}

fn parse_color(value: &str) -> Option<DockappRgba> {
    let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
    let hex = if hex.len() == 3 {
        let mut expanded = String::with_capacity(6);
        for ch in hex.chars() {
            expanded.push(ch);
            expanded.push(ch);
        }
        expanded
    } else {
        hex.to_string()
    };
    match hex.len() {
        6 => {
            let n = u32::from_str_radix(&hex, 16).ok()?;
            Some(DockappRgba::from_rgb24(n, 255))
        }
        8 => {
            let n = u32::from_str_radix(&hex, 16).ok()?;
            Some(DockappRgba::new(
                ((n >> 24) & 0xff) as u8,
                ((n >> 16) & 0xff) as u8,
                ((n >> 8) & 0xff) as u8,
                (n & 0xff) as u8,
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_overrides_only_the_named_parts() {
        let theme = parse(
            "
            # a custom pair
            iris=#9c2f2f
            pupil=#140808
            outline=theme
            lid=#221114
            iris-scale=0.6
            no-such=1
            ",
        );
        let builtin = EyeTheme::builtin();
        assert_eq!(theme.iris, DockappRgba::rgb(0x9c, 0x2f, 0x2f));
        assert_eq!(theme.pupil, DockappRgba::rgb(0x14, 0x08, 0x08));
        assert_eq!(theme.sclera, builtin.sclera);
        assert_eq!(theme.outline, None);
        assert_eq!(theme.lid, Some(DockappRgba::rgb(0x22, 0x11, 0x14)));
        assert!((theme.iris_scale - 0.6).abs() < f32::EPSILON);
        assert!((theme.pupil_scale - builtin.pupil_scale).abs() < f32::EPSILON);
    }

    #[test]
    fn short_hex_and_alpha_parse() {
        let theme = parse("highlight=#abc\nsclera=#11223380\n");
        assert_eq!(theme.highlight, DockappRgba::rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(theme.sclera, DockappRgba::new(0x11, 0x22, 0x33, 0x80));
    }

    #[test]
    fn directory_theme_wins_over_a_later_root() {
        let tmp = std::env::temp_dir().join(format!("gfeyes-theme-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let first = tmp.join("a");
        let second = tmp.join("b");
        fs::create_dir_all(first.join("blood")).unwrap();
        fs::write(first.join("blood/eyes"), "iris=#010203\n").unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(second.join("blood"), "iris=#040506\n").unwrap();
        let theme = load_from("blood", &[first, second]);
        assert_eq!(theme.iris, DockappRgba::rgb(1, 2, 3));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn missing_or_unsafe_name_stays_builtin() {
        let builtin = EyeTheme::builtin();
        assert_eq!(load_from("default", &[]), builtin);
        assert_eq!(load_from("../blood", &[]), builtin);
        assert_eq!(load_from("nope", &[PathBuf::from("/no/such/gfeyes")]), builtin);
    }
}
