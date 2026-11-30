//! In-band `OP_TIME` stamps surface as `ClientEvent::Timed`.

use crate::core::{ClientEvent, ClientState, OP_TIME, TAG_STATE, TAG_STATE_TIMED, TAG_COMMAND_ACK};

fn stamped(tick: i32, ms: u32) -> Vec<u8> {
    let mut p = vec![TAG_STATE, OP_TIME];
    p.extend_from_slice(&tick.to_le_bytes());
    p.extend_from_slice(&ms.to_le_bytes());
    p
}

fn drain(c: &mut ClientState) -> Vec<ClientEvent> {
    std::iter::from_fn(|| c.pop_event()).collect()
}

fn timed(events: &[ClientEvent]) -> Vec<(u32, u32, Vec<u8>)> {
    events
        .iter()
        .filter_map(|e| match e {
            ClientEvent::Timed { server_ms, input_seq, payload } => {
                Some((*server_ms, *input_seq, payload.clone()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn stamped_state_frame_emits_one_timed_event_before_state_updated() {
    let mut c = ClientState::new();
    c.feed_packet(&stamped(9, 1_234));
    let events = drain(&mut c);
    assert_eq!(timed(&events), vec![(1_234, 0, stamped(9, 1_234)[1..].to_vec())]);
    let timed_at = events.iter().position(|e| matches!(e, ClientEvent::Timed { .. })).unwrap();
    assert_eq!(events[timed_at + 1], ClientEvent::StateUpdated);
    assert_eq!(c.state_time().map(|t| t.0), Some(9));
}

#[test]
fn unstamped_frame_emits_no_timed_event() {
    let mut c = ClientState::new();
    c.feed_packet(&[TAG_STATE]);
    assert!(timed(&drain(&mut c)).is_empty());
}

#[test]
fn stamp_flag_does_not_leak_into_the_next_packet() {
    let mut c = ClientState::new();
    c.feed_packet(&stamped(1, 10));
    drain(&mut c);
    c.feed_packet(&[TAG_STATE]);
    assert!(timed(&drain(&mut c)).is_empty());
}

#[test]
fn envelope_timed_frames_fire_exactly_once() {
    let mut c = ClientState::new();
    let mut p = vec![TAG_STATE_TIMED];
    p.extend_from_slice(&500u32.to_le_bytes());
    p.extend_from_slice(&9u32.to_le_bytes());
    p.push(42);
    c.feed_packet(&p);
    assert_eq!(timed(&drain(&mut c)), vec![(500, 9, vec![42])]);
}

#[test]
fn input_seq_is_the_last_acknowledged_command() {
    let mut c = ClientState::new();
    let mut ack = vec![TAG_COMMAND_ACK];
    ack.extend_from_slice(&7u32.to_le_bytes());
    ack.extend_from_slice(&3u32.to_le_bytes());
    c.feed_packet(&ack);
    drain(&mut c);
    c.feed_packet(&stamped(4, 99));
    let t = timed(&drain(&mut c));
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].0, 99);
    assert_eq!(t[0].1, c.command_ack().map_or(0, |a| a.0));
}

#[test]
fn out_of_order_frames_keep_newest_state_time_but_each_emits() {
    let mut c = ClientState::new();
    c.feed_packet(&stamped(5, 5_000));
    c.feed_packet(&stamped(4, 4_990));
    let t = timed(&drain(&mut c));
    assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![5_000, 4_990]);
    assert_eq!(c.state_time(), Some((5, 5_000.0)));
}

#[test]
fn works_before_the_clock_is_known() {
    let mut c = ClientState::new();
    assert_eq!(c.server_time(0.0), None);
    c.feed_packet(&stamped(1, 77));
    assert_eq!(timed(&drain(&mut c)).len(), 1);
    assert_eq!(c.state_time(), Some((1, 77.0)));
}

#[test]
fn thirty_two_bit_wrap_unwraps_for_state_time() {
    let mut c = ClientState::new();
    c.feed_packet(&stamped(1, u32::MAX - 5));
    c.feed_packet(&stamped(2, 10));
    let t = timed(&drain(&mut c));
    assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![u32::MAX - 5, 10]);
    let (tick, ms) = c.state_time().unwrap();
    assert_eq!(tick, 2);
    assert!(ms > f64::from(u32::MAX - 5), "wrapped stamp unwraps forward, got {ms}");
}

#[test]
fn reconnect_reset_clears_state_time_and_reseeds() {
    let mut c = ClientState::new();
    c.feed_packet(&stamped(5, 5_000));
    c.begin_resync();
    assert_eq!(c.state_time(), None);
    drain(&mut c);
    c.feed_packet(&stamped(1, 100));
    assert_eq!(c.state_time(), Some((1, 100.0)));
}

#[test]
fn random_streams_never_panic_and_timed_count_matches_stamps() {
    bolero::check!().with_type::<Vec<(u32, u32, u8)>>().for_each(|frames| {
        let mut c = ClientState::new();
        let mut expected = 0usize;
        for (tick, ms, junk) in frames.iter().take(64) {
            let mut p = vec![TAG_STATE];
            // optional unknown-op tail: ends the packet, stamp before it still counts
            p.extend_from_slice(&stamped(*tick as i32, *ms)[1..]);
            if junk % 3 == 0 {
                p.push(0xFF);
            }
            c.feed_packet(&p);
            expected += 1;
        }
        let got = timed(&drain(&mut c)).len();
        assert_eq!(got, expected);
    });
}
