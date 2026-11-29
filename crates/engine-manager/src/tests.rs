use super::*;
use engine_bus::Bus;
use engine_config::LifecycleConfig;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[test]
fn list_rooms_is_sorted_by_id() {
    let reg = RoomRegistry::new(16);
    reg.create_room("z-room", "arena", 4, false, 1_000).unwrap();
    reg.create_room("a-room", "arena", 4, false, 1_000).unwrap();
    reg.create_room("m-room", "arena", 4, false, 1_000).unwrap();
    let ids: Vec<String> = reg.list_rooms().into_iter().map(|r| r.id.to_string()).collect();
    assert_eq!(ids, vec!["a-room", "m-room", "z-room"]);
}

#[test]
fn room_registry_hash_dos_resistance_smoke() {
    let n = 50_000u32;
    let reg = RoomRegistry::new(n);
    let start = Instant::now();
    for i in 0..n {
        // Adversarial same-prefix/same-suffix and structured keys
        let id = format!("room-{:08x}-suffix", i.wrapping_mul(0x9E37_79B9));
        reg.create_room(id, "duo", 4, false, 1_000).unwrap();
    }
    let elapsed = start.elapsed();
    assert_eq!(reg.room_count(), n as usize);
    assert!(
        elapsed < Duration::from_secs(2),
        "inserting {n} rooms took {elapsed:?} (expected < 2s with RandomState)"
    );
}

#[test]
fn room_registry_lifecycle_seats_hibernation_and_reap() {
    let reg = RoomRegistry::new(2);
    reg.create_room("r1", "duo", 2, false, 1_000).unwrap();
    reg.create_room("lobby", "hub", 10, true, 1_000).unwrap();

    // Max rooms = 2 enforced
    assert_eq!(
        reg.create_room("r3", "duo", 2, false, 1_000).unwrap_err(),
        ManagerError::MaxRoomsReached(2)
    );

    // Seat reservation + join
    reg.reserve_seat("r1", 1_500).unwrap();
    reg.join_reserved("r1", 2_000).unwrap();
    reg.join_peer("r1", 2_100).unwrap();
    assert_eq!(
        reg.join_peer("r1", 2_200).unwrap_err(),
        ManagerError::RoomFull("r1".into())
    );

    // Hibernate & wake
    reg.leave_peer("r1", 3_000);
    reg.leave_peer("r1", 3_000);
    reg.hibernate("r1", vec![1, 2, 3, 4]).unwrap();
    let snap = reg.wake("r1", 4_000).unwrap().unwrap();
    assert_eq!(snap, vec![1, 2, 3, 4]);

    // Idle reap at t = 40_000 (36s idle >= 30s): r1 reaped, persistent lobby kept!
    let cfg = LifecycleConfig::default();
    let reaped = reg.reap_idle(40_000, &cfg);
    assert_eq!(reaped.as_slice(), ["r1"]);
    assert_eq!(reg.room_count(), 1);
    assert!(reg.get("lobby").is_some());
}

