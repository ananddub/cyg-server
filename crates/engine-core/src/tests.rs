use super::*;

// ─── ADVERSARIAL: flood disconnect + strike reset must be deterministic ──────
#[test]
#[cfg_attr(miri, ignore = "governor/quanta uses cpuid inline asm")]
fn adversarial_rate_limiter_disconnects_flooder_and_remove_resets_strikes() {
    use crate::rate_limit::{MessageRateLimits, RateDecision};

    let mut rl = MessageRateLimits::new(1, 2);
    let session: crate::SessionId = "flooder".into();
    assert_eq!(rl.check(&session), RateDecision::Allow);
    assert_eq!(rl.check(&session), RateDecision::Drop);
    assert_eq!(rl.check(&session), RateDecision::Disconnect);
    assert_eq!(rl.check(&session), RateDecision::Disconnect);

    rl.remove(&session);
    assert_eq!(
        rl.check(&session),
        RateDecision::Drop,
        "BUG-21: remove() must clear the strike counter (first post-reset check is Drop, not Disconnect)"
    );
}
use bevy_ecs::prelude::*;
use glam::{Quat, Vec3};

#[test]
#[cfg_attr(miri, ignore = "FixedClock uses quanta cpuid inline asm")]
fn fixed_clock_advance_and_step_context() {
    let mut clock = FixedClock::new(128);
    let ctx1 = clock.advance();
    let ctx2 = clock.advance();

    assert_eq!(ctx1.tick, 1);
    assert_eq!(ctx2.tick, 2);
    assert!((ctx1.dt_ms - 7.8125).abs() < 0.01);
}

#[test]
fn ecs_components_and_tick_runner_cleanup() {
    let mut runner = TickRunner::new();

    #[derive(Resource, Default)]
    struct Counter(u32);
    runner.world.insert_resource(Counter::default());

    fn move_and_mark(
        mut counter: ResMut<Counter>,
        mut query: Query<(&mut Position3D, &Velocity)>,
    ) {
        counter.0 += 1;
        for (mut pos, vel) in &mut query {
            *pos = Position3D(pos.0 + vel.0);
        }
    }

    runner.add_system(move_and_mark);

    let e1 = runner
        .world
        .spawn((
            EntityId::from(1),
            Position3D::new(0.0, 0.0, 0.0),
            Velocity::new(1.0, 2.0, 3.0),
        ))
        .id();

    let e2 = runner
        .world
        .spawn((EntityId::from(2), PendingDespawn))
        .id();

    runner.tick();

    assert_eq!(runner.world.resource::<Counter>().0, 1);
    assert_eq!(
        runner.world.get::<Position3D>(e1).unwrap().0,
        Vec3::new(1.0, 2.0, 3.0)
    );
    assert!(runner.world.get_entity(e2).is_err(), "PendingDespawn entity must be despawned");

    let mut hp = Health::new(100.0);
    assert!(!hp.take_damage(40.0));
    assert_eq!(hp.current, 60.0);
    assert!(hp.take_damage(80.0));
    assert!(hp.is_dead());
}

#[test]
fn room_rng_is_deterministic() {
    let mut a = RoomRng::from_seed_str("arena-match-99");
    let mut b = RoomRng::from_seed_str("arena-match-99");

    for _ in 0..50 {
        assert_eq!(a.next_u32(), b.next_u32());
        assert_eq!(a.next_range(1, 100), b.next_range(1, 100));
    }
}

#[test]
fn player_input_buffer_orders_dedups_and_evicts() {
    let mut buf = PlayerInputBuffer::new(16);

    // Out-of-order arrival
    assert!(buf.push(PlayerInput::new(3, 30.0, [3])));
    assert!(buf.push(PlayerInput::new(1, 10.0, [1])));
    assert!(buf.push(PlayerInput::new(2, 20.0, [2])));
    // Duplicate rejected
    assert!(!buf.push(PlayerInput::new(2, 20.0, [2])));

    assert_eq!(buf.consume().unwrap().seq, 1);
    assert_eq!(buf.consume().unwrap().seq, 2);
    // Late stale packet <= last_consumed_seq rejected
    assert!(!buf.push(PlayerInput::new(1, 10.0, [1])));
    assert_eq!(buf.consume().unwrap().seq, 3);
}

