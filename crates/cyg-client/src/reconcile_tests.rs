//! Unreliable state against reliable acknowledgements: late, lost, reordered and
//! overtaken frames must never move the prediction off the server's answer.

use smol_str::SmolStr;

use crate::core::{
    ClientState, OP_MAP_SET, OP_REMOVE, OP_TIME, OP_UPSERT, TAG_COMMAND_ACK, TAG_SCHEMA, TAG_STATE,
};
use crate::interpolation::FieldRule;

const ENTITY: i32 = 3;

fn step(values: &mut [f32], command: &[u8]) {
    values[0] += f32::from(command[0]);
}

fn stamp(p: &mut Vec<u8>, tick: u32) {
    p.push(OP_TIME);
    p.extend_from_slice(&(tick as i32).to_le_bytes());
    p.extend_from_slice(&tick.wrapping_mul(16).to_le_bytes());
}

/// The state of `tick`: the entity at `x`.
fn frame(c: &mut ClientState, tick: u32, x: f32) {
    let mut p = vec![TAG_STATE, OP_UPSERT];
    p.extend_from_slice(&ENTITY.to_le_bytes());
    p.extend_from_slice(&[0, 2]);
    p.extend_from_slice(&x.to_le_bytes());
    stamp(&mut p, tick);
    c.feed_packet(&p);
}

fn ack(c: &mut ClientState, number: u32, tick: u32) {
    let mut p = vec![TAG_COMMAND_ACK];
    p.extend_from_slice(&number.to_le_bytes());
    p.extend_from_slice(&tick.to_le_bytes());
    c.feed_packet(&p);
}

fn client() -> ClientState {
    let mut c = ClientState::new();
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x");
    c.feed_packet(&schema);
    // The server's clock is known from its first stamped frame.
    frame(&mut c, 0, 0.0);
    c.predict(ENTITY, vec![(SmolStr::new("x"), FieldRule::default())]);
    c
}

fn x(c: &mut ClientState) -> f32 {
    let mut out = Vec::new();
    c.predicted_view(0.0, 1e-9, step, &mut out);
    c.predicted().unwrap()[0]
}

fn server_x(c: &ClientState) -> Option<f32> {
    c.prediction_server().map(|(v, _)| v[0])
}

/// Command `n` moves one; the server shows it at tick `n`.
fn issue(c: &mut ClientState, count: u32) {
    for _ in 0..count {
        c.predicted_command(&[1], step).unwrap();
    }
}

#[test]
fn an_older_frame_never_overwrites_a_newer_one() {
    let mut c = client();
    frame(&mut c, 5, 5.0);
    frame(&mut c, 4, 4.0);
    assert_eq!(c.get_f32(ENTITY, "x"), Some(5.0));
    frame(&mut c, 6, 6.0);
    assert_eq!(c.get_f32(ENTITY, "x"), Some(6.0));
}

#[test]
fn equal_ticks_and_a_wrapped_tick_are_in_order() {
    let mut c = client();
    frame(&mut c, u32::MAX - 1, 1.0);
    frame(&mut c, u32::MAX, 2.0);
    frame(&mut c, 1, 3.0); // after the wrap
    frame(&mut c, u32::MAX, 9.0); // late
    assert_eq!(c.get_f32(ENTITY, "x"), Some(3.0));
    frame(&mut c, 1, 4.0); // same tick again
    assert_eq!(c.get_f32(ENTITY, "x"), Some(4.0));
}

#[test]
fn an_ack_that_overtakes_its_state_waits_for_it() {
    let mut c = client();
    issue(&mut c, 3);
    // The reliable ack is faster than the unreliable state.
    ack(&mut c, 3, 3);
    assert_eq!(x(&mut c), 3.0);
    assert_eq!(c.pending_commands().len(), 3, "still to be replayed");
    frame(&mut c, 3, 3.0);
    assert_eq!(x(&mut c), 3.0);
    assert_eq!(c.pending_commands().len(), 0);
    assert_eq!(server_x(&c), Some(3.0));
}

