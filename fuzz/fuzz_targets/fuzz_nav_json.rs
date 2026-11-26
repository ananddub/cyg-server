#![no_main]
use libfuzzer_sys::fuzz_target;
use engine_nav::NavGrid2D;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = NavGrid2D::from_json(s);
    }
});