#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
fn governor_rate_limiter_drops_and_disconnects() {
    let mut rl = MessageRateLimits::new(2, 3);
    let session: SessionId = "player_1".into();

    assert_eq!(rl.check(&session), RateDecision::Allow);
    assert_eq!(rl.check(&session), RateDecision::Allow);
    // Burst exhausted -> Drop (strike 1, 2) then Disconnect (strike 3)
    assert_eq!(rl.check(&session), RateDecision::Drop);
    assert_eq!(rl.check(&session), RateDecision::Drop);
    assert_eq!(rl.check(&session), RateDecision::Disconnect);
}

#[test]
fn rewind_manager_interpolates_simd_transforms() {
    let mut rewind = RewindManager::new(16);
    let eid = EntityId::from(42);

    rewind.record(
        eid,
        TransformSnapshot::new(10, Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
    );
    rewind.record(
        eid,
        TransformSnapshot::new(12, Vec3::new(10.0, 0.0, 0.0), Quat::IDENTITY),
    );

    let mid = rewind.sample(eid, 11.0).expect("midpoint snapshot");
    assert!((mid.pos.x - 5.0).abs() < 1e-4);

    // Clamps to earliest/latest
    assert_eq!(rewind.sample(eid, 1.0).unwrap().tick, 10);
    assert_eq!(rewind.sample(eid, 99.0).unwrap().tick, 12);
}

#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
fn fixed_clock_pace_uses_quanta_and_spin_sleep() {
    let mut clock = FixedClock::new(100); // 10ms per tick
    let start = quanta::Instant::now();

    for _ in 0..3 {
        let _ = clock.advance();
        clock.pace();
    }

    let elapsed = start.elapsed();
    assert!(
        elapsed >= std::time::Duration::from_millis(25),
        "Expected >= 25ms for 3 ticks at 100Hz, got {elapsed:?}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(100),
        "Pace took too long: {elapsed:?}"
    );
}

#[test]
fn ringbuffer_evicts_oldest_on_overflow() {
    let mut rewind = RewindManager::new(4);
    let eid = EntityId::from(7);

    for tick in 1..=10u64 {
        rewind.record(
            eid,
            TransformSnapshot::new(tick, Vec3::new(tick as f32 * 10.0, 0.0, 0.0), Quat::IDENTITY),
        );
    }

    // Capacity 4 retains ticks [7, 8, 9, 10]
    let earliest = rewind.sample(eid, 1.0).unwrap();
    assert_eq!(earliest.tick, 7);
    assert!((earliest.pos.x - 70.0).abs() < 1e-4);

    let interp = rewind.sample(eid, 8.5).unwrap();
    assert!((interp.pos.x - 85.0).abs() < 1e-4);
}

#[test]
fn prod_room_rng_different_seeds_diverge() {
    let mut a = RoomRng::from_u64(111);
    let mut b = RoomRng::from_u64(222);
    assert_ne!(a.next_u32(), b.next_u32());
}

// ─── Components ──────────────────────────────────────────────────────────────
#[test]
fn health_clamps_and_reports_death() {
    let mut hp = Health::new(50.0);
    assert!(!hp.is_dead());
    assert!(!hp.take_damage(0.0));
    // Negative damage heals but never exceeds max.
    assert!(!hp.take_damage(-100.0));
    assert_eq!(hp.current, 50.0);
    // Overkill clamps to zero.
    assert!(hp.take_damage(1e9));
    assert_eq!(hp.current, 0.0);
}

#[test]
fn position_and_velocity_add_and_convert() {
    let p = Position3D::new(1.0, 2.0, 3.0) + Position3D::new(1.0, 1.0, 1.0);
    assert_eq!(p.0, Vec3::new(2.0, 3.0, 4.0));
    let q = Position2D::new(1.0, 2.0) + Position2D::new(3.0, 4.0);
    assert_eq!(q.0, glam::Vec2::new(4.0, 6.0));
    assert_eq!(Velocity::default().0, Vec3::ZERO);
    let id: EntityId = 9u32.into();
    assert_eq!(u32::from(id), 9);
    assert_eq!(id.to_string(), "9");
}

// ─── Clock ───────────────────────────────────────────────────────────────────
#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
#[should_panic]
fn fixed_clock_zero_rate_panics() {
    let _ = FixedClock::new(0);
}

#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
fn fixed_clock_dt_matches_rate() {
    for rate in [1u32, 20, 30, 60, 128, 1000] {
        let mut c = FixedClock::new(rate);
        let ctx = c.advance();
        assert!((ctx.dt_ms - 1000.0 / rate as f64).abs() < 1e-6);
        assert!((ctx.dt as f64 - 1.0 / rate as f64).abs() < 1e-6);
        assert_eq!(c.advance().tick, 2);
    }
}

#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
fn fixed_clock_pace_recovers_when_behind() {
    let mut c = FixedClock::new(1000);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let t = quanta::Instant::now();
    c.pace(); // behind: must not sleep or burst
    assert!(t.elapsed() < std::time::Duration::from_millis(5));
}

#[test]
fn tick_runner_despawns_all_marked_each_tick() {
    let mut r = TickRunner::default();
    for i in 0..10 {
        r.world.spawn((EntityId(i), PendingDespawn));
    }
    let keep = r.world.spawn(EntityId(100)).id();
    r.tick();
    assert!(r.world.get_entity(keep).is_ok());
    assert_eq!(r.world.entities().len(), 1);
    r.tick(); // idempotent
    assert_eq!(r.world.entities().len(), 1);
}

// ─── RNG ─────────────────────────────────────────────────────────────────────
#[test]
fn rng_ranges_and_bools_respect_bounds() {
    let mut r = RoomRng::from_u64(1);
    for _ in 0..1000 {
        let v = r.next_range(-5, 5);
        assert!((-5..5).contains(&v));
        let f = r.next_f32();
        assert!((0.0..1.0).contains(&f));
    }
    assert_eq!(r.next_range(7, 7), 7);
    assert_eq!(r.next_range(9, 3), 9);
    assert!(!r.next_bool(-1.0));
    assert!(r.next_bool(2.0));
    assert!(!r.next_bool(f64::NEG_INFINITY));
}

#[test]
fn rng_clone_replays_identically() {
    let mut a = RoomRng::from_seed_str("x");
    a.next_u32();
    let mut b = a.clone();
    for _ in 0..32 {
        assert_eq!(a.next_u32(), b.next_u32());
    }
    let mut c = RoomRng::from_seed_str("y");
    assert_ne!(RoomRng::from_seed_str("x").next_u32(), c.next_u32());
}

// ─── Input buffer ────────────────────────────────────────────────────────────
#[test]
fn input_buffer_default_has_sane_backlog() {
    let mut b = PlayerInputBuffer::default();
    for s in 1..=100 {
        assert!(b.push(PlayerInput::new(s, 0.0, [])));
    }
    assert_eq!(b.pending_count(), 100);
}

#[test]
fn input_buffer_backlog_evicts_oldest_and_rejects_older_than_front() {
    let mut b = PlayerInputBuffer::new(16);
    for s in 10..26 {
        assert!(b.push(PlayerInput::new(s, 0.0, [])));
    }
    assert_eq!(b.pending_count(), 16);
    assert!(!b.push(PlayerInput::new(5, 0.0, [])), "older than front when full");
    assert!(b.push(PlayerInput::new(100, 0.0, [])));
    assert_eq!(b.pending_count(), 16);
    assert_eq!(b.peek().unwrap().seq, 11);
}

#[test]
fn input_buffer_batch_and_counters() {
    let mut b = PlayerInputBuffer::new(32);
    for s in [5u64, 3, 4, 1, 2] {
        b.push(PlayerInput::new(s, 0.0, [s as u8]));
    }
    let batch = b.consume_batch(3);
    assert_eq!(batch.iter().map(|i| i.seq).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(b.last_consumed_seq(), 3);
    assert_eq!(b.consumed_count(), 3);
    let mut out = vec![PlayerInput::new(99, 0.0, [])];
    b.consume_batch_into(10, &mut out);
    assert_eq!(out.len(), 2, "out is cleared first");
    assert!(b.consume().is_none());
    assert!(b.consume_batch(0).is_empty());
    b.push(PlayerInput::new(50, 0.0, []));
    b.clear();
    assert_eq!(b.pending_count(), 0);
    assert!(!b.push(PlayerInput::new(2, 0.0, [])), "history survives clear");
}

#[test]
fn player_input_large_payload_spills_but_roundtrips() {
    let data: Vec<u8> = (0..200).map(|i| i as u8).collect();
    let i = PlayerInput::new(1, 1.5, &data);
    assert_eq!(i.data.as_slice(), data.as_slice());
}

#[test]
fn input_buffer_property_sorted_unique_output() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|seqs| {
        let mut b = PlayerInputBuffer::new(16);
        for &s in seqs {
            b.push(PlayerInput::new(s as u64, 0.0, []));
        }
        assert!(b.pending_count() <= 16);
        let mut prev = None;
        while let Some(i) = b.consume() {
            if let Some(p) = prev {
                assert!(i.seq > p, "strictly increasing");
            }
            prev = Some(i.seq);
        }
    });
}

