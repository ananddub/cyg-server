#![no_main]
use libfuzzer_sys::fuzz_target;
use engine_signaling::SignalMsg;

fuzz_target!(|data: &[u8]| {
    let _ = serde_json::from_slice::<SignalMsg>(data);
});
