use crate::core::{ClientEvent, ClientState, TAG_JOINED, TAG_SYNC_END};
use crate::session::{
    Action, CLOSE_CONSENTED, CLOSE_KICKED, CLOSE_NORMAL, CLOSE_RECONNECT_FAILED, Heartbeat,
    JOIN_TIMEOUT_MS, MAX_QUEUED_SENDS, ReconnectPolicy, Session,
};

const LOST: u32 = 1006;

fn policy() -> ReconnectPolicy {
    ReconnectPolicy {
        enabled: true,
        max_retries: 3,
        min_delay_ms: 100,
        max_delay_ms: 250,
    }
}

fn drain(session: &mut Session) -> Vec<Action> {
    std::iter::from_fn(|| session.pop_action()).collect()
}

/// A resumable session with a confirmed seat.
fn joined(policy: ReconnectPolicy) -> Session {
    let mut session = Session::default();
    session.start(policy, true, 0);
    session.joined();
    assert_eq!(drain(&mut session), [Action::Joined]);
    session
}

#[test]
fn the_pause_doubles_up_to_the_limit() {
    let p = policy();
    assert_eq!(
        [p.delay_ms(0), p.delay_ms(1), p.delay_ms(2)],
        [100, 200, 250]
    );
    assert_eq!(p.delay_ms(u32::MAX), 250);
    let huge = ReconnectPolicy {
        min_delay_ms: u32::MAX,
        max_delay_ms: u32::MAX,
        ..p
    };
    assert_eq!(huge.delay_ms(40), u64::from(u32::MAX));
}

#[test]
fn an_unconfirmed_join_times_out() {
    let mut session = Session::default();
    session.start(policy(), true, 50);
    assert_eq!(session.deadline(), Some(50 + JOIN_TIMEOUT_MS));
    assert!(!session.tick(49 + JOIN_TIMEOUT_MS));
    assert_eq!(drain(&mut session), []);
    session.tick(50 + JOIN_TIMEOUT_MS);
    assert_eq!(
        drain(&mut session),
        [Action::Abandon, Action::AttemptFailed { code: 0 }]
    );
    assert_eq!(session.deadline(), None);
}

#[test]
fn a_close_before_the_confirmation_fails_the_join_without_retrying() {
    let mut session = Session::default();
    session.start(policy(), true, 0);
    session.closed(LOST, 1);
    assert_eq!(drain(&mut session), [Action::AttemptFailed { code: LOST }]);
    assert_eq!(session.deadline(), None);
}

#[test]
fn a_lost_connection_is_retried_with_growing_pauses_then_given_up() {
    let mut session = joined(policy());
    session.closed(LOST, 1000);
    assert_eq!(drain(&mut session), [Action::Dropped { code: LOST }]);

    let mut now = 1000;
    for pause in [100, 200, 250] {
        assert_eq!(session.deadline(), Some(now + pause));
        assert!(!session.tick(now + pause - 1));
        now += pause;
        assert!(session.tick(now));
        assert_eq!(drain(&mut session), [Action::Open]);
        session.closed(LOST, now);
        let after = drain(&mut session);
        assert_eq!(after[0], Action::AttemptFailed { code: LOST });
        if pause == 250 {
            assert_eq!(
                after[1..],
                [Action::Left {
                    code: CLOSE_RECONNECT_FAILED
                }]
            );
        } else {
            assert_eq!(after.len(), 1);
        }
    }
    assert_eq!(session.deadline(), None);
    assert!(!session.is_holding());
}

#[test]
fn an_attempt_that_times_out_is_abandoned_and_followed_by_another() {
    let mut session = joined(policy());
    session.closed(LOST, 0);
    session.tick(100);
    drain(&mut session);
    session.tick(100 + JOIN_TIMEOUT_MS);
    assert_eq!(
        drain(&mut session),
        [Action::Abandon, Action::AttemptFailed { code: 0 }]
    );
    assert_eq!(session.deadline(), Some(100 + JOIN_TIMEOUT_MS + 200));
}

#[test]
fn held_frames_are_sent_in_order_once_the_seat_is_back() {
    let mut session = joined(policy());
    assert!(!session.hold(b"direct"), "sent right away while joined");
    session.closed(LOST, 0);
    assert!(session.hold(b"a"));
    session.tick(100);
    assert!(session.hold(b"b"));
    drain(&mut session);
    session.joined();
    assert_eq!(
        drain(&mut session),
        [
            Action::Send(b"a".to_vec()),
            Action::Send(b"b".to_vec()),
            Action::Reconnected
        ]
    );
    assert!(!session.is_holding());
}