// ─── Rate limiter ────────────────────────────────────────────────────────────
#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
fn rate_limiter_zero_args_are_clamped() {
    let mut rl = MessageRateLimits::new(0, 0);
    let s: SessionId = "a".into();
    assert_eq!(rl.check(&s), RateDecision::Allow);
    assert_eq!(rl.check(&s), RateDecision::Disconnect);
}

#[test]
#[cfg_attr(miri, ignore = "quanta cpuid inline asm")]
fn rate_limiter_sessions_are_independent() {
    let mut rl = MessageRateLimits::new(1, 5);
    let (a, b): (SessionId, SessionId) = ("a".into(), "b".into());
    assert_eq!(rl.check(&a), RateDecision::Allow);
    assert_eq!(rl.check(&a), RateDecision::Drop);
    assert_eq!(rl.check(&b), RateDecision::Allow);
    rl.retain_recent();
}

// ─── Rewind ──────────────────────────────────────────────────────────────────
#[test]
#[cfg_attr(miri, ignore = "MAX_REWIND_ENTITIES loop too slow under Miri")]
fn rewind_rejects_non_finite_and_caps_entities() {
    let mut rm = RewindManager::new(8);
    let e = EntityId(1);
    rm.record(e, TransformSnapshot::new(1, Vec3::new(f32::NAN, 0.0, 0.0), Quat::IDENTITY));
    rm.record(e, TransformSnapshot::new(1, Vec3::ZERO, Quat::from_xyzw(f32::INFINITY, 0.0, 0.0, 1.0)));
    assert!(rm.sample(e, 1.0).is_none());
    for i in 0..(MAX_REWIND_ENTITIES as u32 + 10) {
        rm.record(EntityId(i), TransformSnapshot::new(1, Vec3::ZERO, Quat::IDENTITY));
    }
    assert!(rm.sample(EntityId(MAX_REWIND_ENTITIES as u32 + 5), 1.0).is_none());
    assert!(rm.sample(EntityId(0), 1.0).is_some());
    rm.remove(EntityId(0));
    assert!(rm.sample(EntityId(0), 1.0).is_none());
    rm.clear();
    assert!(rm.sample(EntityId(1), 1.0).is_none());
}

