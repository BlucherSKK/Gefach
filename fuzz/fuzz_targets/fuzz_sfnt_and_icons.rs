#![no_main]

use gefach::icons::{decode_png_bytes, decode_svg_bytes};
use gefach::theme::font::sfnt_family_name;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(256 * 1024)];
    let _ = sfnt_family_name(data);
    let _ = xcursor::parser::parse_xcursor(data);
    let size = data.first().copied().unwrap_or(16).clamp(1, 64);
    let _ = decode_png_bytes(data, u32::from(size));
    let _ = decode_svg_bytes(data, u32::from(size));
});
