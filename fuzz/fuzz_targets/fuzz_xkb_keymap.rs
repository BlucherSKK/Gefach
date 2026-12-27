#![no_main]

use libfuzzer_sys::fuzz_target;
use xkbcommon::xkb;

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(64 * 1024)];
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let _ = xkb::Keymap::new_from_string(
        &context,
        text.to_string(),
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    );
});