#[test]
fn entity_history_same_tick_replaces_and_len_bounded() {
    let mut h = EntityHistory::new(4);
    assert!(h.is_empty() && h.sample(1.0).is_none() && h.present_at(1.0).is_none());
    h.push(TransformSnapshot::new(5, Vec3::X, Quat::IDENTITY));
    h.push(TransformSnapshot::new(5, Vec3::Y, Quat::IDENTITY));
    assert_eq!(h.len(), 1);
    assert_eq!(h.sample(5.0).unwrap().pos, Vec3::Y);
    for t in 6..100 {
        h.push(TransformSnapshot::new(t, Vec3::ZERO, Quat::IDENTITY));
    }
    assert_eq!(h.len(), 4);
}

#[test]
fn snapshot_lerp_clamps_t() {
    let a = TransformSnapshot::new(1, Vec3::ZERO, Quat::IDENTITY);
    let b = TransformSnapshot::new(2, Vec3::splat(10.0), Quat::IDENTITY);
    assert_eq!(a.lerp(&b, -3.0).pos, Vec3::ZERO);
    assert_eq!(a.lerp(&b, 9.0).pos, Vec3::splat(10.0));
    assert_eq!(a.lerp(&b, 0.5).tick, 1);
}

#[test]
fn history_sample_is_within_bounds_property() {
    bolero::check!().with_type::<(Vec<u8>, f32)>().for_each(|(ticks, q)| {
        let mut h = EntityHistory::new(8);
        let mut sorted = ticks.clone();
        sorted.sort_unstable();
        for &t in &sorted {
            h.push(TransformSnapshot::new(t as u64, Vec3::splat(t as f32), Quat::IDENTITY));
        }
        if let Some(s) = h.sample(*q) {
            let lo = h.sample(f32::MIN).unwrap();
            let hi = h.sample(f32::MAX).unwrap();
            if q.is_finite() {
                assert!(s.pos.x >= lo.pos.x - 1e-3 && s.pos.x <= hi.pos.x + 1e-3);
            }
        }
    });
}