#[test]
fn thread_supervisor_and_hdrhistogram_telemetry() {
    let sup = ThreadSupervisor::new();
    let bus = Bus::new(16, 16);

    sup.spawn("sim-worker", |shutdown| {
        while !shutdown.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    sup.mark_thread("sim-worker", ThreadState::Running);
    assert_eq!(sup.state_of("sim-worker"), Some(ThreadState::Running));

    sup.request_shutdown(Some(&bus));
    assert!(bus.is_draining());
    sup.join_all();
    assert_eq!(sup.state_of("sim-worker"), Some(ThreadState::Stopped));

    let tel = TickTelemetry::new();
    for us in [100, 200, 300, 1_500] {
        tel.record_us(us);
    }
    let s = tel.summary();
    assert_eq!(s.count, 4);
    assert!(s.p50_us >= 200 && s.p99_us >= 1_500);
}

#[test]
fn seat_tickets_and_room_events_work() {
    use std::sync::{Arc, Mutex};
    let reg = RoomRegistry::new(4);
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev_clone = Arc::clone(&events);
    reg.on_event(Arc::new(move |ev| {
        ev_clone.lock().unwrap().push(ev);
    }));

    reg.create_room("arena", "pvp", 2, false, 1_000).unwrap();
    let ticket = reg.reserve_seat_ticket("arena", 1_100, 5_000).unwrap();
    assert_eq!(reg.consume_seat_ticket(&ticket.token, 2_000).unwrap(), "arena");
    reg.join_peer("arena", 2_000).unwrap();
    assert_eq!(reg.get("arena").unwrap().connected, 1);

    // Expired ticket is reaped and releases reserved_seats
    let stale = reg.reserve_seat_ticket("arena", 2_500, 1_000).unwrap();
    assert_eq!(reg.reap_expired_seats(5_000), 1);
    assert_eq!(reg.get("arena").unwrap().reserved_seats, 0);
    assert!(reg.consume_seat_ticket(&stale.token, 5_000).is_err());

    let log = events.lock().unwrap();
    assert!(matches!(log[0], RoomEvent::Created(_)));
    assert!(matches!(log[1], RoomEvent::Updated(_)));
}

/// `consume_seat_ticket` calls `join_peer` (connected += 1).
/// Then sim's BindPeer → `join_peer` again → connected = 2 for 1 player.
/// Fix: `consume_seat_ticket` should only decrement reserved_seats and return
/// room_id; the caller (sim BindPeer) is the sole incrementer of `connected`.
///
/// This test verifies: after consume_seat_ticket + one manual join_peer,
/// `connected` == 1 (not 2).
#[test]
fn bug6_consume_seat_ticket_does_not_double_increment_connected() {
    let reg = RoomRegistry::new(4);
    reg.create_room("arena", "pvp", 4, false, 1_000).unwrap();

    let ticket = reg.reserve_seat_ticket("arena", 1_000, 60_000).unwrap();
    // consume_seat_ticket internally calls join_peer (1 increment)
    let _room_id = reg.consume_seat_ticket(&ticket.token, 1_100).unwrap();

    // Simulate sim's BindPeer calling join_peer (second increment)
    reg.join_peer("arena", 1_200).unwrap();

    let meta = reg.get("arena").unwrap();
    assert_eq!(
        meta.connected, 1,
        "BUG-6: consume_seat_ticket + sim BindPeer join_peer must count ONE player, not two"
    );
}

// ─── ADVERSARIAL: lifecycle must never kill a room that still has players ────
#[test]
fn bug13_reap_idle_must_not_reap_occupied_room_on_lifetime_expiry() {
    let reg = RoomRegistry::new(4);
    reg.create_room("live", "duo", 4, false, 1_000).unwrap();
    reg.join_peer("live", 1_100).unwrap();

    let mut cfg = LifecycleConfig::default();
    cfg.room_max_seconds = 1; // lifetime expires after 1 second

    let reaped = reg.reap_idle(10_000, &cfg);
    assert!(
        reaped.is_empty(),
        "BUG-13: reap_idle destroyed an occupied room: {reaped:?}"
    );
    assert!(reg.get("live").is_some(), "BUG-13: live room vanished");
}

// ─── ADVERSARIAL: max_rooms check-then-insert is a TOCTOU race ───────────────
#[test]
fn bug14_concurrent_create_room_never_exceeds_max_rooms() {
    use std::sync::{Arc, Barrier};

    for round in 0..20 {
        let reg = Arc::new(RoomRegistry::new(1));
        let barrier = Arc::new(Barrier::new(16));
        let mut handles = Vec::new();
        for i in 0..16 {
            let reg = Arc::clone(&reg);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                reg.create_room(format!("r{i}").as_str(), "duo", 2, false, 0)
                    .is_ok()
            }));
        }
        let created = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(
            created, 1,
            "BUG-14: max_rooms=1 but {created} rooms were created (round {round})"
        );
        assert_eq!(reg.room_count(), 1);
    }
}

/// Sequential tokens of format "seat-{seq}-{now_ms}" are trivially guessable.
/// After fix, tokens are hex-encoded splitmix64 output — not sequential.
#[test]
fn bug7_seat_tokens_are_not_sequential() {
    let reg = RoomRegistry::new(4);
    reg.create_room("lobby", "hub", 10, true, 0).unwrap();

    let t1 = reg.reserve_seat_ticket("lobby", 1_000, 60_000).unwrap();
    let t2 = reg.reserve_seat_ticket("lobby", 1_001, 60_000).unwrap();
    let t3 = reg.reserve_seat_ticket("lobby", 1_002, 60_000).unwrap();

    // After fix: tokens are 16-hex-char opaque strings, not "seat-N-T" format.
    // Basic checks: all different, not trivially incrementing.
    assert_ne!(t1.token, t2.token, "tokens must be unique");
    assert_ne!(t2.token, t3.token, "tokens must be unique");
    assert_ne!(t1.token, t3.token, "tokens must be unique");

    // After fix tokens should NOT contain the raw sequential number visibly.
    // (old format was "seat-{seq}-{now_ms}" — purely sequential)
    let is_old_format = t1.token.starts_with("seat-1-") || t1.token.starts_with("seat-0-");
    assert!(
        !is_old_format,
        "BUG-7: old sequential seat token format detected: {:?}",
        t1.token
    );
}

// ─── Seat expiry, reserved_seats cleanup ─────────────────────────────────────

