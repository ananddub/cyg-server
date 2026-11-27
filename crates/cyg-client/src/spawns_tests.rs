use crate::core::{ClientEvent, ClientState, OP_REMOVE, TAG_STATE};
use crate::spawns::{MAX_PENDING_SPAWNS, MIN_SPAWN_TTL_MS, SpawnStore};

#[test]
fn spawn_fifo_correlates_in_order_and_preserves_local_id() {
    let mut store = SpawnStore::new();
    let id1 = store.spawn(1, 0, 100.0, Some(50.0), [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
    let id2 = store.spawn(1, 0, 110.0, Some(50.0), [1.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
    assert_ne!(id1, id2);
    assert_eq!(store.pending_count(), 2);

    // Server entity 42 arrives -> binds oldest matching spawn (id1).
    let matched = store.confirm_fifo(Some(1), 42, Some(120.0));
    assert_eq!(matched, Some(id1));
    assert_eq!(store.pending_count(), 1);

    let entry = store.get(id1).unwrap();
    assert!(entry.is_confirmed());
    assert_eq!(entry.server_entity_id, Some(42));
    assert!((entry.input_lead_ms - 20.0).abs() < 1e-4);

    // Idempotent re-confirm for same server_entity_id returns id1 without consuming id2.
    assert_eq!(store.confirm_fifo(Some(1), 42, None), Some(id1));
    assert_eq!(store.pending_count(), 1);
}

#[test]
fn spawn_token_correlates_out_of_order() {
    let mut store = SpawnStore::new();
    let id1 = store.spawn(1, 101, 100.0, None, [0.0; 3], [0.0; 3]);
    let id2 = store.spawn(1, 102, 110.0, None, [0.0; 3], [0.0; 3]);

    // Server rejects token 101 and confirms token 102 first.
    let matched = store.confirm_by_token(102, 99, None);
    assert_eq!(matched, Some(id2));
    assert!(!store.get(id1).unwrap().is_confirmed());
    assert!(store.get(id2).unwrap().is_confirmed());
}

#[test]
fn spawn_ttl_expires_mispredicted_spawns_and_advances_kinematics() {
    let mut store = SpawnStore::new();
    // RTT 100ms -> TTL = max(2*100 + 100, 250) = 300ms
    let id1 = store.spawn(0, 1, 1000.0, Some(100.0), [0.0, 0.0, 0.0], [20.0, 0.0, 0.0]);
    assert_eq!(store.get(id1).unwrap().ttl_ms, 300.0);

    let mut rejected = Vec::new();
    store.tick(1100.0, 0.1, &mut rejected);
    assert!(rejected.is_empty());
    assert!((store.get(id1).unwrap().pos.x - 2.0).abs() < 1e-5);

    // Past TTL (1000 + 300 = 1300) -> pruned and reported as rejected.
    store.tick(1300.0, 0.1, &mut rejected);
    assert_eq!(rejected, vec![id1]);
    assert!(store.is_empty());
}

#[test]
fn spawn_store_respects_max_capacity() {
    let mut store = SpawnStore::new();
    for i in 0..(MAX_PENDING_SPAWNS + 5) {
        store.spawn(0, i as u64, 0.0, None, [0.0; 3], [0.0; 3]);
    }
    assert_eq!(store.len(), MAX_PENDING_SPAWNS);
    assert_eq!(MIN_SPAWN_TTL_MS, 250.0);
}

#[test]
fn client_state_emits_confirm_reject_and_server_remove_events() {
    let mut client = ClientState::new();
    let local_a = client.spawn_predict(1, 10, [0.0; 3], [5.0, 0.0, 0.0]);
    let local_b = client.spawn_predict(1, 11, [0.0; 3], [5.0, 0.0, 0.0]);

    assert_eq!(client.confirm_spawn_token(10, 500, None), Some(local_a));
    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::SpawnConfirmed {
            local_id: local_a,
            server_entity_id: 500
        })
    );

    // Expire unconfirmed local_b after 300ms.
    client.tick_spawns(300.0, 0.05);
    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::SpawnRejected { local_id: local_b })
    );

    // Simulate server OP_REMOVE for entity 500.
    let mut pkt = [0u8; 6];
    pkt[0] = TAG_STATE;
    pkt[1] = OP_REMOVE;
    pkt[2..6].copy_from_slice(&500i32.to_le_bytes());
    client.feed_packet(&pkt);

    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::SpawnRemoved {
            local_id: local_a,
            server_entity_id: 500
        })
    );
    assert!(client.spawn_entry(local_a).is_none());
}