#[test]
fn raycast_hits_rewound_position_and_respects_ignore_and_walls() {
    let mut rm = RewindManager::new(32);
    let e = EntityId(1);
    rm.add_hitbox(e, Hitbox { part: 7, shape: Shape::Sphere { center: Vec3::ZERO, radius: 1.0 } });
    rm.record(e, TransformSnapshot::new(10, Vec3::new(0.0, 0.0, 10.0), Quat::IDENTITY));
    rm.record(e, TransformSnapshot::new(20, Vec3::new(50.0, 0.0, 10.0), Quat::IDENTITY));
    // At tick 10 the target is dead ahead on +Z.
    let hit = rm.raycast(10.0, Vec3::ZERO, Vec3::Z, 100.0, None).unwrap();
    assert_eq!((hit.entity, hit.part), (e, 7));
    assert!((hit.distance - 9.0).abs() < 1e-3);
    // At tick 20 it has moved away.
    assert!(rm.raycast(20.0, Vec3::ZERO, Vec3::Z, 100.0, None).is_none());
    assert!(rm.raycast(10.0, Vec3::ZERO, Vec3::Z, 100.0, Some(e)).is_none());
    assert!(rm.raycast(10.0, Vec3::ZERO, Vec3::Z, 5.0, None).is_none());
    assert!(rm.raycast(10.0, Vec3::ZERO, Vec3::ZERO, 100.0, None).is_none());
    // A wall in between blocks the ray.
    rm.add_wall(Shape::Cuboid { center: Vec3::new(0.0, 0.0, 5.0), half: Vec3::splat(1.0) }, Vec3::ZERO, Quat::IDENTITY);
    assert!(rm.raycast(10.0, Vec3::ZERO, Vec3::Z, 100.0, None).is_none());
    rm.clear_walls();
    assert!(rm.raycast(10.0, Vec3::ZERO, Vec3::Z, 100.0, None).is_some());
    rm.clear_hitboxes(e);
    assert!(rm.raycast(10.0, Vec3::ZERO, Vec3::Z, 100.0, None).is_none());
}

#[test]
fn hitbox_limits_and_invalid_shapes_ignored() {
    let mut rm = RewindManager::new(8);
    let e = EntityId(1);
    rm.record(e, TransformSnapshot::new(1, Vec3::ZERO, Quat::IDENTITY));
    rm.add_hitbox(e, Hitbox { part: 0, shape: Shape::Sphere { center: Vec3::ZERO, radius: -1.0 } });
    rm.add_hitbox(e, Hitbox { part: 0, shape: Shape::Sphere { center: Vec3::ZERO, radius: f32::NAN } });
    assert!(rm.overlap(1.0, Vec3::ZERO, 10.0, None, false).is_empty());
    for p in 0..(MAX_HITBOXES as i32 + 5) {
        rm.add_hitbox(e, Hitbox { part: p, shape: Shape::Sphere { center: Vec3::ZERO, radius: 1.0 } });
    }
    let o = rm.overlap(1.0, Vec3::new(0.5, 0.0, 0.0), 1.0, None, false);
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].distance, 0.0);
    for _ in 0..(MAX_WALLS + 5) {
        rm.add_wall(Shape::Sphere { center: Vec3::ZERO, radius: 1.0 }, Vec3::ZERO, Quat::IDENTITY);
    }
    rm.add_wall(Shape::Sphere { center: Vec3::ZERO, radius: 1.0 }, Vec3::splat(f32::NAN), Quat::IDENTITY);
}

