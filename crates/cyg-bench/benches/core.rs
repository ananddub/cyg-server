use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_core::{
    EntityId, FixedClock, MessageRateLimits, PlayerInput, PlayerInputBuffer, RewindManager,
    RoomRng, SessionId, TransformSnapshot,
};
use glam::{Quat, Vec3};

fn bench_core(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_core");

    // 1. Deterministic room PRNG
    let mut rng = RoomRng::from_u64(42);
    g.bench_function("rng_next_u32", |b| {
        b.iter(|| black_box(rng.next_u32()));
    });

    // 2. FixedClock tick step
    let mut clock = FixedClock::new(60);
    g.bench_function("fixed_clock_advance", |b| {
        b.iter(|| black_box(clock.advance()));
    });

    // 3. Rate limiter check
    let mut rl = MessageRateLimits::new(60, 5);
    let sid: SessionId = "player_1".into();
    g.bench_function("rate_limiter_check", |b| {
        b.iter(|| black_box(rl.check(black_box(&sid))));
    });

    // 4. RewindManager (lag compensation record + sample)
    let mut rewind = RewindManager::new(64);
    for t in 0..30u64 {
        rewind.record(
            EntityId(1),
            TransformSnapshot::new(t, Vec3::new(t as f32, 0.0, 0.0), Quat::IDENTITY),
        );
    }
    g.bench_function("rewind_sample_interpolated", |b| {
        b.iter(|| black_box(rewind.sample(EntityId(1), black_box(15.5))));
    });

    // 5. PlayerInputBuffer push
    let mut ibuf = PlayerInputBuffer::new(64);
    let mut seq = 1u64;
    g.bench_function("input_buffer_push", |b| {
        b.iter(|| {
            ibuf.push(black_box(PlayerInput::new(seq, 100.0, &[0u8; 20])));
            seq += 1;
        });
    });

    g.finish();
}

criterion_group!(benches, bench_core);
criterion_main!(benches);
