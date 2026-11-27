use crate::core::{ClientState, OP_TIME, OP_UPSERT, TAG_PONG, TAG_SCHEMA, TAG_STATE};
use crate::interpolation::{Blend, FieldRule, Interpolator};

const PLAIN: FieldRule = FieldRule {
    blend: Blend::Linear,
    snap: 0.0,
};

fn feed(smooth: &mut Interpolator, rule: FieldRule, samples: &[(f64, f32)]) {
    for &(time, value) in samples {
        smooth.record(1, 0, rule, value);
        smooth.commit(time);
    }
}

/// Sixty updates a second, moving one unit each, from time 1000.
fn moving(count: u32) -> Vec<(f64, f32)> {
    (0..count)
        .map(|i| (1_000.0 + f64::from(i) * 10.0, i as f32))
        .collect()
}

fn at(smooth: &Interpolator, time: f64) -> f32 {
    smooth.sample(1, 0, time).expect("a value")
}

#[test]
fn values_between_updates_are_blended() {
    let mut smooth = Interpolator::default();
    assert_eq!(smooth.sample(1, 0, 0.0), None);
    feed(&mut smooth, PLAIN, &moving(10));
    assert_eq!(at(&smooth, 1_000.0), 0.0);
    assert_eq!(at(&smooth, 1_025.0), 2.5);
    assert_eq!(at(&smooth, 1_090.0), 9.0);
    assert_eq!(at(&smooth, 0.0), 0.0, "before the first value");
}

#[test]
fn angles_take_the_short_way_round() {
    let rule = FieldRule {
        blend: Blend::Angle { turn: 360.0 },
        snap: 0.0,
    };
    let mut smooth = Interpolator::default();
    feed(
        &mut smooth,
        rule,
        &[(0.0, 350.0), (10.0, 10.0), (20.0, 350.0)],
    );
    assert_eq!(at(&smooth, 5.0), 360.0);
    assert_eq!(at(&smooth, 7.5), 365.0);
    assert_eq!(at(&smooth, 15.0), 0.0);
}

#[test]
fn a_teleport_is_not_smoothed() {
    let rule = FieldRule {
        blend: Blend::Linear,
        snap: 50.0,
    };
    let mut smooth = Interpolator::default();
    feed(&mut smooth, rule, &[(0.0, 1.0), (10.0, 2.0), (20.0, 900.0)]);
    assert_eq!(at(&smooth, 15.0), 2.0);
    assert_eq!(at(&smooth, 20.0), 900.0);
    assert_eq!(at(&smooth, 60.0), 900.0, "no flying on after a jump");
}

#[test]
fn a_field_that_stood_still_does_not_crawl() {
    let mut smooth = Interpolator::default();
    feed(&mut smooth, PLAIN, &moving(3));
    // Nothing for two seconds, then it moves again.
    feed(&mut smooth, PLAIN, &[(3_020.0, 12.0)]);
    assert_eq!(at(&smooth, 2_000.0), 2.0);
    assert_eq!(at(&smooth, 3_000.0), 2.0);
    assert_eq!(at(&smooth, 3_015.0), 7.0);
}

#[test]
fn a_late_update_is_bridged_and_then_given_up() {
    let mut smooth = Interpolator::default();
    smooth.max_extrapolation_ms = 50.0;
    feed(&mut smooth, PLAIN, &moving(5));
    // Newest value: 4 at 1040, one unit per 10 ms.
    assert_eq!(at(&smooth, 1_060.0), 6.0);
    assert_eq!(at(&smooth, 1_090.0), 9.0, "the limit");
    assert_eq!(at(&smooth, 1_115.0), 6.5, "on the way back");
    assert_eq!(at(&smooth, 1_500.0), 4.0);
    smooth.max_extrapolation_ms = 0.0;
    assert_eq!(at(&smooth, 1_060.0), 4.0);
}

#[test]
fn a_field_left_out_of_newer_state_has_stopped() {
    let mut smooth = Interpolator::default();
    feed(&mut smooth, PLAIN, &moving(5));
    // Another field keeps arriving.
    for time in [1_050.0, 1_060.0, 1_070.0] {
        smooth.record(2, 0, PLAIN, 0.0);
        smooth.commit(time);
    }
    assert_eq!(at(&smooth, 1_065.0), 4.0);
}

#[test]
fn late_packets_do_not_rewrite_history() {
    let mut smooth = Interpolator::default();
    feed(&mut smooth, PLAIN, &[(0.0, 0.0), (20.0, 2.0), (10.0, 99.0)]);
    assert_eq!(at(&smooth, 10.0), 1.0);
    feed(&mut smooth, PLAIN, &[(20.0, 4.0)]);
    assert_eq!(at(&smooth, 10.0), 2.0, "same time replaces");
}

#[test]
fn the_render_time_trails_and_does_not_turn_back() {
    let mut smooth = Interpolator::default();
    smooth.delay_ms = 100.0;
    assert_eq!(smooth.render_time(1_000.0, 30.0), 870.0);
    // A better clock estimate moves it back a little: wait instead.
    assert_eq!(smooth.render_time(1_005.0, 60.0), 870.0);
    assert_eq!(smooth.render_time(1_040.0, 60.0), 880.0);
    assert_eq!(smooth.render_time(100.0, 60.0), -60.0, "another clock");
}

/// `[state][upsert entity 3 field 0 = value][time op]`
fn state_packet(value: f32, tick: i32, server_ms: u32) -> Vec<u8> {
    let mut packet = vec![TAG_STATE, OP_UPSERT, 3, 0, 0, 0, 0, 2];
    packet.extend_from_slice(&value.to_le_bytes());
    packet.push(OP_TIME);
    packet.extend_from_slice(&tick.to_le_bytes());
    packet.extend_from_slice(&server_ms.to_le_bytes());
    packet
}

