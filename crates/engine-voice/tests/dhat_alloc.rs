//! DHAT heap-allocation verification for `engine-voice` 3D proximity voice routing.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use bytes::Bytes;
use engine_voice::{RoutedVoicePacket, VoiceConfig, VoicePacket, VoiceRoom};
use glam::Vec3;

#[test]
fn dhat_zero_alloc_voice_routing() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let mut room = VoiceRoom::new(VoiceConfig::default());
    room.join("p1", Vec3::ZERO);
    room.join("p2", Vec3::new(5.0, 0.0, 0.0));
    room.join("p3", Vec3::new(8.0, 0.0, 0.0));

    let pkt = VoicePacket {
        sender: "p1".into(),
        seq: 1,
        opus_payload: Bytes::from_static(b"opus-frame-payload"),
    };
    let mut out: Vec<RoutedVoicePacket> = Vec::with_capacity(8);

    // Warmup routing buffer & spatial tree leaf state
    let _ = room.update_position("p2", Vec3::new(4.0, 0.0, 0.0));
    room.route_packet_into(&pkt, &mut out);

    // ─── Measure hot-path allocations ────────────────────────────────────────
    let before = dhat::HeapStats::get();

    for _ in 0..50 {
        room.route_packet_into(&pkt, &mut out);
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in voice routing hot path, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