#[test]
fn overlap_sorted_nearest_first_and_walls_shield() {
    let mut rm = RewindManager::new(8);
    for (id, x) in [(1u32, 6.0f32), (2, 3.0), (3, 20.0)] {
        let e = EntityId(id);
        rm.add_hitbox(e, Hitbox { part: 0, shape: Shape::Sphere { center: Vec3::ZERO, radius: 1.0 } });
        rm.record(e, TransformSnapshot::new(1, Vec3::new(x, 0.0, 0.0), Quat::IDENTITY));
    }
    let hits = rm.overlap(1.0, Vec3::ZERO, 10.0, None, false);
    assert_eq!(hits.iter().map(|h| h.entity.0).collect::<Vec<_>>(), [2, 1]);
    assert!((hits[0].distance - 2.0).abs() < 1e-4);
    assert_eq!(rm.overlap(1.0, Vec3::ZERO, 10.0, Some(EntityId(2)), false).len(), 1);
    rm.add_wall(Shape::Cuboid { center: Vec3::new(1.5, 0.0, 0.0), half: Vec3::new(0.2, 5.0, 5.0) }, Vec3::ZERO, Quat::IDENTITY);
    assert!(rm.overlap(1.0, Vec3::ZERO, 10.0, None, true).is_empty());
    assert_eq!(rm.overlap(1.0, Vec3::ZERO, 10.0, None, false).len(), 2);
    // Invalid queries.
    assert!(rm.overlap(1.0, Vec3::NAN, 10.0, None, false).is_empty());
    assert!(rm.overlap(1.0, Vec3::ZERO, -1.0, None, false).is_empty());
}

#[test]
fn sweep_ball_hits_earlier_than_ray() {
    let mut rm = RewindManager::new(8);
    let e = EntityId(1);
    rm.add_hitbox(e, Hitbox { part: 0, shape: Shape::Sphere { center: Vec3::ZERO, radius: 1.0 } });
    rm.record(e, TransformSnapshot::new(1, Vec3::new(0.0, 1.5, 10.0), Quat::IDENTITY));
    assert!(rm.raycast(1.0, Vec3::ZERO, Vec3::Z, 50.0, None).is_none());
    let hit = rm.sweep(1.0, Vec3::ZERO, Vec3::Z, 50.0, 1.0, None).unwrap();
    assert!(hit.distance < 10.0);
    assert!(rm.sweep(1.0, Vec3::ZERO, Vec3::Z, 50.0, f32::NAN, None).is_none());
    assert!(rm.sweep(1.0, Vec3::ZERO, Vec3::Z, f32::NAN, 0.0, None).is_none());
}

#[test]
fn raycast_fuzz_with_walls_and_boxes_never_panics() {
    let mut rm = RewindManager::new(8);
    let e = EntityId(1);
    rm.add_hitbox(e, Hitbox { part: 0, shape: Shape::Capsule { a: Vec3::ZERO, b: Vec3::Y, radius: 0.5 } });
    rm.add_hitbox(e, Hitbox { part: 1, shape: Shape::Cuboid { center: Vec3::X, half: Vec3::splat(0.5) } });
    rm.record(e, TransformSnapshot::new(1, Vec3::ZERO, Quat::from_rotation_y(0.7)));
    rm.add_wall(Shape::Cuboid { center: Vec3::ZERO, half: Vec3::ONE }, Vec3::new(0.0, 0.0, 30.0), Quat::from_rotation_x(0.3));
    bolero::check!().with_type::<([f32; 3], [f32; 3], f32, f32)>().for_each(|&(o, d, m, b)| {
        let (o, d) = (Vec3::from_array(o), Vec3::from_array(d));
        if let Some(h) = rm.sweep(1.0, o, d, m, b, None) {
            assert!(h.distance.is_finite() && h.distance >= 0.0);
        }
        let _ = rm.wall_distance(o, d, m, b);
    });
}