#[test]
fn spawn_edge_cases_kind_mismatch_negative_dt_nan_rtt_and_clear() {
    let mut store = SpawnStore::new();
    // NaN / negative RTT clamps to MIN_SPAWN_TTL_MS
    let id1 = store.spawn(2, 1, 100.0, Some(f64::NAN), [1.0, 2.0, 3.0], [5.0, 0.0, 0.0]);
    assert_eq!(store.get(id1).unwrap().ttl_ms, MIN_SPAWN_TTL_MS);

    // Negative dt must not move entity backwards
    let mut rejected = Vec::new();
    store.tick(150.0, -1.0, &mut rejected);
    assert_eq!(store.get(id1).unwrap().pos.to_array(), [1.0, 2.0, 3.0]);

    // Kind mismatch in confirm_fifo must return None without consuming id1
    assert_eq!(store.confirm_fifo(Some(99), 777, None), None);
    assert_eq!(store.pending_count(), 1);

    // Confirm and verify clear resets both entries and server index
    assert_eq!(store.confirm_fifo(Some(2), 777, None), Some(id1));
    assert!(store.get_by_server(777).is_some());
    store.clear();
    assert!(store.is_empty());
    assert!(store.get_by_server(777).is_none());
}

#[test]
fn ffi_spawn_c_abi_roundtrip_and_null_safety() {
    use crate::ffi::{
        EVENT_SPAWN_CONFIRMED, EVENT_SPAWN_REJECTED, cyg_client_free, cyg_client_new,
        cyg_client_pop_event, cyg_client_spawn_confirm_token, cyg_client_spawn_count,
        cyg_client_spawn_pos, cyg_client_spawn_predict, cyg_client_spawn_server_id,
        cyg_client_spawn_tick,
    };
    use std::ptr;

    unsafe {
        // Null safety checks
        assert_eq!(
            cyg_client_spawn_predict(ptr::null_mut(), 0, 1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
            0
        );
        assert_eq!(cyg_client_spawn_count(ptr::null()), 0);
        assert_eq!(cyg_client_spawn_server_id(ptr::null(), 1), -1);
        assert_eq!(cyg_client_spawn_pos(ptr::null(), 1, ptr::null_mut()), 0);

        let ptr = cyg_client_new();
        let id1 = cyg_client_spawn_predict(ptr, 1, 42, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0);
        let id2 = cyg_client_spawn_predict(ptr, 1, 43, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        assert_ne!(id1, 0);
        assert_eq!(cyg_client_spawn_count(ptr), 2);
        assert_eq!(cyg_client_spawn_server_id(ptr, id1), -1);

        cyg_client_spawn_tick(ptr, 50.0, 0.5);
        let mut xyz = [0.0f32; 3];
        assert_eq!(cyg_client_spawn_pos(ptr, id1, xyz.as_mut_ptr()), 1);
        assert!((xyz[0] - 5.0).abs() < 1e-5);

        assert_eq!(cyg_client_spawn_confirm_token(ptr, 42, 888, -1.0), id1);
        assert_eq!(cyg_client_spawn_server_id(ptr, id1), 888);

        let mut a = 0u32;
        let mut b = 0u32;
        let ev = cyg_client_pop_event(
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
        assert_eq!(ev, EVENT_SPAWN_CONFIRMED);
        assert_eq!(a, id1);
        assert_eq!(b, 888);

        // Expire id2
        cyg_client_spawn_tick(ptr, 300.0, 0.1);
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
        assert_eq!(ev2, EVENT_SPAWN_REJECTED);
        assert_eq!(a, id2);
        assert_eq!(cyg_client_spawn_count(ptr), 1);

        cyg_client_free(ptr);
    }
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_spawn_store_invariants(
            ops in prop::collection::vec((0u8..5, 0u16..4, 1u64..20, 1i32..50, 0.0f64..1000.0), 1..60)
        ) {
            let mut store = SpawnStore::new();
            let mut rejected = Vec::new();
            for (op, kind, token, sid, now) in ops {
                match op {
                    0 | 1 => {
                        store.spawn(kind, token, now, Some(40.0), [0.0; 3], [1.0, 2.0, 3.0]);
                    }
                    2 => {
                        store.confirm_fifo(Some(kind), sid, Some(now));
                    }
                    3 => {
                        store.confirm_by_token(token, sid, None);
                    }
                    _ => {
                        store.tick(now, 0.016, &mut rejected);
                    }
                }
                prop_assert!(store.len() <= MAX_PENDING_SPAWNS);
                prop_assert!(store.pending_count() <= store.len());
            }
        }
    }
}
