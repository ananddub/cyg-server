#![no_main]
use libfuzzer_sys::fuzz_target;
use engine_webrtc_protocol::FragmentAssembler;

fuzz_target!(|data: &[u8]| {
    let mut asm = FragmentAssembler::new();
    let _ = asm.push(data, 100);
});
