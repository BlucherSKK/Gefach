#![no_main]

use gefach::fuzz_hooks::pump_client_wire;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let with_rights = data.first().copied().unwrap_or(0) & 1 == 1;
    let payload = if data.len() > 1 {
        &data[1..]
    } else {
        data
    };
    pump_client_wire(payload, with_rights);
});
