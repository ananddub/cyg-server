use super::*;

// ─── ADVERSARIAL: flood disconnect + strike reset must be deterministic ──────
#[test]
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
