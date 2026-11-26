use bytes::Bytes;
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_voice::{VoiceConfig, VoicePacket, VoiceRoom};
use glam::Vec3;

fn bench_voice(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_voice");

    let mut vroom = VoiceRoom::new(VoiceConfig::default());
    for i in 0..100u32 {
        vroom.join(
            format!("p{i}"),
            Vec3::new((i % 10) as f32 * 3.0, 0.0, (i / 10) as f32 * 3.0),
        );
    }

    let vpkt = VoicePacket {
        sender: "p0".into(),
        seq: 1,
        opus_payload: Bytes::from_static(&[0xAA; 64]),
    };
    let mut vout = Vec::with_capacity(64);

    // 1. 3D proximity voice routing across 100 peers
    g.bench_function("route_100_peers", |b| {
        b.iter(|| vroom.route_packet_into(black_box(&vpkt), &mut vout));
    });

    // 2. Distance rolloff gain calculation
    g.bench_function("compute_gain", |b| {
        b.iter(|| black_box(vroom.compute_gain(black_box(225.0))));
    });

    // 3. Update peer 3D position (KD-tree upsert)
    g.bench_function("update_position", |b| {
        b.iter(|| vroom.update_position(black_box("p50"), black_box(Vec3::new(12.0, 0.0, 8.0))));
    });

    // 4. Join + leave peer
    g.bench_function("join_and_leave", |b| {
        b.iter(|| {
            vroom.join("temp_peer", Vec3::ZERO);
            black_box(vroom.leave("temp_peer"));
        });
    });

    g.finish();
}

criterion_group!(benches, bench_voice);
criterion_main!(benches);
