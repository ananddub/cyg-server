//! Edge-case and concurrency tests: room lifecycle, seat tickets, TTL/expiry, supervisor, telemetry.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use engine_config::LifecycleConfig;
use smol_str::SmolStr;

use crate::*;

fn lifecycle(idle_secs: u64, max_secs: u64) -> LifecycleConfig {
    let mut c = LifecycleConfig::default();
    c.reap_idle_secs = idle_secs;
    c.room_max_seconds = max_secs;
    c
}

#[test]
fn random_room_id_shape_and_validity() {
    let a = random_room_id("lobby").unwrap();
    let b = random_room_id("lobby").unwrap();
    assert!(a.starts_with("lobby."));
    assert_eq!(a.len(), "lobby.".len() + 8);
    assert!(is_valid_room_name(&a));
    assert_ne!(a, b);
    // Overlong kind is truncated so the id stays valid.
    let long = "k".repeat(MAX_ROOM_NAME_LEN * 2);
    let id = random_room_id(&long).unwrap();
    assert!(id.len() <= MAX_ROOM_NAME_LEN);
    assert!(is_valid_room_name(&id));
}

#[test]
fn room_name_validation_edges() {
    assert!(!is_valid_room_name(""));
    assert!(is_valid_room_name("a"));
    assert!(is_valid_room_name(&"a".repeat(MAX_ROOM_NAME_LEN)));
    assert!(!is_valid_room_name(&"a".repeat(MAX_ROOM_NAME_LEN + 1)));
    for bad in ["a b", "a/b", "é", "a\0", "a\n", "<x>"] {
        assert!(!is_valid_room_name(bad), "{bad:?}");
    }
    assert!(is_valid_room_name("A_b-c.d:e9"));
}

#[test]
fn zero_max_clients_and_max_rooms_are_clamped() {
    let reg = RoomRegistry::new(0);
    reg.create_room("a", "v", 0, false, 0).unwrap();
    assert_eq!(reg.get("a").unwrap().max_clients, 1);
    assert_eq!(reg.create_room("b", "v", 1, false, 0), Err(ManagerError::MaxRoomsReached(1)));
    reg.set_max_clients("a", 0);
    assert_eq!(reg.get("a").unwrap().max_clients, 1);
}

#[test]
fn remove_room_frees_slot_and_emits() {
    let reg = RoomRegistry::new(1);
    let log = Arc::new(Mutex::new(Vec::new()));
    let l = log.clone();
    reg.on_event(Arc::new(move |e| l.lock().unwrap().push(e)));
    reg.create_room("a", "v", 2, false, 0).unwrap();
    assert!(reg.remove_room("a"));
    assert!(!reg.remove_room("a"));
    assert_eq!(reg.room_count(), 0);
    reg.create_room("b", "v", 2, false, 0).unwrap();
    let log = log.lock().unwrap();
    assert_eq!(log[1], RoomEvent::Removed(SmolStr::from("a")));
}

#[test]
fn duplicate_create_does_not_leak_count() {
    let reg = RoomRegistry::new(2);
    reg.create_room("a", "v", 2, false, 0).unwrap();
    for _ in 0..10 {
        assert!(matches!(reg.create_room("a", "v", 2, false, 0), Err(ManagerError::RoomAlreadyExists(_))));
    }
    assert_eq!(reg.room_count(), 1);
    reg.create_room("b", "v", 2, false, 0).unwrap();
}

#[test]
fn ticket_ttl_is_floored_and_boundary_inclusive() {
    let reg = RoomRegistry::new(2);
    reg.create_room("a", "v", 4, false, 0).unwrap();
    // ttl below 1s is floored to 1000ms.
    let t = reg.reserve_seat_ticket("a", 100, 0).unwrap();
    assert_eq!(t.expires_ms, 1_100);
    // Exactly at expiry is still valid; one past is not.
    assert_eq!(reg.seat_room(&t.token, 1_100), Some(SmolStr::from("a")));
    assert_eq!(reg.seat_room(&t.token, 1_101), None);
    assert_eq!(reg.claim_seat_ticket(&t.token, 1_100).unwrap(), "a");
    // saturating add on huge now
    let t2 = reg.reserve_seat_ticket("a", u64::MAX, 5_000).unwrap();
    assert_eq!(t2.expires_ms, u64::MAX);
}