#[test]
fn expired_seat_ticket_is_rejected_and_reserved_seat_released() {
    let reg = RoomRegistry::new(2);
    reg.create_room("r1", "duo", 2, false, 0).unwrap();

    // TTL = 1_000 ms
    let ticket = reg.reserve_seat_ticket("r1", 0, 1_000).unwrap();
    assert_eq!(reg.get("r1").unwrap().reserved_seats, 1);

    // Try consuming after expiry
    let err = reg.consume_seat_ticket(&ticket.token, 5_000);
    assert!(err.is_err(), "expired ticket must be rejected");

    // After reap, reserved_seats must be 0
    reg.reap_expired_seats(5_000);
    assert_eq!(reg.get("r1").unwrap().reserved_seats, 0);
}

#[test]
fn room_full_blocks_new_joins() {
    let reg = RoomRegistry::new(2);
    reg.create_room("tiny", "1v1", 1, false, 0).unwrap();
    reg.join_peer("tiny", 0).unwrap();
    let err = reg.join_peer("tiny", 1).unwrap_err();
    assert!(matches!(err, ManagerError::RoomFull(_)));
}

#[test]
fn room_full_with_reserved_seats_blocks_reserve() {
    let reg = RoomRegistry::new(2);
    reg.create_room("tiny", "1v1", 2, false, 0).unwrap();
    reg.reserve_seat("tiny", 0).unwrap();
    reg.reserve_seat("tiny", 1).unwrap();
    // Now connected(0) + reserved(2) = 2 = max → full
    let err = reg.reserve_seat("tiny", 2).unwrap_err();
    assert!(matches!(err, ManagerError::RoomFull(_)));
}

#[test]
fn max_rooms_limit_is_enforced() {
    let reg = RoomRegistry::new(2);
    reg.create_room("a", "x", 2, false, 0).unwrap();
    reg.create_room("b", "x", 2, false, 0).unwrap();
    let err = reg.create_room("c", "x", 2, false, 0).unwrap_err();
    assert!(matches!(err, ManagerError::MaxRoomsReached(2)));
}

#[test]
fn duplicate_room_id_returns_err() {
    let reg = RoomRegistry::new(4);
    reg.create_room("dup", "x", 2, false, 0).unwrap();
    let err = reg.create_room("dup", "y", 2, false, 0).unwrap_err();
    assert!(matches!(err, ManagerError::RoomAlreadyExists(_)));
}

#[test]
fn invalid_seat_token_returns_err() {
    let reg = RoomRegistry::new(2);
    let err = reg.consume_seat_ticket("not-a-real-token", 0).unwrap_err();
    assert!(matches!(err, ManagerError::RoomNotFound(_)));
}

#[test]
fn loom_max_rooms_cas_never_exceeds_limit() {
    use loom::sync::Arc;
    use loom::sync::atomic::{AtomicUsize, Ordering};
    use loom::thread;

    loom::model(|| {
        let count = Arc::new(AtomicUsize::new(0));
        let max_rooms = 1usize;

        let c1 = Arc::clone(&count);
        let t1 = thread::spawn(move || {
            c1.fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                if c >= max_rooms { None } else { Some(c + 1) }
            })
            .is_ok()
        });

        let c2 = Arc::clone(&count);
        let t2 = thread::spawn(move || {
            c2.fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                if c >= max_rooms { None } else { Some(c + 1) }
            })
            .is_ok()
        });

        let ok1 = t1.join().unwrap();
        let ok2 = t2.join().unwrap();
        assert_eq!(ok1 as usize + ok2 as usize, 1);
        assert_eq!(count.load(Ordering::Acquire), 1);
    });
}

mod shuttle_tests {
    use super::*;

