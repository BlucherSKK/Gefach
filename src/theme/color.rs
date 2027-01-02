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
//! Color parsing for Openbox/gefach `themerc` files.

use crate::types::Color32F;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r,
            g,
            b,
            a,
        }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r,
            g,
            b,
            a: 255,
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        if let Some(hex) = s.strip_prefix('#') {
            if !hex.is_ascii() {
                return None;
            }
            let bytes = hex.as_bytes();
            let nibble =
                |b: u8| -> Option<u8> { (b as char).to_digit(16).map(|value| value as u8) };
            return match bytes.len() {
                3 => {
                    let r = nibble(bytes[0])? * 17;
                    let g = nibble(bytes[1])? * 17;
                    let b = nibble(bytes[2])? * 17;
                    Some(Self::rgb(r, g, b))
                }
                6 => {
                    let r = nibble(bytes[0])? * 16 + nibble(bytes[1])?;
                    let g = nibble(bytes[2])? * 16 + nibble(bytes[3])?;
                    let b = nibble(bytes[4])? * 16 + nibble(bytes[5])?;
                    Some(Self::rgb(r, g, b))
                }
                8 => {
                    let r = nibble(bytes[0])? * 16 + nibble(bytes[1])?;
                    let g = nibble(bytes[2])? * 16 + nibble(bytes[3])?;
                    let b = nibble(bytes[4])? * 16 + nibble(bytes[5])?;
                    let a = nibble(bytes[6])? * 16 + nibble(bytes[7])?;
                    Some(Self::new(r, g, b, a))
                }
                _ => None,
            };
        }

        let mut name = String::new();
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                name.push(c.to_ascii_lowercase());
            }
        }
        if name == "transparent" {
            return Some(Self::new(0, 0, 0, 0));
        }
        named_color(&name)
    }

    pub fn to_tiny_skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }

    pub fn to_color32f(self) -> Color32F {
        let a = self.a as f32 / 255.0;
        Color32F::new(
            (self.r as f32 / 255.0) * a,
            (self.g as f32 / 255.0) * a,
            (self.b as f32 / 255.0) * a,
            a,
        )
    }

    pub fn to_argb_bytes(self) -> [u8; 4] {
        [self.b, self.g, self.r, self.a]
    }

    /// `fg` is drawn over `self`. The result is opaque.
    pub fn over(self, fg: Self) -> Self {
        let a = fg.a as u32;
        let inv = 255 - a;
        Self::rgb(
            ((fg.r as u32 * a + self.r as u32 * inv) / 255) as u8,
            ((fg.g as u32 * a + self.g as u32 * inv) / 255) as u8,
            ((fg.b as u32 * a + self.b as u32 * inv) / 255) as u8,
        )
    }

    pub fn with_alpha_percent(self, percent: u8) -> Self {
        let mut color = self;
        color.a = ((self.a as u16 * percent as u16) / 100) as u8;
        color
    }
}

