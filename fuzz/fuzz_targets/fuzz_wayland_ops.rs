#![no_main]

use gefach::fuzz_hooks::pump_client_structured;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    pump_client_structured(data);
});
