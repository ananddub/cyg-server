//! Benchmarks for `engine-core`: components, hitbox shape math, input buffering, rate
//! limiting, rewind/lag-compensation, and the room RNG / fixed clock.
//!
//! SKIPPED (with reason):
//! - `FixedClock::pace`: sleeps via spin_sleep to the next tick — a real-time wait, not a
//!   measurable operation.
//! - `TickRunner::new/tick`: needs a bevy_ecs `World` + schedule fixture; ECS scheduling is
//!   measured through engine-wasm room benches instead.
//! - `Room` trait methods: guest-facing contract, no standalone impl to call here.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_core::{
    EntityId, FixedClock, Health, Hitbox, MessageRateLimits, PlayerInput, PlayerInputBuffer,
    RewindManager, RoomRng, SessionId, Shape, TransformSnapshot,
};
use glam::{Quat, Vec3};

fn bench_core(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_core");

    // 1. Deterministic room PRNG
    let mut rng = RoomRng::from_u64(42);
    g.bench_function("rng_next_u32", |b| {
        b.iter(|| black_box(rng.next_u32()));
    });
    g.bench_function("rng_next_f32", |b| {
        b.iter(|| black_box(rng.next_f32()));
    });
    g.bench_function("rng_next_range", |b| {
        b.iter(|| black_box(rng.next_range(0, 100)));
    });
    g.bench_function("rng_next_bool", |b| {
        b.iter(|| black_box(rng.next_bool(0.5)));
    });
    g.bench_function("rng_from_seed_str", |b| {
        b.iter(|| black_box(RoomRng::from_seed_str("bench-room-seed")));
    });
    g.bench_function("rng_from_u64", |b| {
        b.iter(|| black_box(RoomRng::from_u64(42)));
    });

    // 2. FixedClock tick step
    let mut clock = FixedClock::new(60);
    g.bench_function("fixed_clock_advance", |b| {
        b.iter(|| black_box(clock.advance()));
    });
    g.bench_function("fixed_clock_new", |b| {
        b.iter(|| black_box(FixedClock::new(60)));
    });

    // 3. Rate limiter check
    let mut rl = MessageRateLimits::new(60, 5);
    let sid: SessionId = "player_1".into();
    g.bench_function("rate_limiter_check", |b| {
        b.iter(|| black_box(rl.check(black_box(&sid))));
    });
    g.bench_function("rate_limiter_remove", |b| {
        b.iter(|| rl.remove(&sid));
    });
    g.bench_function("rate_limiter_retain_recent", |b| {
        let mut rlr = MessageRateLimits::new(60, 5);
        rlr.check(&sid);
        b.iter(|| black_box(rlr.retain_recent()));
    });
    g.bench_function("rate_limiter_new", |b| {
        b.iter(|| black_box(MessageRateLimits::new(60, 5)));
    });

    // 4. RewindManager (lag compensation)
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
    g.bench_function("rewind_record", |b| {
        let mut t = 30u64;
        b.iter(|| {
            t += 1;
            rewind.record(EntityId(2), TransformSnapshot::new(t, Vec3::ONE, Quat::IDENTITY));
        });
    });
    let sphere = Shape::Sphere { center: Vec3::ZERO, radius: 0.5 };
    let cuboid = Shape::Cuboid { center: Vec3::ZERO, half: Vec3::new(0.5, 1.0, 0.3) };
    rewind.add_hitbox(EntityId(1), Hitbox { part: 0, shape: sphere });
    rewind.add_hitbox(EntityId(1), Hitbox { part: 1, shape: cuboid });
    rewind.add_wall(cuboid, Vec3::new(0.0, 0.0, 5.0), Quat::IDENTITY);
    g.bench_function("rewind_add_hitbox", |b| {
        b.iter(|| rewind.add_hitbox(EntityId(3), Hitbox { part: 0, shape: sphere }));
    });
    g.bench_function("rewind_clear_hitboxes", |b| {
        b.iter(|| rewind.clear_hitboxes(EntityId(3)));
    });
    g.bench_function("rewind_add_wall", |b| {
        b.iter(|| rewind.add_wall(cuboid, Vec3::new(1.0, 0.0, 6.0), Quat::IDENTITY));
    });
    g.bench_function("rewind_clear_walls", |b| {
        b.iter(|| rewind.clear_walls());
    });
    g.bench_function("rewind_wall_distance_cuboid", |b| {
        b.iter(|| {
            black_box(rewind.wall_distance(
                Vec3::ZERO,
                Vec3::Z,
                black_box(100.0),
                black_box(0.0),
            ))
        });
    });
    g.bench_function("rewind_raycast_hitbox", |b| {
        b.iter(|| {
            black_box(rewind.raycast(
                15.0,
                Vec3::new(0.0, 0.0, -10.0),
                Vec3::Z,
                100.0,
                None,
            ))
        });
    });
    g.bench_function("rewind_sweep_ball", |b| {
        b.iter(|| {
            black_box(rewind.sweep(
                15.0,
                Vec3::new(0.0, 0.0, -10.0),
                Vec3::Z,
                100.0,
                0.1,
                None,
            ))
        });
    });
    g.bench_function("rewind_overlap_radius_2", |b| {
        b.iter(|| black_box(rewind.overlap(15.0, Vec3::ZERO, 2.0, None, false)));
    });
    g.bench_function("rewind_remove", |b| {
        b.iter(|| rewind.remove(EntityId(3)));
    });
    g.bench_function("rewind_clear", |b| {
        b.iter_batched(
            || {
                let mut r = RewindManager::new(64);
                for e in 0..8u32 {
                    r.record(
                        EntityId(e),
                        TransformSnapshot::new(0, Vec3::ONE, Quat::IDENTITY),
                    );
                }
                r
            },
            |mut r| black_box(r.clear()),
            BatchSize::SmallInput,
        );
    });

    // 5. TransformSnapshot + EntityHistory
    let snap = TransformSnapshot::new(1, Vec3::ONE, Quat::IDENTITY);
    let snap2 = TransformSnapshot::new(2, Vec3::new(2.0, 1.0, 0.0), Quat::IDENTITY);
    g.bench_function("transform_snapshot_new", |b| {
        b.iter(|| black_box(TransformSnapshot::new(1, Vec3::ONE, Quat::IDENTITY)));
    });
    g.bench_function("transform_snapshot_lerp", |b| {
        b.iter(|| black_box(snap.lerp(&snap2, black_box(0.5))));
    });
    g.bench_function("entity_history_push", |b| {
        let mut h = engine_core::EntityHistory::new(64);
        let mut t = 0u64;
        b.iter(|| {
            t += 1;
            h.push(TransformSnapshot::new(t, Vec3::ONE, Quat::IDENTITY));
        });
    });
    g.bench_function("entity_history_sample", |b| {
        let mut h = engine_core::EntityHistory::new(64);
        for t in 0..30u64 {
            h.push(TransformSnapshot::new(t, Vec3::ONE, Quat::IDENTITY));
        }
        b.iter(|| black_box(h.sample(black_box(15.5))));
    });
    g.bench_function("entity_history_present_at", |b| {
        let mut h = engine_core::EntityHistory::new(64);
        for t in 0..30u64 {
            h.push(TransformSnapshot::new(t, Vec3::ONE, Quat::IDENTITY));
        }
        b.iter(|| black_box(h.present_at(black_box(15.0))));
    });
    g.bench_function("entity_history_len_is_empty", |b| {
        let h = engine_core::EntityHistory::new(64);
        b.iter(|| {
            black_box(h.len());
            black_box(h.is_empty());
        });
    });
    g.bench_function("entity_history_new", |b| {
        b.iter(|| black_box(engine_core::EntityHistory::new(64)));
    });

    // 6. PlayerInputBuffer drain paths
    let mut ibuf = PlayerInputBuffer::new(64);
    let mut seq = 1u64;
    g.bench_function("input_buffer_push", |b| {
        b.iter(|| {
            ibuf.push(black_box(PlayerInput::new(seq, 100.0, &[0u8; 20])));
            seq += 1;
        });
    });
    for s in 1..32u64 {
        ibuf.push(PlayerInput::new(s, 100.0, &[0u8; 20]));
    }
    g.bench_function("input_buffer_consume", |b| {
        // Re-push before every consume so the pop path always has work.
        ibuf.push(PlayerInput::new(seq, 100.0, &[0u8; 20]));
        b.iter(|| {
            if ibuf.pending_count() == 0 {
                ibuf.push(PlayerInput::new(seq, 100.0, &[0u8; 20]));
                seq += 1;
            }
            black_box(ibuf.consume());
        });
    });
    g.bench_function("input_buffer_consume_batch_8", |b| {
        b.iter(|| {
            while ibuf.pending_count() < 8 {
                ibuf.push(PlayerInput::new(seq, 100.0, &[0u8; 20]));
                seq += 1;
            }
            black_box(ibuf.consume_batch(8));
        });
    });
    g.bench_function("input_buffer_consume_batch_into_8", |b| {
        let mut out = Vec::with_capacity(8);
        b.iter(|| {
            while ibuf.pending_count() < 8 {
                ibuf.push(PlayerInput::new(seq, 100.0, &[0u8; 20]));
                seq += 1;
            }
            ibuf.consume_batch_into(8, &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("input_buffer_peek", |b| {
        b.iter(|| black_box(ibuf.peek()));
    });
    g.bench_function("input_buffer_metadata", |b| {
        b.iter(|| {
            black_box(ibuf.last_consumed_seq());
            black_box(ibuf.consumed_count());
            black_box(ibuf.pending_count());
        });
    });
    g.bench_function("input_buffer_clear_31", |b| {
        b.iter_batched(
            || {
                let mut b = PlayerInputBuffer::new(64);
                for s in 0..31u64 {
                    b.push(PlayerInput::new(s, 100.0, &[0u8; 20]));
                }
                b
            },
            |mut b| black_box(b.clear()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("input_buffer_new", |b| {
        b.iter(|| black_box(PlayerInputBuffer::new(64)));
    });

    // 7. Health component
    let mut hp = Health::new(100.0);
    g.bench_function("health_new", |b| {
        b.iter(|| black_box(Health::new(100.0)));
    });
    g.bench_function("health_take_damage_10", |b| {
        // Heal back between iterations so damage always applies.
        hp.take_damage(10.0);
        b.iter(|| {
            let healed = hp.take_damage(-10.0);
            black_box(hp.take_damage(black_box(10.0)) || healed);
        });
    });
    g.bench_function("health_is_dead", |b| {
        b.iter(|| black_box(hp.is_dead()));
    });

    // 8. Shape math
    let capsule = Shape::Capsule { a: Vec3::ZERO, b: Vec3::Z * 1.5, radius: 0.3 };
    g.bench_function("shape_is_valid", |b| {
        b.iter(|| black_box(cuboid.is_valid()));
    });
    g.bench_function("shape_reach", |b| {
        b.iter(|| black_box(cuboid.reach()));
    });
    g.bench_function("shape_ray_sphere_hit", |b| {
        b.iter(|| black_box(sphere.ray(Vec3::new(0.0, 0.0, -5.0), Vec3::Z)));
    });
    g.bench_function("shape_ray_cuboid_hit", |b| {
        b.iter(|| black_box(cuboid.ray(Vec3::new(0.0, 0.0, -5.0), Vec3::Z)));
    });
    g.bench_function("shape_ray_capsule_hit", |b| {
        b.iter(|| black_box(capsule.ray(Vec3::new(0.0, 0.0, -5.0), Vec3::Z)));
    });
    g.bench_function("shape_sweep_cuboid_ball", |b| {
        b.iter(|| black_box(cuboid.sweep(Vec3::new(0.0, 0.0, -5.0), Vec3::Z, black_box(0.1))));
    });
    g.bench_function("shape_nearest_cuboid", |b| {
        b.iter(|| black_box(cuboid.nearest(Vec3::new(1.0, 1.0, 1.0))));
    });

    g.finish();
}

criterion_group!(benches, bench_core);
criterion_main!(benches);