/// CSS named colors. Spaces, hyphens and underscores are removed before lookup.
fn named_color(name: &str) -> Option<Rgba> {
    const NAMES: &[(&str, u32)] = &[
        ("aliceblue", 0xf0f8ff),
        ("antiquewhite", 0xfaebd7),
        ("aqua", 0x00ffff),
        ("aquamarine", 0x7fffd4),
        ("azure", 0xf0ffff),
        ("beige", 0xf5f5dc),
        ("bisque", 0xffe4c4),
        ("black", 0x000000),
        ("blanchedalmond", 0xffebcd),
        ("blue", 0x0000ff),
        ("blueviolet", 0x8a2be2),
        ("brown", 0xa52a2a),
        ("burlywood", 0xdeb887),
        ("cadetblue", 0x5f9ea0),
        ("chartreuse", 0x7fff00),
        ("chocolate", 0xd2691e),
        ("coral", 0xff7f50),
        ("cornflowerblue", 0x6495ed),
        ("cornsilk", 0xfff8dc),
        ("crimson", 0xdc143c),
        ("cyan", 0x00ffff),
        ("darkblue", 0x00008b),
        ("darkcyan", 0x008b8b),
        ("darkgoldenrod", 0xb8860b),
        ("darkgray", 0xa9a9a9),
        ("darkgreen", 0x006400),
        ("darkgrey", 0xa9a9a9),
        ("darkkhaki", 0xbdb76b),
        ("darkmagenta", 0x8b008b),
        ("darkolivegreen", 0x556b2f),
        ("darkorange", 0xff8c00),
        ("darkorchid", 0x9932cc),
        ("darkred", 0x8b0000),
        ("darksalmon", 0xe9967a),
        ("darkseagreen", 0x8fbc8f),
        ("darkslateblue", 0x483d8b),
        ("darkslategray", 0x2f4f4f),
        ("darkslategrey", 0x2f4f4f),
        ("darkturquoise", 0x00ced1),
        ("darkviolet", 0x9400d3),
        ("deeppink", 0xff1493),
        ("deepskyblue", 0x00bfff),
        ("dimgray", 0x696969),
        ("dimgrey", 0x696969),
        ("dodgerblue", 0x1e90ff),
        ("firebrick", 0xb22222),
        ("floralwhite", 0xfffaf0),
        ("forestgreen", 0x228b22),
        ("fuchsia", 0xff00ff),
        ("gainsboro", 0xdcdcdc),
        ("ghostwhite", 0xf8f8ff),
        ("gold", 0xffd700),
        ("goldenrod", 0xdaa520),
        ("gray", 0x808080),
        ("green", 0x008000),
        ("greenyellow", 0xadff2f),
        ("grey", 0x808080),
        ("honeydew", 0xf0fff0),
        ("hotpink", 0xff69b4),
        ("indianred", 0xcd5c5c),
        ("indigo", 0x4b0082),
        ("ivory", 0xfffff0),
        ("khaki", 0xf0e68c),
        ("lavender", 0xe6e6fa),
        ("lavenderblush", 0xfff0f5),
        ("lawngreen", 0x7cfc00),
        ("lemonchiffon", 0xfffacd),
        ("lightblue", 0xadd8e6),
        ("lightcoral", 0xf08080),
        ("lightcyan", 0xe0ffff),
        ("lightgoldenrodyellow", 0xfafad2),
        ("lightgray", 0xd3d3d3),
        ("lightgreen", 0x90ee90),
        ("lightgrey", 0xd3d3d3),
        ("lightpink", 0xffb6c1),
        ("lightsalmon", 0xffa07a),
        ("lightseagreen", 0x20b2aa),
        ("lightskyblue", 0x87cefa),
        ("lightslategray", 0x778899),
        ("lightslategrey", 0x778899),
        ("lightsteelblue", 0xb0c4de),
        ("lightyellow", 0xffffe0),
        ("lime", 0x00ff00),
        ("limegreen", 0x32cd32),
        ("linen", 0xfaf0e6),
        ("magenta", 0xff00ff),
        ("maroon", 0x800000),
        ("mediumaquamarine", 0x66cdaa),
        ("mediumblue", 0x0000cd),
        ("mediumorchid", 0xba55d3),
        ("mediumpurple", 0x9370db),
        ("mediumseagreen", 0x3cb371),
        ("mediumslateblue", 0x7b68ee),
        ("mediumspringgreen", 0x00fa9a),
        ("mediumturquoise", 0x48d1cc),
        ("mediumvioletred", 0xc71585),
        ("midnightblue", 0x191970),
        ("mintcream", 0xf5fffa),
        ("mistyrose", 0xffe4e1),
        ("moccasin", 0xffe4b5),
        ("navajowhite", 0xffdead),
        ("navy", 0x000080),
        ("oldlace", 0xfdf5e6),
        ("olive", 0x808000),
        ("olivedrab", 0x6b8e23),
        ("orange", 0xffa500),
        ("orangered", 0xff4500),
        ("orchid", 0xda70d6),
        ("palegoldenrod", 0xeee8aa),
        ("palegreen", 0x98fb98),
        ("paleturquoise", 0xafeeee),
        ("palevioletred", 0xdb7093),
        ("papayawhip", 0xffefd5),
        ("peachpuff", 0xffdab9),
        ("peru", 0xcd853f),
        ("pink", 0xffc0cb),
        ("plum", 0xdda0dd),
        ("powderblue", 0xb0e0e6),
        ("purple", 0x800080),
        ("rebeccapurple", 0x663399),
        ("red", 0xff0000),
        ("rosybrown", 0xbc8f8f),
        ("royalblue", 0x4169e1),
        ("saddlebrown", 0x8b4513),
        ("salmon", 0xfa8072),
        ("sandybrown", 0xf4a460),
        ("seagreen", 0x2e8b57),
        ("seashell", 0xfff5ee),
        ("sienna", 0xa0522d),
        ("silver", 0xc0c0c0),
        ("skyblue", 0x87ceeb),
        ("slateblue", 0x6a5acd),
        ("slategray", 0x708090),
        ("slategrey", 0x708090),
        ("snow", 0xfffafa),
        ("springgreen", 0x00ff7f),
        ("steelblue", 0x4682b4),
        ("tan", 0xd2b48c),
        ("teal", 0x008080),
        ("thistle", 0xd8bfd8),
        ("tomato", 0xff6347),
        ("turquoise", 0x40e0d0),
        ("violet", 0xee82ee),
        ("wheat", 0xf5deb3),
        ("white", 0xffffff),
        ("whitesmoke", 0xf5f5f5),
        ("yellow", 0xffff00),
        ("yellowgreen", 0x9acd32),
    ];
    let idx = NAMES.binary_search_by_key(&name, |row| row.0).ok()?;
    let rgb = NAMES[idx].1;
    Some(Rgba::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parser_rejects_multibyte_without_panicking() {
        assert_eq!(Rgba::parse("#ff0000"), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(Rgba::parse("#f00"), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(Rgba::parse("#ff000080"), Some(Rgba::new(255, 0, 0, 128)));
        assert_eq!(Rgba::parse("#éa"), None);
        assert_eq!(Rgba::parse("#éé"), None);
        assert_eq!(Rgba::parse("#éééé"), None);
    }

    #[test]
    fn color_conversions_parse_hex_and_compose_exactly() {
        for (input, expected) in [
            ("#123", Rgba::new(0x11, 0x22, 0x33, 255)),
            ("#123456", Rgba::new(0x12, 0x34, 0x56, 255)),
            ("#abcdef12", Rgba::new(0xab, 0xcd, 0xef, 0x12)),
            ("  #0a0B0c  ", Rgba::new(0x0a, 0x0b, 0x0c, 255)),
            ("#0f0f0f0f", Rgba::new(0x0f, 0x0f, 0x0f, 0x0f)),
        ] {
            assert_eq!(Rgba::parse(input), Some(expected), "{input}");
        }
        assert_eq!(Rgba::parse("transparent"), Some(Rgba::new(0, 0, 0, 0)));
        assert_eq!(Rgba::parse("Rebecca Purple"), Some(Rgba::rgb(0x66, 0x33, 0x99)));
        assert_eq!(Rgba::parse("rebeccapurple"), Some(Rgba::rgb(0x66, 0x33, 0x99)));
        assert_eq!(Rgba::parse("#12g456"), None);
        assert_eq!(Rgba::parse("#12"), None);
        assert_eq!(Rgba::parse(""), None);
    }

    #[test]
    fn to_color32f_premultiplies_and_to_argb_bytes_orders_channels() {
        let opaque = Rgba::new(255, 128, 0, 255).to_color32f();
        assert!((opaque.r - 1.0).abs() < 1e-6);
        assert!((opaque.g - 128.0 / 255.0).abs() < 1e-6);
        assert!((opaque.b - 0.0).abs() < 1e-6);
        assert!((opaque.a - 1.0).abs() < 1e-6);

        let half = Rgba::new(128, 64, 32, 128).to_color32f();
        let a = 128.0_f32 / 255.0;
        assert!((half.r - (128.0 / 255.0) * a).abs() < 1e-6);
        assert!((half.g - (64.0 / 255.0) * a).abs() < 1e-6);
        assert!((half.b - (32.0 / 255.0) * a).abs() < 1e-6);
        assert!((half.a - a).abs() < 1e-6);

        let zero = Rgba::new(255, 255, 255, 0).to_color32f();
        assert_eq!((zero.r, zero.g, zero.b, zero.a), (0.0, 0.0, 0.0, 0.0));

        assert_eq!(Rgba::new(0x12, 0x34, 0x56, 0x78).to_argb_bytes(), [0x56, 0x34, 0x12, 0x78]);
        assert_eq!(Rgba::new(0, 255, 0, 1).to_argb_bytes(), [0, 255, 0, 1]);
    }

    #[test]
    fn rgba_over_and_alpha_percent_match_exact_formulas() {
        let bg = Rgba::new(10, 20, 30, 255);
        for (fg, expected) in [
            (Rgba::new(200, 100, 50, 128), Rgba::new(105, 60, 40, 255)),
            (Rgba::new(200, 100, 50, 0), Rgba::new(10, 20, 30, 255)),
            (Rgba::new(200, 100, 50, 255), Rgba::new(200, 100, 50, 255)),
            (Rgba::new(1, 2, 3, 1), Rgba::new(9, 19, 29, 255)),
            (Rgba::new(255, 255, 255, 254), Rgba::new(254, 254, 254, 255)),
        ] {
            assert_eq!(bg.over(fg), expected, "{fg:?}");
        }
        assert_eq!(
            Rgba::new(255, 0, 128, 255).over(Rgba::new(1, 2, 3, 1)),
            Rgba::new(254, 0, 127, 255)
        );
        assert_eq!(
            Rgba::new(12, 34, 56, 255).over(Rgba::new(78, 90, 123, 127)),
            Rgba::new(44, 61, 89, 255)
        );

        for (alpha, percent, expected) in [
            (255, 0, 0),
            (255, 1, 2),
            (255, 50, 127),
            (255, 100, 255),
            (128, 0, 0),
            (128, 1, 1),
            (128, 50, 64),
            (128, 100, 128),
            (1, 100, 1),
            (0, 100, 0),
        ] {
            let color = Rgba::new(1, 2, 3, alpha).with_alpha_percent(percent);
            assert_eq!(color.a, expected, "alpha={alpha} percent={percent}");
            assert_eq!((color.r, color.g, color.b), (1, 2, 3));
        }
    }
}