#[test]
fn a_state_that_overtakes_its_ack_is_not_applied_twice() {
    let mut c = client();
    issue(&mut c, 3);
    for tick in 1..=3 {
        frame(&mut c, tick, tick as f32);
    }
    // The ack for tick 2 comes after the state of tick 3.
    ack(&mut c, 2, 2);
    assert_eq!(server_x(&c), Some(2.0), "the state of tick 2, not the newest");
    assert_eq!(x(&mut c), 3.0, "command 3 replayed once");
    ack(&mut c, 3, 3);
    assert_eq!(server_x(&c), Some(3.0));
    assert_eq!(x(&mut c), 3.0);
}

#[test]
fn a_lost_state_frame_keeps_the_commands_until_a_later_tick_answers() {
    let mut c = client();
    issue(&mut c, 3);
    frame(&mut c, 1, 1.0);
    // tick 2 never arrives
    ack(&mut c, 1, 1);
    ack(&mut c, 2, 2);
    assert_eq!(server_x(&c), Some(1.0));
    assert_eq!(x(&mut c), 3.0, "no step back: commands 2 and 3 replay on tick 1");
    assert_eq!(c.pending_commands().len(), 2);
    frame(&mut c, 3, 3.0);
    ack(&mut c, 3, 3);
    assert_eq!(server_x(&c), Some(3.0));
    assert_eq!(c.pending_commands().len(), 0);
    assert_eq!(x(&mut c), 3.0);
}

#[test]
fn acknowledged_commands_waiting_for_their_state_are_not_sent_again() {
    let mut c = client();
    issue(&mut c, 2);
    ack(&mut c, 2, 2);
    assert_eq!(c.pending_commands().len(), 2);
    assert!(c.resend_commands(1_000.0).is_none());
    assert!(c.resend_commands(5_000.0).is_none(), "nothing unacknowledged to repeat");
    // The next command repeats only itself.
    c.predicted_command(&[1], step).unwrap();
    assert_eq!(c.pending_commands().len(), 3);
}

#[test]
fn a_late_frame_of_an_older_tick_still_tells_that_tick_apart() {
    let mut c = client();
    issue(&mut c, 2);
    frame(&mut c, 2, 2.0);
    frame(&mut c, 1, 1.0); // overtaken: the state of tick 1 is still known from it
    assert_eq!(c.get_f32(ENTITY, "x"), Some(2.0), "the newer value stays");
    ack(&mut c, 1, 1);
    assert_eq!(server_x(&c), Some(1.0));
    assert_eq!(x(&mut c), 2.0);
    ack(&mut c, 2, 2);
    assert_eq!(server_x(&c), Some(2.0));
    assert_eq!(x(&mut c), 2.0);
}

#[test]
fn a_frame_of_a_removed_entity_cannot_bring_it_back() {
    let mut c = client();
    let mut p = vec![TAG_STATE, OP_REMOVE];
    p.extend_from_slice(&9i32.to_le_bytes());
    stamp(&mut p, 5);
    c.feed_packet(&p);
    let mut late = vec![TAG_STATE, OP_UPSERT];
    late.extend_from_slice(&9i32.to_le_bytes());
    late.extend_from_slice(&[0, 2]);
    late.extend_from_slice(&1.0f32.to_le_bytes());
    stamp(&mut late, 4);
    c.feed_packet(&late);
    assert_eq!(c.get_f32(9, "x"), None);
}