#[test]
fn claim_ticket_is_single_use_and_keeps_reservation() {
    let reg = RoomRegistry::new(2);
    reg.create_room("a", "v", 1, false, 0).unwrap();
    let data: Arc<str> = Arc::from("{\"name\":\"x\"}");
    let t = reg.reserve_seat_ticket_with("a", 0, 5_000, Some(data.clone())).unwrap();
    assert_eq!(reg.claim_seat_ticket(&t.token, 10).unwrap(), "a");
    assert_eq!(reg.claim_seat_ticket(&t.token, 10), Err(ManagerError::InvalidSeatToken));
    // Reservation persists: room is full for walk-ins.
    assert!(matches!(reg.join_peer("a", 11), Err(ManagerError::RoomFull(_))));
    // Join data can be taken once.
    assert_eq!(reg.take_join_data(&t.token).as_deref(), Some("{\"name\":\"x\"}"));
    assert!(reg.take_join_data(&t.token).is_none());
    reg.join_reserved("a", 12).unwrap();
    let m = reg.get("a").unwrap();
    assert_eq!((m.connected, m.reserved_seats), (1, 0));
}

#[test]
fn claim_expired_ticket_releases_seat() {
    let reg = RoomRegistry::new(2);
    reg.create_room("a", "v", 1, false, 0).unwrap();
    let t = reg.reserve_seat_ticket("a", 0, 1_000).unwrap();
    assert_eq!(reg.claim_seat_ticket(&t.token, 5_000), Err(ManagerError::InvalidSeatToken));
    assert_eq!(reg.get("a").unwrap().reserved_seats, 0);
    reg.join_peer("a", 5_000).unwrap();
}

#[test]
fn unknown_tokens_are_rejected() {
    let reg = RoomRegistry::new(1);
    assert_eq!(reg.claim_seat_ticket("nope", 0), Err(ManagerError::InvalidSeatToken));
    assert!(matches!(reg.consume_seat_ticket("nope", 0), Err(ManagerError::RoomNotFound(_))));
    assert_eq!(reg.seat_room("nope", 0), None);
    assert_eq!(reg.claim_held_session("nope", 0), None);
    assert!(reg.take_join_data("nope").is_none());
}

#[test]
fn reserve_on_missing_room_errors_and_stores_no_ticket() {
    let reg = RoomRegistry::new(1);
    assert!(matches!(reg.reserve_seat_ticket("ghost", 0, 1_000), Err(ManagerError::RoomNotFound(_))));
    assert_eq!(reg.reap_expired_seats(u64::MAX), 0);
}

#[test]
fn held_sessions_expire_and_are_single_use() {
    let reg = RoomRegistry::new(1);
    reg.create_room("a", "v", 2, false, 0).unwrap();
    reg.hold_session("tok".into(), "a", 1_000);
    assert_eq!(reg.seat_room("tok", 1_000), Some(SmolStr::from("a")));
    assert_eq!(reg.seat_room("tok", 1_001), None);
    assert_eq!(reg.claim_held_session("tok", 1_000), Some(SmolStr::from("a")));
    assert_eq!(reg.claim_held_session("tok", 1_000), None);

    reg.hold_session("late".into(), "a", 1_000);
    assert_eq!(reg.claim_held_session("late", 2_000), None);
    reg.hold_session("drop".into(), "a", 1_000);
    reg.drop_held_session("drop");
    assert_eq!(reg.claim_held_session("drop", 0), None);
}

#[test]
fn reap_expired_seats_only_removes_stale_and_prunes_claimed() {
    let reg = RoomRegistry::new(1);
    reg.create_room("a", "v", 8, false, 0).unwrap();
    let old = reg.reserve_seat_ticket("a", 0, 1_000).unwrap();
    let fresh = reg.reserve_seat_ticket("a", 0, 100_000).unwrap();
    let claimed = reg
        .reserve_seat_ticket_with("a", 0, 1_000, Some(Arc::from("d")))
        .unwrap();
    reg.claim_seat_ticket(&claimed.token, 10).unwrap();
    assert_eq!(reg.reap_expired_seats(2_000), 1);
    assert!(reg.seat_room(&old.token, 2_000).is_none());
    assert!(reg.seat_room(&fresh.token, 2_000).is_some());
    // claimed data survives expiry + 60s grace, then is dropped.
    assert!(reg.reap_expired_seats(1_000 + 60_000).eq(&0));
    reg.reap_expired_seats(1_000 + 60_001);
    assert!(reg.take_join_data(&claimed.token).is_none());
    assert_eq!(reg.get("a").unwrap().reserved_seats, 2); // fresh + claimed (held until join)
}

#[test]
fn leave_peer_saturates_and_join_peer_missing_room() {
    let reg = RoomRegistry::new(1);
    reg.create_room("a", "v", 1, false, 0).unwrap();
    reg.leave_peer("a", 5);
    assert_eq!(reg.get("a").unwrap().connected, 0);
    reg.leave_peer("ghost", 5);
    assert!(matches!(reg.join_peer("ghost", 0), Err(ManagerError::RoomNotFound(_))));
    assert!(matches!(reg.join_reserved("ghost", 0), Err(ManagerError::RoomNotFound(_))));
    reg.release_reservation("a");
    assert_eq!(reg.get("a").unwrap().reserved_seats, 0);
}

