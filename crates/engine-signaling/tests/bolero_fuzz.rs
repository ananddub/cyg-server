//! Bolero fuzzing & property harnesses for `engine-signaling` untrusted JSON & hub boundaries.

use engine_signaling::{SignalHub, SignalMsg};

#[test]
fn fuzz_signal_msg_json_decode_never_panics() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Ok(msg) = serde_json::from_slice::<SignalMsg>(bytes) {
            // Any validly parsed SignalMsg must re-serialize cleanly
            let re_encoded = serde_json::to_vec(&msg).unwrap();
            let decoded: SignalMsg = serde_json::from_slice(&re_encoded).unwrap();
            assert_eq!(msg, decoded);
        }
    });
}

#[test]
fn fuzz_signal_hub_concurrent_join_and_leave() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    bolero::check!()
        .with_type::<Vec<(u8, u8)>>()
        .for_each(|ops| {
            rt.block_on(async {
                let hub = SignalHub::new();
                for &(op, id_raw) in ops.iter().take(32) {
                    let peer = format!("peer_{}", id_raw % 12);
                    let room = format!("room_{}", id_raw % 4);
                    if op % 2 == 0 {
                        let _ = hub.register(peer.into(), room.into(), 8).await;
                    } else {
                        hub.unregister(&peer, &room).await;
                    }
                }
            });
        });
}