#[test]
fn ordering_reads_ahead_through_every_operation_kind() {
    let _c = client();
    let mut p = vec![TAG_STATE, OP_MAP_SET];
    p.extend_from_slice(&50i32.to_le_bytes());
    p.extend_from_slice(&3u16.to_le_bytes());
    p.extend_from_slice(b"key");
    crate::core::EntityValue::Str("hi".into()).write(&mut p);
    stamp(&mut p, 8);
    assert_eq!(ClientState::frame_tick(&p[1..]), Some(8));
    let mut unstamped = p.clone();
    unstamped.truncate(unstamped.len() - 9);
    assert_eq!(ClientState::frame_tick(&unstamped[1..]), None);
    assert_eq!(ClientState::frame_tick(&[OP_UPSERT, 1]), None, "truncated");
}

/// Commands at 60 Hz over a link with jitter, reordering and loss: each tick's
/// state and ack travel on their own, the state unreliably. The prediction must
/// equal what the server will show at every step.
#[test]
fn jittered_and_lossy_delivery_never_steps_the_prediction_back() {
    for seed in 1..=40u64 {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rand = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let loss_per_mille = [0u64, 10, 30, 100][(seed % 4) as usize];
        let mut c = client();
        // (arrives at, what)
        let mut wire: Vec<(u64, bool, u32)> = Vec::new();
        let mut max_error = 0.0f32;
        for tick in 1..=(if cfg!(miri) { 40u32 } else { 300 }) {
            issue(&mut c, 1);
            // The server answers this very command in the same tick.
            let jitter = |r: u64| 10 + r % 5;
            if rand() % 1000 >= loss_per_mille {
                wire.push((u64::from(tick) * 2 + jitter(rand()), false, tick));
            }
            wire.push((u64::from(tick) * 2 + jitter(rand()), true, tick));
            wire.sort_by_key(|w| w.0);
            while wire.first().is_some_and(|w| w.0 <= u64::from(tick) * 2) {
                let (_, is_ack, t) = wire.remove(0);
                if is_ack {
                    ack(&mut c, t, t);
                } else {
                    frame(&mut c, t, t as f32);
                }
            }
            max_error = max_error.max((x(&mut c) - tick as f32).abs());
        }
        assert_eq!(max_error, 0.0, "seed {seed}, loss {loss_per_mille}‰: prediction stepped off");
        assert_eq!(c.drift().peak, 0.0, "seed {seed}: a correction was needed");
    }
}

#[test]
fn a_tick_that_never_sends_state_is_answered_by_the_last_state_before_it() {
    // Standing still or against a wall changes nothing, so the server sends no frame.
    let mut c = client();
    c.set_time(0.0);
    issue(&mut c, 3);
    frame(&mut c, 1, 1.0);
    ack(&mut c, 1, 1);
    ack(&mut c, 3, 3); // ticks 2 and 3 carry nothing (blocked at x = 1)
    assert_eq!(c.pending_commands().len(), 2, "within the grace period they wait");
    c.set_time(50.0);
    assert_eq!(c.pending_commands().len(), 2);
    c.set_time(150.0);
    assert_eq!(c.pending_commands().len(), 0);
    assert_eq!(server_x(&c), Some(1.0));
    assert_eq!(x(&mut c), 1.0, "the server's answer wins");
}

#[test]
fn a_late_state_inside_the_grace_period_still_matches() {
    let mut c = client();
    c.set_time(0.0);
    issue(&mut c, 2);
    ack(&mut c, 2, 2);
    c.set_time(60.0);
    frame(&mut c, 2, 2.0);
    c.set_time(500.0);
    assert_eq!(server_x(&c), Some(2.0));
    assert_eq!(c.pending_commands().len(), 0);
}

/// A frame that sets only field `y` of the entity (its tick's other half), flagged reliable
/// like the fields that are not `#[sync(unreliable)]`.
fn frame_y(c: &mut ClientState, tick: u32, y: f32) {
    let mut p = vec![TAG_STATE, OP_UPSERT];
    p.extend_from_slice(&ENTITY.to_le_bytes());
    p.extend_from_slice(&[1, 2]);
    p.extend_from_slice(&y.to_le_bytes());
    stamp(&mut p, tick);
    let mut framed = vec![crate::core::OPCODE_DELTA, 1, 0, 0, 0, 0, 0, 0];
    framed.extend_from_slice(&p);
    c.feed_packet(&framed);
}