#[test]
fn hibernate_wake_roundtrip_and_missing() {
    let reg = RoomRegistry::new(1);
    assert!(reg.hibernate("x", vec![1]).is_err());
    assert!(reg.wake("x", 0).is_err());
    reg.create_room("a", "v", 1, false, 0).unwrap();
    reg.hibernate("a", vec![1, 2, 3]).unwrap();
    assert_eq!(reg.get("a").unwrap().phase, engine_bus::RoomPhase::Hibernating);
    assert_eq!(reg.wake("a", 9).unwrap(), Some(vec![1, 2, 3]));
    assert_eq!(reg.wake("a", 10).unwrap(), None);
    assert_eq!(reg.get("a").unwrap().last_active_ms, 10);
}

#[test]
fn reap_idle_rules() {
    let reg = RoomRegistry::new(10);
    reg.create_room("idle", "v", 2, false, 0).unwrap();
    reg.create_room("persist", "v", 2, true, 0).unwrap();
    reg.create_room("busy", "v", 2, false, 0).unwrap();
    reg.join_peer("busy", 0).unwrap();
    reg.create_room("reserved", "v", 2, false, 0).unwrap();
    reg.reserve_seat("reserved", 0).unwrap();

    let cfg = lifecycle(10, 0);
    assert!(reg.reap_idle(9_999, &cfg).is_empty());
    let r = reg.reap_idle(10_000, &cfg);
    assert_eq!(r.as_slice(), &[SmolStr::from("idle")]);
    assert!(!reg.contains("idle"));
    assert!(reg.contains("persist") && reg.contains("busy") && reg.contains("reserved"));
    assert_eq!(reg.room_count(), 3);

    // Max lifetime reaps even persistent empty rooms, never occupied ones.
    let cfg = lifecycle(u64::MAX / 1_000, 20);
    let r = reg.reap_idle(20_000, &cfg);
    assert_eq!(r.as_slice(), &[SmolStr::from("persist")]);
    assert!(reg.contains("busy"));
}

#[test]
fn listing_private_unlisted_and_matchmaking() {
    let reg = RoomRegistry::new(10);
    reg.create_room("pub", "duel", 2, false, 0).unwrap();
    reg.create_room("priv", "duel", 2, false, 0).unwrap();
    reg.create_room("hid", "duel", 2, false, 0).unwrap();
    reg.create_room("other", "ffa", 2, false, 0).unwrap();
    reg.set_listing("priv", RoomListingMeta { private: true, ..Default::default() });
    reg.set_listing("hid", RoomListingMeta { unlisted: true, ..Default::default() });
    reg.set_creation_options("pub", None, vec![("map".into(), "a".into())]);

    let listed: Vec<_> = reg.list_rooms().into_iter().filter(|r| r.is_listed()).map(|r| r.id).collect();
    assert_eq!(listed, ["other", "pub"]);

    let ids = |v: Vec<RoomMeta>| v.into_iter().map(|m| m.id.to_string()).collect::<Vec<_>>();
    assert_eq!(ids(reg.matchable_rooms("duel", &[])), ["hid", "pub"]);
    assert_eq!(ids(reg.matchable_rooms("duel", &[("map".into(), "a".into())])), ["pub"]);
    assert!(reg.matchable_rooms("duel", &[("map".into(), "b".into())]).is_empty());
    reg.set_locked("pub", true);
    assert_eq!(ids(reg.matchable_rooms("duel", &[])), ["hid"]);
    // A default-variant room is its own kind.
    reg.create_room("solo", "default", 2, false, 0).unwrap();
    assert_eq!(ids(reg.matchable_rooms("solo", &[])), ["solo"]);
}

#[test]
fn listeners_all_receive_events_and_late_registration_is_safe() {
    let reg = Arc::new(RoomRegistry::new(4));
    let n = Arc::new(AtomicUsize::new(0));
    for _ in 0..3 {
        let n = n.clone();
        reg.on_event(Arc::new(move |_| {
            n.fetch_add(1, Ordering::Relaxed);
        }));
    }
    reg.create_room("a", "v", 1, false, 0).unwrap();
    reg.set_locked("a", true);
    assert_eq!(n.load(Ordering::Relaxed), 6);
}