#[test]
fn held_frames_are_capped() {
    let mut session = joined(policy());
    session.closed(LOST, 0);
    for i in 0..MAX_QUEUED_SENDS + 10 {
        assert!(session.hold(&(i as u32).to_le_bytes()));
    }
    session.tick(100);
    drain(&mut session);
    session.joined();
    let sent = drain(&mut session);
    assert_eq!(sent.len(), MAX_QUEUED_SENDS + 1);
    assert_eq!(sent[0], Action::Send(0u32.to_le_bytes().to_vec()));
}

#[test]
fn a_success_resets_the_attempt_count() {
    let mut session = joined(policy());
    for round in 0..4 {
        let now = round * 100_000;
        session.closed(LOST, now);
        assert_eq!(session.deadline(), Some(now + 100));
        session.tick(now + 100);
        session.joined();
        drain(&mut session);
    }
}

#[test]
fn deliberate_closes_end_the_room() {
    for code in [CLOSE_NORMAL, CLOSE_CONSENTED, CLOSE_KICKED] {
        let mut session = joined(policy());
        session.closed(code, 0);
        assert_eq!(drain(&mut session), [Action::Left { code }]);
        assert_eq!(session.deadline(), None);
    }
}

#[test]
fn without_a_policy_or_an_address_a_lost_connection_ends_the_room() {
    let disabled = ReconnectPolicy {
        enabled: false,
        ..policy()
    };
    let mut session = joined(disabled);
    session.closed(LOST, 0);
    assert_eq!(drain(&mut session), [Action::Left { code: LOST }]);

    // Connected from outside, with nothing to reconnect to.
    let mut session = Session::default();
    session.joined();
    session.closed(LOST, 0);
    assert_eq!(
        drain(&mut session),
        [Action::Joined, Action::Left { code: LOST }]
    );
}

#[test]
fn zero_retries_gives_up_at_once() {
    let mut session = joined(ReconnectPolicy {
        max_retries: 0,
        ..policy()
    });
    session.closed(LOST, 0);
    assert_eq!(
        drain(&mut session),
        [
            Action::Dropped { code: LOST },
            Action::Left {
                code: CLOSE_RECONNECT_FAILED
            }
        ]
    );
}

#[test]
fn leaving_a_joined_room_is_reported_once_the_connection_closes() {
    let mut session = joined(policy());
    session.leave(true);
    assert_eq!(drain(&mut session), [Action::Close { consented: true }]);
    session.leave(true);
    session.closed(CLOSE_CONSENTED, 1);
    session.closed(CLOSE_CONSENTED, 2);
    assert_eq!(
        drain(&mut session),
        [Action::Left {
            code: CLOSE_CONSENTED
        }]
    );
    assert!(!session.reconnect(3));
}

#[test]
fn leaving_between_attempts_reports_at_once_and_stops() {
    let mut session = joined(policy());
    session.closed(LOST, 0);
    session.hold(b"never sent");
    session.leave(true);
    assert_eq!(
        drain(&mut session),
        [Action::Left {
            code: CLOSE_CONSENTED
        }]
    );
    assert_eq!(session.deadline(), None);
    assert!(!session.tick(1_000_000));
    assert_eq!(drain(&mut session), []);
}

#[test]
fn leaving_during_an_attempt_closes_it_and_reports_once() {
    let mut session = joined(policy());
    session.closed(LOST, 0);
    session.tick(100);
    session.leave(true);
    // The pending `Open` is withdrawn along with everything else.
    assert_eq!(
        drain(&mut session),
        [
            Action::Close { consented: true },
            Action::Left {
                code: CLOSE_CONSENTED
            }
        ]
    );
    session.closed(CLOSE_CONSENTED, 101);
    session.joined();
    assert_eq!(drain(&mut session), []);
}

