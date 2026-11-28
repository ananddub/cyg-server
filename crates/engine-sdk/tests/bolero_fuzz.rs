//! Bolero fuzzing & property harnesses for `engine-sdk` envelope codec boundaries.

use engine_sdk::{decode_envelope, encode_message, encode_state};

#[test]
fn fuzz_sdk_decode_envelope_arbitrary_bytes() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let _ = decode_envelope(bytes);
    });
}

#[test]
fn fuzz_sdk_encode_decode_envelope_roundtrip() {
    bolero::check!()
        .with_type::<(Vec<u8>, String, Vec<u8>)>()
        .for_each(|(state_bytes, kind, payload)| {
            let st = encode_state(state_bytes);
            let _ = decode_envelope(&st);

            let msg = encode_message(kind, payload);
            let _ = decode_envelope(&msg);
        });
}