#[test]
fn concurrent_ticket_flow_never_oversubscribes() {
    let reg = Arc::new(RoomRegistry::new(1));
    reg.create_room("a", "v", 4, false, 0).unwrap();
    let ok = Arc::new(AtomicUsize::new(0));
    let hs: Vec<_> = (0..16)
        .map(|_| {
            let (reg, ok) = (reg.clone(), ok.clone());
            std::thread::spawn(move || {
                if let Ok(t) = reg.reserve_seat_ticket("a", 0, 10_000) {
                    ok.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(reg.claim_seat_ticket(&t.token, 1).unwrap(), "a");
                    reg.join_reserved("a", 2).unwrap();
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(ok.load(Ordering::Relaxed), 4);
    let m = reg.get("a").unwrap();
    assert_eq!((m.connected, m.reserved_seats), (4, 0));
}

#[test]
fn concurrent_double_claim_has_one_winner() {
    let reg = Arc::new(RoomRegistry::new(1));
    reg.create_room("a", "v", 4, false, 0).unwrap();
    let t = reg.reserve_seat_ticket("a", 0, 10_000).unwrap();
    let wins = Arc::new(AtomicUsize::new(0));
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let (reg, wins, tok) = (reg.clone(), wins.clone(), t.token.clone());
            std::thread::spawn(move || {
                if reg.claim_seat_ticket(&tok, 1).is_ok() {
                    wins.fetch_add(1, Ordering::Relaxed);
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(wins.load(Ordering::Relaxed), 1);
}

#[test]
fn supervisor_lifecycle_and_shutdown_flag() {
    let sup = ThreadSupervisor::new();
    assert!(!sup.is_shutting_down());
    assert_eq!(sup.state_of("w"), None);
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    sup.spawn("w", move |flag| {
        while !flag.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        r.fetch_add(1, Ordering::Relaxed);
    });
    assert!(sup.state_of("w").is_some());
    sup.mark_thread("w", ThreadState::Running);
    assert_eq!(sup.state_of("w"), Some(ThreadState::Running));
    sup.request_shutdown(None);
    assert!(sup.is_shutting_down());
    assert!(sup.shutdown_flag().load(Ordering::Relaxed));
    sup.join_all();
    assert_eq!(ran.load(Ordering::Relaxed), 1);
    assert_eq!(sup.state_of("w"), Some(ThreadState::Stopped));
    // join_all is idempotent.
    sup.join_all();
}

#[test]
fn supervisor_survives_panicking_thread_and_pinned_spawn() {
    let sup = ThreadSupervisor::new();
    sup.spawn("boom", |_| panic!("expected test panic"));
    let hit = Arc::new(AtomicUsize::new(0));
    let h = hit.clone();
    // core index far beyond core count wraps.
    sup.spawn_pinned("pinned", 10_000, move |_| {
        h.fetch_add(1, Ordering::Relaxed);
    });
    sup.join_all();
    assert_eq!(hit.load(Ordering::Relaxed), 1);
    assert_eq!(sup.state_of("boom"), Some(ThreadState::Stopped));
    assert_eq!(sup.state_of("pinned"), Some(ThreadState::Stopped));
    assert!(ThreadSupervisor::available_cores() >= 1);
}

#[test]
fn supervisor_respawn_same_name_and_many_threads() {
    let sup = Arc::new(ThreadSupervisor::new());
    let n = Arc::new(AtomicUsize::new(0));
    for i in 0..32 {
        let n = n.clone();
        sup.spawn(format!("t{}", i % 4), move |_| {
            n.fetch_add(1, Ordering::Relaxed);
        });
    }
    sup.join_all();
    assert_eq!(n.load(Ordering::Relaxed), 32);
}

#[test]
fn telemetry_edges() {
    let t = TickTelemetry::new();
    let s = t.summary();
    assert_eq!((s.count, s.max_us), (0, 0));
    t.record_us(0); // clamped to 1
    assert_eq!(t.summary().max_us, 1);
    t.record_us(u64::MAX); // beyond histogram range: counted, max tracked, no panic
    let s = t.summary();
    assert_eq!(s.count, 2);
    assert_eq!(s.max_us, u64::MAX);
    t.reset();
    let s = t.summary();
    assert_eq!((s.count, s.p50_us, s.p99_us, s.max_us), (0, 0, 0, 0));
}

#[test]
fn telemetry_quantiles_and_concurrent_recording() {
    let t = Arc::new(TickTelemetry::new());
    for v in 1..=100u64 {
        t.record_us(v * 10);
    }
    let s = t.summary();
    assert_eq!(s.count, 100);
    assert!((490..=510).contains(&s.p50_us), "{}", s.p50_us);
    assert!(s.p99_us >= 980);
    assert_eq!(s.max_us, 1_000);

    let hs: Vec<_> = (0..4)
        .map(|_| {
            let t = t.clone();
            std::thread::spawn(move || {
                for i in 0..1_000 {
                    t.record_us(i);
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    // count is exact even if try_lock dropped histogram samples.
    assert_eq!(t.summary().count, 4_100);
}