fn step2(values: &mut [f32], command: &[u8]) {
    values[0] += f32::from(command[0]);
    values[1] += 2.0 * f32::from(command[0]);
}

fn client2() -> ClientState {
    let mut c = ClientState::new();
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x,1:2:y");
    c.feed_packet(&schema);
    frame(&mut c, 0, 0.0);
    frame_y(&mut c, 0, 0.0);
    c.predict(
        ENTITY,
        vec![(SmolStr::new("x"), FieldRule::default()), (SmolStr::new("y"), FieldRule::default())],
    );
    c
}

fn view2(c: &mut ClientState) -> Vec<f32> {
    let mut out = Vec::new();
    c.predicted_view(0.0, 1e-9, step2, &mut out);
    c.predicted().unwrap().to_vec()
}

/// A tick's state arrives in several frames (reliable and not): the first one must not be
/// taken as the whole of it.
#[test]
fn a_tick_in_several_frames_is_taken_whole() {
    let mut c = client2();
    c.predicted_command(&[1], step2).unwrap();
    frame_y(&mut c, 1, 2.0); // the reliable half of tick 1, ahead of the position
    ack(&mut c, 1, 1);
    assert_eq!(server_x(&c), Some(0.0), "the position of tick 1 is still on its way");
    frame(&mut c, 1, 1.0);
    assert_eq!(c.pending_commands().len(), 0);
    assert_eq!(view2(&mut c), vec![1.0, 2.0]);
    // the position first, the rest after
    c.predicted_command(&[1], step2).unwrap();
    frame(&mut c, 2, 2.0);
    ack(&mut c, 2, 2);
    frame_y(&mut c, 2, 4.0);
    assert_eq!(view2(&mut c), vec![2.0, 4.0]);
    assert_eq!(c.drift().peak, 0.0);
}

/// Every tick's two halves travel on their own: the reliable one (y) in order and ahead of
/// the acknowledgement, the other (x) late or overtaken. The prediction is never moved off
/// the server's answer by a half that is not the whole tick.
#[test]
fn frames_split_over_channels_never_step_the_prediction_back() {
    let seeds = if cfg!(miri) { 2u64 } else { 60 };
    for seed in 1..=seeds {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rand = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let mut c = client2();
        // (arrives at, kind, tick): 0 = x (unreliable), 1 = y (reliable), 2 = ack (reliable, after y)
        let mut wire: Vec<(u64, u8, u32)> = Vec::new();
        let mut worst = 0.0f32;
        for tick in 1..=(if cfg!(miri) { 40u32 } else { 300 }) {
            c.predicted_command(&[1], step2).unwrap();
            let jitter = |r: u64| 10 + r % 3; // up to a tick of jitter
            wire.push((u64::from(tick) * 2 + jitter(rand()), 0, tick));
            let ordered = wire.iter().filter(|w| w.1 >= 1).map(|w| w.0).max().unwrap_or(0);
            let at = (u64::from(tick) * 2 + jitter(rand())).max(ordered);
            wire.push((at, 1, tick));
            wire.push((at, 2, tick));
            wire.sort_by_key(|w| w.0);
            while wire.first().is_some_and(|w| w.0 <= u64::from(tick) * 2) {
                let (_, kind, t) = wire.remove(0);
                match kind {
                    0 => frame(&mut c, t, t as f32),
                    1 => frame_y(&mut c, t, 2.0 * t as f32),
                    _ => ack(&mut c, t, t),
                }
            }
            let v = view2(&mut c);
            worst = worst.max((v[0] - tick as f32).abs()).max((v[1] - 2.0 * tick as f32).abs());
        }
        assert_eq!(worst, 0.0, "seed {seed}: prediction stepped off");
    }
}