    #[test]
    fn shuttle_room_registry_concurrent_create_respects_max_rooms() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(2));
                let mut handles = Vec::new();
                for i in 0..4 {
                    let r = std::sync::Arc::clone(&reg);
                    handles.push(shuttle::thread::spawn(move || {
                        r.create_room(format!("room_{i}"), "arena", 8, false, 0)
                            .is_ok()
                    }));
                }
                let created: usize = handles
                    .into_iter()
                    .map(|h| h.join().unwrap() as usize)
                    .sum();
                assert_eq!(created, 2);
                assert_eq!(reg.room_count(), 2);
            },
            100,
        );
    }

    #[test]
    fn shuttle_room_registry_concurrent_join_and_leave_consistent() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(8));
                reg.create_room("arena", "arena", 4, false, 0).unwrap();

                let mut handles = Vec::new();
                for i in 0..4 {
                    let r = std::sync::Arc::clone(&reg);
                    handles.push(shuttle::thread::spawn(move || {
                        let joined = r.join_peer("arena", (i as u64) * 100).is_ok();
                        shuttle::thread::yield_now();
                        if joined {
                            r.leave_peer("arena", (i as u64) * 100 + 50);
                        }
                        joined
                    }));
                }

                for h in handles {
                    assert!(h.join().unwrap());
                }
                assert_eq!(reg.room_count(), 1);
            },
            100,
        );
    }

    #[test]
    fn shuttle_seat_ticket_single_use_under_concurrent_consume() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(4));
                reg.create_room("arena", "arena", 2, false, 0).unwrap();
                let ticket = reg.reserve_seat_ticket("arena", 100, 5_000).unwrap();

                let mut handles = Vec::new();
                for _ in 0..4 {
                    let r = std::sync::Arc::clone(&reg);
                    let tok = ticket.token.clone();
                    handles.push(shuttle::thread::spawn(move || {
                        r.consume_seat_ticket(&tok, 200).is_ok()
                    }));
                }

                let wins: usize = handles
                    .into_iter()
                    .map(|h| h.join().unwrap() as usize)
                    .sum();
                assert_eq!(wins, 1, "exactly 1 thread may consume a single-use ticket");
                let meta = reg.get("arena").unwrap();
                assert_eq!(meta.connected, 0);
                assert_eq!(meta.reserved_seats, 0);
            },
            100,
        );
    }

    #[test]
    fn shuttle_concurrent_reserve_seat_respects_max_clients() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(4));
                reg.create_room("arena", "arena", 2, false, 0).unwrap();

                let mut handles = Vec::new();
                for _ in 0..5 {
                    let r = std::sync::Arc::clone(&reg);
                    handles.push(shuttle::thread::spawn(move || {
                        r.reserve_seat("arena", 100).is_ok()
                    }));
                }

                let reserved: usize = handles
                    .into_iter()
                    .map(|h| h.join().unwrap() as usize)
                    .sum();
                assert_eq!(reserved, 2);
                let meta = reg.get("arena").unwrap();
                assert_eq!(meta.reserved_seats, 2);
            },
            100,
        );
    }

    #[test]
    fn shuttle_consume_races_with_reap_expired_seats() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(4));
                reg.create_room("arena", "arena", 2, false, 0).unwrap();
                let ticket = reg.reserve_seat_ticket("arena", 100, 50).unwrap();

                let r1 = std::sync::Arc::clone(&reg);
                let tok = ticket.token.clone();
                let t1 = shuttle::thread::spawn(move || r1.consume_seat_ticket(&tok, 200).is_ok());

                let r2 = std::sync::Arc::clone(&reg);
                let t2 = shuttle::thread::spawn(move || r2.reap_expired_seats(200));

                let consumed = t1.join().unwrap();
                let reaped = t2.join().unwrap();
                // Either consumed OR reaped, never both
                assert_eq!(consumed as usize + reaped, 1);
                let meta = reg.get("arena").unwrap();
                assert_eq!(meta.reserved_seats, 0);
            },
            100,
        );
    }

    #[test]
    fn shuttle_hibernate_and_wake_concurrent_no_panic_or_loss() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(4));
                reg.create_room("arena", "arena", 4, false, 0).unwrap();

                let r1 = std::sync::Arc::clone(&reg);
                let t1 = shuttle::thread::spawn(move || {
                    let _ = r1.hibernate("arena", vec![1, 2, 3, 4]);
                });

                let r2 = std::sync::Arc::clone(&reg);
                let t2 = shuttle::thread::spawn(move || {
                    let _ = r2.wake("arena", 500);
                });

                t1.join().unwrap();
                t2.join().unwrap();
                assert!(reg.contains("arena"));
            },
            100,
        );
    }

    #[test]
    fn shuttle_reap_idle_races_with_join_peer() {
        shuttle::check_random(
            || {
                let reg = std::sync::Arc::new(RoomRegistry::new(4));
                reg.create_room("arena", "arena", 4, false, 0).unwrap();
                let cfg = engine_config::LifecycleConfig {
                    reap_idle_secs: 1,
                    ..Default::default()
                };

                let r1 = std::sync::Arc::clone(&reg);
                let t1 = shuttle::thread::spawn(move || r1.reap_idle(10_000, &cfg));

                let r2 = std::sync::Arc::clone(&reg);
                let t2 = shuttle::thread::spawn(move || r2.join_peer("arena", 10_000).is_ok());

                let reaped = t1.join().unwrap();
                let joined = t2.join().unwrap();
                if reaped.is_empty() {
                    assert!(joined);
                    assert_eq!(reg.get("arena").unwrap().connected, 1);
                } else {
                    assert!(!joined);
                    assert!(!reg.contains("arena"));
                }
            },
            100,
        );
    }
}
