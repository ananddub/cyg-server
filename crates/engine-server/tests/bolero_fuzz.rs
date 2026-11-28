//! Bolero fuzzing & property harnesses for `engine-server` auth JWT and packet demux boundaries.

use engine_server::auth::verify_hs256;
use engine_server::classify_packet;

#[test]
fn fuzz_verify_hs256_forged_and_malformed_tokens_never_panic() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Ok(token) = std::str::from_utf8(bytes) {
            // Untrusted client JWT must either succeed cleanly or return Err, never panic
            let _ = verify_hs256(token, b"super-secret-signing-key", 1_700_000_000);
        }
    });
}

#[test]
fn fuzz_classify_packet_arbitrary_bytes_never_panic() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let _ = classify_packet(bytes);
    });
}