#[test]
fn a_requested_attempt_is_made_at_once() {
    let mut session = joined(policy());
    assert!(session.reconnect(5));
    assert_eq!(drain(&mut session), [Action::Abandon, Action::Open]);
    // It is not automatic, so nothing follows a failure.
    session.closed(LOST, 6);
    assert_eq!(drain(&mut session), [Action::AttemptFailed { code: LOST }]);
    assert_eq!(session.deadline(), None);

    // During a pause it counts as the pending automatic attempt.
    let mut session = joined(policy());
    session.closed(LOST, 0);
    drain(&mut session);
    assert!(session.reconnect(10));
    assert_eq!(drain(&mut session), [Action::Open]);
    session.closed(LOST, 20);
    assert_eq!(session.deadline(), Some(20 + 200));
}

#[test]
fn the_client_confirms_the_seat_and_resynchronises_each_attempt() {
    let confirmation = [TAG_JOINED, 7, 0, 0, 0];
    let mut client = ClientState::new();
    client.track_changes();
    client.session.start(policy(), true, 0);
    client.feed_packet(&confirmation);
    assert_eq!(client.session.pop_action(), Some(Action::Joined));
    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::Joined { player_id: 7 })
    );

    // One entity, then a lost connection.
    client.feed_packet(&[1, 1, 5, 0, 0, 0, 0, 3, 1]);
    assert_eq!(client.entity_count(), 1);
    client.session.closed(LOST, 0);
    assert_eq!(client.entity_count(), 1, "visible until the next attempt");

    client.session_tick(100);
    assert_eq!(client.entity_count(), 0);
    assert!(client.take_changes().is_none(), "silent until resynced");
    client.feed_packet(&[TAG_SYNC_END]);
    client.feed_packet(&confirmation);
    assert!(client.take_changes().is_some());
}

#[test]
fn a_heartbeat_pings_while_seated_and_notices_silence() {
    let beat = Heartbeat {
        interval_ms: 100,
        timeout_ms: 350,
    };
    let mut session = Session::default();
    session.set_heartbeat(Some(beat));
    session.start(policy(), true, 1_000);
    session.joined();
    assert_eq!(drain(&mut session), [Action::Joined, Action::Ping]);

    for now in [1_000, 1_100, 1_200] {
        session.heard(now);
        session.tick(now);
        assert_eq!(drain(&mut session), [Action::Ping]);
        session.tick(now + 99);
        assert_eq!(drain(&mut session), []);
    }
    // Silence from here on: pings continue until the limit.
    session.tick(1_300);
    session.tick(1_549);
    assert_eq!(drain(&mut session), [Action::Ping, Action::Ping]);
    assert_eq!(session.deadline(), Some(1_550));
    session.tick(1_550);
    assert_eq!(
        drain(&mut session),
        [Action::Abandon, Action::Dropped { code: LOST }]
    );
    assert_eq!(session.deadline(), Some(1_650), "now waiting to retry");
}

#[test]
fn without_a_heartbeat_a_seated_session_never_times_out() {
    let mut session = joined(policy());
    assert_eq!(session.deadline(), None);
    session.tick(u64::MAX / 2);
    assert_eq!(drain(&mut session), []);
}

#[test]
fn auth_error_packet_emits_event_and_ffi_exposes_code_and_message() {
    use crate::ffi::{
        EVENT_AUTH_ERROR, cyg_client_feed_packet, cyg_client_free, cyg_client_new,
        cyg_client_pop_event,
    };

    let pkt = engine_webrtc_protocol::state::encode_auth_error(4003, "level too low");
    let mut client = ClientState::new();
    client.feed_packet(&pkt);
    assert_eq!(client.last_auth_error(), Some((4003, "level too low")));
    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::AuthError {
            code: 4003,
            message: "level too low".into(),
        })
    );
    client.feed_packet(&[TAG_JOINED, 1, 0, 0, 0]);
    assert_eq!(client.last_auth_error(), None);

    unsafe {
        let ptr = cyg_client_new();
        cyg_client_feed_packet(ptr, pkt.as_ptr(), pkt.len() as i32);
        let mut out_a = 0u32;
        let mut out_b = 0u32;
        let mut data_buf = [0u8; 64];
        let mut data_len = 0i32;
        let ev = cyg_client_pop_event(
            ptr,
            &mut out_a,
            &mut out_b,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            data_buf.as_mut_ptr(),
            data_buf.len() as i32,
            &mut data_len,
        );
        assert_eq!(ev, EVENT_AUTH_ERROR);
        assert_eq!(out_a as i32, 4003);
        assert_eq!(&data_buf[..data_len as usize], b"level too low");
        cyg_client_free(ptr);
    }
}
