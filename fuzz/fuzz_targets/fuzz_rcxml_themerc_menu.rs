#![no_main]

use gefach::config::rcxml::RcXml;
use gefach::menu::MenuConfig;
use gefach::theme::Theme;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(64 * 1024)];
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut rc = RcXml::default();
    let _ = rc.merge_xml(text);
    let mut menu = MenuConfig::default();
    let _ = menu.merge_xml(text);
    let mut theme = Theme::default();
    theme.apply_str(text);
});
