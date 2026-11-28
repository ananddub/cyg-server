//! DHAT heap-allocation verification for `engine-bus` bounded ring-channel hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use bytes::Bytes;
use engine_bus::{Bus, InputMsg, Via};

#[test]
fn dhat_zero_alloc_bus_ring_push_and_drain() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let bus = Bus::new(64, 64);
    let static_payload = Bytes::from_static(b"input-frame-payload");

    // Warmup bounded RingChannel
    bus.inputs.push(InputMsg {
        player_id: 1,
        seq: 0,
        payload: static_payload.clone(),
        arrival_ns: 100,
        via: Via::NativeUdp,
        command: false,
    });
    while bus.inputs.rx.try_recv().is_ok() {}

    // ─── Measure hot-path allocations (push + pop + overflow drop-oldest) ───
    let before = dhat::HeapStats::get();

    for seq in 1..=100u16 {
        bus.inputs.push(InputMsg {
            player_id: 1,
            seq,
            payload: static_payload.clone(),
            arrival_ns: u64::from(seq) * 100,
            via: Via::NativeUdp,
            command: false,
        });
        let _ = bus.inputs.rx.try_recv();
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in bus RingChannel push/drain hot path, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