#[test]
fn the_client_smooths_the_fields_it_was_asked_to() {
    let mut client = ClientState::new();
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x");
    client.feed_packet(&schema);
    client.feed_packet(&state_packet(10.0, 1, 1_000));
    // Asked late: what is already there counts.
    client.interpolate("x", PLAIN);
    client.feed_packet(&state_packet(20.0, 2, 1_016));
    assert_eq!(client.sample_f32(3, "x", 1_008.0), Some(15.0));
    assert_eq!(
        client.get_f32(3, "x"),
        Some(20.0),
        "the state itself is exact"
    );
    assert_eq!(client.sample_f32(3, "y", 1_008.0), None);
    assert_eq!(client.sample_f32(9, "x", 1_008.0), None);

    // A removed entity has no past.
    client.feed_packet(&[TAG_STATE, 2, 3, 0, 0, 0]);
    assert_eq!(client.sample_f32(3, "x", 1_008.0), None);
}

#[test]
fn the_clock_ping_tells_the_server_how_far_behind_the_client_draws() {
    let mut client = ClientState::new();
    let plain = client.clock_ping(0.0).unwrap();
    assert_eq!(plain.len(), 12, "nothing to tell");

    client.interpolate("x", PLAIN);
    client.set_interpolation(150.0, 50.0);
    // Told at once.
    let ping = client.clock_ping(1.0).expect("a ping is due");
    assert_eq!(ping[12..], 150u16.to_le_bytes());

    // Render time: server clock, less the one-way trip, less the delay.
    assert_eq!(client.render_time(40.0), None);
    let mut pong = vec![TAG_PONG];
    pong.extend_from_slice(&ping[8..12]);
    pong.extend_from_slice(&9_000u32.to_le_bytes());
    client.set_time(41.0);
    client.feed_packet(&pong);
    // 40 ms round trip: the server's clock reads 9020 now.
    assert_eq!(client.render_time(41.0), Some(9_020.0 - 20.0 - 150.0));
}

#[test]
fn a_field_updated_less_often_than_others_still_moves_evenly() {
    let mut smooth = Interpolator::default();
    // Field 0 every 200 ms, field 1 every 10 ms.
    for step in 0..200u32 {
        let time = f64::from(step) * 10.0;
        if step % 20 == 0 {
            smooth.record(1, 0, PLAIN, step as f32);
        }
        smooth.record(1, 1, PLAIN, 0.0);
        smooth.commit(time);
    }
    // Between two of its updates it travels, rather than waiting for the last
    // moment.
    assert_eq!(smooth.sample(1, 0, 1_500.0), Some(150.0));
    assert_eq!(smooth.sample(1, 0, 1_700.0), Some(170.0));
    // Past the newest one it carries on, though newer state has arrived.
    assert_eq!(smooth.sample(1, 0, 1_850.0), Some(185.0));
}

fn curved() -> Interpolator {
    let mut smooth = Interpolator::default();
    smooth.curved = true;
    smooth
}

#[test]
fn curves_follow_bends_more_closely_than_straight_lines() {
    // A thrown object: height over time.
    let height = |t: f64| (-((t - 100.0) / 20.0).powi(2) + 25.0) as f32;
    let samples: Vec<_> = (0..=10)
        .map(|i| f64::from(i) * 20.0)
        .map(|t| (t, height(t)))
        .collect();
    let mut straight = Interpolator::default();
    let mut smooth = curved();
    feed(&mut straight, PLAIN, &samples);
    feed(&mut smooth, PLAIN, &samples);
    let (mut line, mut curve) = (0.0f32, 0.0f32);
    for step in 30..170 {
        let time = f64::from(step);
        // Away from the top, where the curve is kept level.
        if (80.0..120.0).contains(&time) {
            continue;
        }
        line += (at(&straight, time) - height(time)).abs();
        curve += (at(&smooth, time) - height(time)).abs();
    }
    assert!(curve < line * 0.5, "curve {curve}, line {line}");
    for &(time, value) in &samples {
        assert_eq!(at(&smooth, time), value);
    }
}

#[test]
fn curves_never_leave_the_range_of_their_ends() {
    let mut seed = 7u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut time = 0.0;
    let samples: Vec<_> = (0..60)
        .map(|_| {
            time += f64::from(next() % 30 + 5);
            (time, (next() % 200) as f32 - 100.0)
        })
        .collect();
    let mut smooth = curved();
    feed(&mut smooth, PLAIN, &samples);
    for pair in samples.windows(2) {
        let ((from, a), (to, b)) = (pair[0], pair[1]);
        let mut time = from;
        while time < to {
            let value = at(&smooth, time);
            assert!(
                value >= a.min(b) - 1e-3 && value <= a.max(b) + 1e-3,
                "{value} between {a} and {b}"
            );
            time += 0.5;
        }
    }
}

#[test]
fn curved_angles_take_the_short_way_and_teleports_stay_jumps() {
    let rule = FieldRule {
        blend: Blend::Angle { turn: 360.0 },
        snap: 100.0,
    };
    let mut smooth = curved();
    feed(
        &mut smooth,
        rule,
        &[(0.0, 340.0), (10.0, 350.0), (20.0, 0.0), (30.0, 10.0)],
    );
    assert!((at(&smooth, 15.0) - 355.0).abs() < 1e-3);
    feed(&mut smooth, rule, &[(40.0, 200.0)]);
    assert_eq!(at(&smooth, 35.0), 10.0);
}
