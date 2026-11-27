use crate::core::{ClientEvent, ClientState, TAG_COMMAND_ACK};
use crate::predicted_events::{DEFAULT_GRACE_TICKS, MAX_PREDICTED_EVENTS, PredictedEventStore};

#[test]
fn sim_born_event_auto_rejects_after_grace_ticks_without_confirm() {
    let mut client = ClientState::new();
    let _ = client.command(b"fire1"); // seq 1
    assert!(client.predict_event(1, 99, true, 3));
    // Replay-safe deduplication: predicting same (channel, key) again returns false.
    assert!(!client.predict_event(1, 99, true, 3));
    assert!(client.has_predicted_event(1, 99));

    for i in 2..=4 {
        let _ = client.command(&[i as u8]);
    }

    // Ack seq 3 (< 1 + 3 = 4) must NOT reject yet.
    let mut pkt = [0u8; 9];
    pkt[0] = TAG_COMMAND_ACK;
    pkt[1..5].copy_from_slice(&3u32.to_le_bytes());
    pkt[5..9].copy_from_slice(&10u32.to_le_bytes());
    client.feed_packet(&pkt);
    assert!(client.has_predicted_event(1, 99));

    // Ack seq 4 (>= 1 + 3) must auto-reject!
    pkt[1..5].copy_from_slice(&4u32.to_le_bytes());
    pkt[5..9].copy_from_slice(&11u32.to_le_bytes());
    client.feed_packet(&pkt);
    assert!(!client.has_predicted_event(1, 99));

    let mut found_reject = false;
    while let Some(ev) = client.pop_event() {
        if ev == (ClientEvent::PredictedEventRejected { channel_id: 1, key: 99 }) {
            found_reject = true;
        }
    }
    assert!(found_reject);
}

#[test]
fn confirmed_event_does_not_reject_when_grace_ticks_pass() {
    let mut client = ClientState::new();
    let _ = client.command(b"score"); // seq 1
    assert!(client.predict_event(2, 7, true, 2));
    assert!(client.confirm_predicted_channel(2) == Some(7));
    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::PredictedEventConfirmed {
            channel_id: 2,
            key: 7
        })
    );

    for i in 2..=5 {
        let _ = client.command(&[i as u8]);
    }
    let mut pkt = [0u8; 9];
    pkt[0] = TAG_COMMAND_ACK;
    pkt[1..5].copy_from_slice(&5u32.to_le_bytes());
    pkt[5..9].copy_from_slice(&20u32.to_le_bytes());
    client.feed_packet(&pkt);

    while let Some(ev) = client.pop_event() {
        assert!(!matches!(ev, ClientEvent::PredictedEventRejected { .. }));
    }
}

#[test]
fn ui_born_event_expires_by_ttl_and_respects_capacity() {
    let mut store = PredictedEventStore::new();
    assert!(store.predict(1, 10, None, DEFAULT_GRACE_TICKS, 100.0, Some(80.0)));
    // TTL = max(80*2 + 100, 250) = 260ms
    let mut rejected = Vec::new();
    store.tick(359.0, &mut rejected);
    assert!(rejected.is_empty());
    store.tick(360.0, &mut rejected);
    assert_eq!(rejected, vec![(1, 10)]);

    for k in 0..(MAX_PREDICTED_EVENTS + 10) {
        store.predict(1, k as u64, None, 10, 0.0, None);
    }
    assert_eq!(store.len(), MAX_PREDICTED_EVENTS);
}

#[test]
fn ffi_predicted_event_c_abi_roundtrip() {
    use crate::ffi::{
        EVENT_PREDICTED_EVENT_CONFIRMED, EVENT_PREDICTED_EVENT_REJECTED,
        cyg_client_event_confirm, cyg_client_event_has, cyg_client_event_predict,
        cyg_client_event_reject, cyg_client_event_tick, cyg_client_free, cyg_client_new,
        cyg_client_pop_event,
    };
    use std::ptr;

    unsafe {
        assert_eq!(cyg_client_event_predict(ptr::null_mut(), 1, 1, 0, 0), 0);
        assert_eq!(cyg_client_event_has(ptr::null(), 1, 1), 0);

        let ptr = cyg_client_new();
        assert_eq!(cyg_client_event_predict(ptr, 5, 11, 0, 0), 1);
        assert_eq!(cyg_client_event_predict(ptr, 5, 11, 0, 0), 0); // dedup
        assert_eq!(cyg_client_event_has(ptr, 5, 11), 1);
        assert_eq!(cyg_client_event_confirm(ptr, 5, 11), 1);
        assert_eq!(cyg_client_event_has(ptr, 5, 11), 0);

        let mut a = 0u32;
        let mut b = 0u32;
        let ev1 = cyg_client_pop_event(
            ptr,
            &mut a,
            &mut b,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
        );
        assert_eq!(ev1, EVENT_PREDICTED_EVENT_CONFIRMED);
        assert_eq!((a, b), (5, 11));

        assert_eq!(cyg_client_event_predict(ptr, 5, 12, 0, 0), 1);
        assert_eq!(cyg_client_event_reject(ptr, 5, 12), 1);
        let ev2 = cyg_client_pop_event(
            ptr,
            &mut a,
            &mut b,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
        );
        assert_eq!(ev2, EVENT_PREDICTED_EVENT_REJECTED);
        assert_eq!((a, b), (5, 12));

        // TTL expiry via FFI tick
        assert_eq!(cyg_client_event_predict(ptr, 6, 99, 0, 0), 1);
        cyg_client_event_tick(ptr, 300.0);
        assert_eq!(cyg_client_event_has(ptr, 6, 99), 0);

        cyg_client_free(ptr);
    }
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_predicted_event_store_invariants(
            ops in prop::collection::vec((0u8..5, 1u32..5, 1u64..20, 1u32..30, 0.0f64..1000.0), 1..60)
        ) {
            let mut store = PredictedEventStore::new();
            let mut rejected = Vec::new();
            for (op, ch, key, seq, now) in ops {
                match op {
                    0 | 1 => {
                        store.predict(ch, key, Some(seq), DEFAULT_GRACE_TICKS, now, Some(50.0));
                    }
                    2 => {
                        store.confirm(ch, key);
                    }
                    3 => {
                        store.on_ack(seq, &mut rejected);
                    }
                    _ => {
                        store.tick(now, &mut rejected);
                    }
                }
                prop_assert!(store.len() <= MAX_PREDICTED_EVENTS);
            }
        }
    }
}
