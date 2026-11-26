#![no_main]
use libfuzzer_sys::fuzz_target;
use engine_webrtc_protocol::{AckFrame, ChecksumFrame, decode_frame};

fuzz_target!(|data: &[u8]| {
    let _ = decode_frame(data);
    let _ = AckFrame::from_bytes(data);
    let _ = ChecksumFrame::from_bytes(data);
});
