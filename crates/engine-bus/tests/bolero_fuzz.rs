//! Bolero fuzzing & property harnesses for `engine-bus` lock-free channels & delta shedding.

use bytes::Bytes;
use engine_bus::{Bus, FrameKind, OutFrame};

#[test]
fn fuzz_bus_delta_push_and_drain_never_panics() {
    let bus = Bus::new(1024, 1024);

    bolero::check!()
        .with_type::<Vec<u8>>()
        .for_each(|ops| {
            for &kind in ops.iter().take(64) {
                let frame = OutFrame {
                    peer_id: "p1".into(),
                    kind: if kind % 3 == 0 {
                        FrameKind::Reliable
                    } else {
                        FrameKind::Unreliable
                    },
                    bytes: Bytes::from_static(b"delta"),
                };
                bus.send_delta(frame);
            }
            while bus.deltas.rx.try_recv().is_ok() {}
        });
}
