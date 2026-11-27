use crate::clock::ServerClock;
use crate::core::{ClientEvent, ClientState, OP_TIME, TAG_PONG, TAG_STATE};

/// The server's clock is this far ahead of the local one.
const OFFSET: f64 = 5_000.0;

/// Answer the ping due at `now` after `out` ms there and `back` ms home.
fn exchange(clock: &mut ServerClock, now: f64, out: f64, back: f64) {
    let nonce = clock.ping_due(now).expect("a ping is due");
    let server = (now + out + OFFSET) as u32;
    clock.answered(nonce, server, now + out + back);
}

#[test]
fn nothing_is_known_before_the_first_answer() {
    let mut clock = ServerClock::default();
    assert_eq!(clock.server_time(100.0), None);
    assert_eq!(clock.round_trip_ms(), None);
}

#[test]
fn the_fastest_answer_wins_over_delayed_ones() {
    let mut clock = ServerClock::default();
    // Late on the way back, which skews the estimate by half the extra delay.
    exchange(&mut clock, 0.0, 40.0, 200.0);
    assert_eq!(clock.server_time(240.0), Some(240.0 + OFFSET - 80.0));
    exchange(&mut clock, 1_000.0, 40.0, 40.0);
    assert_eq!(clock.round_trip_ms(), Some(80.0));
    // A later slow answer does not disturb it.
    exchange(&mut clock, 2_000.0, 300.0, 40.0);
    assert_eq!(clock.round_trip_ms(), Some(80.0));
    // Long after, the correction has been steered in completely.
    for now in (3..40).map(|i| f64::from(i) * 1_000.0) {
        clock.server_time(now);
    }
    assert_eq!(clock.server_time(40_000.0), Some(40_000.0 + OFFSET));
}

#[test]
fn small_corrections_never_turn_the_clock_back() {
    let mut clock = ServerClock::default();
    // 100 ms too far ahead at first.
    exchange(&mut clock, 0.0, 220.0, 20.0);
    let mut last = clock.server_time(240.0).unwrap();
    exchange(&mut clock, 500.0, 20.0, 20.0);
    for step in 0..400 {
        let now = 540.0 + f64::from(step) * 10.0;
        let time = clock.server_time(now).unwrap();
        assert!(time > last, "went from {last} to {time}");
        assert!(time - last <= 10.5 || step == 0, "jumped to {time}");
        last = time;
    }
    assert!((last - (4_530.0 + OFFSET)).abs() < 0.001, "{last}");
}

#[test]
fn a_large_error_is_corrected_at_once() {
    let mut clock = ServerClock::default();
    exchange(&mut clock, 0.0, 700.0, 20.0);
    clock.server_time(720.0);
    exchange(&mut clock, 1_000.0, 20.0, 20.0);
    assert_eq!(clock.server_time(1_041.0), Some(1_041.0 + OFFSET));
}

#[test]
fn pings_start_in_a_burst_and_then_slow_down() {
    let mut clock = ServerClock::default();
    let mut sent = Vec::new();
    for step in 0..1_000 {
        let now = f64::from(step) * 10.0;
        if let Some(nonce) = clock.ping_due(now) {
            assert!(ServerClock::owns(nonce));
            sent.push(now);
            clock.answered(nonce, now as u32, now + 5.0);
        }
    }
    assert_eq!(sent[..7], [0.0, 100.0, 200.0, 300.0, 400.0, 500.0, 600.0]);
    assert_eq!(sent[7] - sent[6], 2_000.0);
}

#[test]
fn answers_nobody_asked_for_are_ignored() {
    let mut clock = ServerClock::default();
    let nonce = clock.ping_due(0.0).unwrap();
    clock.answered(nonce + 1, 9, 5.0);
    assert_eq!(clock.server_time(5.0), None);
    clock.reset();
    // The old ping's answer arrives after the reconnection.
    clock.answered(nonce, 9, 10.0);
    assert_eq!(clock.server_time(10.0), None);
    assert_ne!(clock.ping_due(10.0), Some(nonce));
    assert!(!ServerClock::owns(1));
    assert!(!ServerClock::owns(u32::MAX));
}

#[test]
fn server_time_continues_past_the_32_bit_limit() {
    let mut clock = ServerClock::default();
    let before = clock.unwrap_ms(u32::MAX - 9);
    let after = clock.unwrap_ms(10);
    assert_eq!(after - before, 20.0);
    // A packet from just before the wrap arrives late.
    assert_eq!(clock.unwrap_ms(u32::MAX), before + 9.0);
}

#[test]
fn the_client_takes_time_from_pongs_and_state() {
    let mut client = ClientState::new();
    client.set_time(0.0);
    let ping = client.clock_ping(0.0).expect("due at once");
    let nonce = &ping[8..12];
    assert!(client.clock_ping(1.0).is_none(), "not due again yet");

    let mut pong = vec![TAG_PONG];
    pong.extend_from_slice(nonce);
    pong.extend_from_slice(&7_000u32.to_le_bytes());
    client.set_time(40.0);
    client.feed_packet(&pong);
    assert_eq!(client.pop_event(), None, "the clock's own affair");
    assert_eq!(client.server_time(40.0), Some(7_020.0));

    // An application's ping is still reported.
    client.feed_packet(&[TAG_PONG, 5, 0, 0, 0, 1, 2, 3, 4]);
    assert_eq!(client.pop_event(), Some(ClientEvent::Pong { nonce: 5 }));

    // `[tag][time op][tick][server time]`
    assert_eq!(client.state_time(), None);
    let mut state = vec![TAG_STATE, OP_TIME];
    state.extend_from_slice(&42i32.to_le_bytes());
    state.extend_from_slice(&7_010u32.to_le_bytes());
    client.feed_packet(&state);
    assert_eq!(client.state_time(), Some((42, 7_010.0)));
    assert_eq!(client.entity_count(), 0);

    // An older packet arriving late does not move it back.
    state[2] = 41;
    state[6..].copy_from_slice(&7_000u32.to_le_bytes());
    client.feed_packet(&state);
    assert_eq!(client.state_time(), Some((42, 7_010.0)));

    client.begin_resync();
    assert_eq!(
        client.server_time(50.0),
        None,
        "a new connection starts over"
    );
    assert_eq!(client.state_time(), None);
}
