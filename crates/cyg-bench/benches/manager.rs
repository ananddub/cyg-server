use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_manager::{RoomRegistry, TickTelemetry};

fn bench_manager(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_manager");

    let reg = RoomRegistry::new(1024);
    reg.create_room("bench", "pvp", 100_000, false, 0).unwrap();

    // 1. Seat ticket reserve + consume (splitmix64 token + scc::HashMap)
    g.bench_function("reserve_consume_seat", |b| {
        b.iter(|| {
            let t = reg.reserve_seat_ticket("bench", 100, 60_000).unwrap();
            black_box(reg.consume_seat_ticket(&t.token, 101).unwrap());
        });
    });

    // 2. Peer join + leave
    g.bench_function("join_and_leave_peer", |b| {
        b.iter(|| {
            reg.join_peer("bench", 100).unwrap();
            reg.leave_peer("bench", 101);
        });
    });

    // 3. List 100 rooms
    let list_reg = RoomRegistry::new(256);
    for i in 0..100 {
        list_reg
            .create_room(format!("r{i}").as_str(), "duo", 4, false, 0)
            .unwrap();
    }
    g.bench_function("list_rooms_100", |b| {
        b.iter(|| black_box(list_reg.list_rooms()));
    });

    // 4. Reap expired seats (empty scan)
    g.bench_function("reap_expired_seats", |b| {
        b.iter(|| black_box(reg.reap_expired_seats(999_999)));
    });

    // 5. HdrHistogram telemetry record
    let tel = TickTelemetry::new();
    g.bench_function("telemetry_record_us", |b| {
        b.iter(|| tel.record_us(black_box(450)));
    });

    g.finish();
}


// ─── Remaining public API ─────────────────────────────────────────────────────
fn bench_manager_remaining(c: &mut Criterion) {
    use std::sync::Arc;

    use criterion::BatchSize;
    use engine_config::LifecycleConfig;
    use engine_manager::{
        RoomListingMeta, RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry,
        is_valid_room_name, random_room_id,
    };

    let mut g = c.benchmark_group("engine_manager");

    g.bench_function("is_valid_room_name_ok", |b| {
        b.iter(|| black_box(is_valid_room_name("arena_1")));
    });
    g.bench_function("is_valid_room_name_bad", |b| {
        b.iter(|| black_box(is_valid_room_name("bad name!")));
    });
    g.bench_function("random_room_id", |b| {
        b.iter(|| black_box(random_room_id("pvp").unwrap()));
    });

    let reg = RoomRegistry::new(1024);
    // u32::MAX capacity: claim/join benches increment `connected` every iteration.
    reg.create_room("bench", "pvp", u32::MAX, false, 0).unwrap();
    g.bench_function("registry_new", |b| {
        b.iter(|| black_box(RoomRegistry::new(1024)));
    });
    g.bench_function("registry_on_event", |b| {
        b.iter(|| {
            reg.on_event(Arc::new(|_ev| {}));
        });
    });
    g.bench_function("create_room_full", |b| {
        let reg = RoomRegistry::new(1_000_000);
        let mut n = 0u64;
        b.iter(|| {
            n += 1;
            reg.create_room(format!("room-{n}"), "pvp", 64, false, 100).unwrap();
        });
    });
    g.bench_function("reserve_seat_release_pair", |b| {
        b.iter(|| {
            reg.reserve_seat("bench", 100).unwrap();
            reg.release_reservation("bench");
        });
    });
    g.bench_function("set_creation_options", |b| {
        b.iter(|| {
            reg.set_creation_options("bench", Some(Arc::from(r#"{"a":1}"#)), vec![("k".into(), "v".into())]);
        });
    });
    g.bench_function("set_listing", |b| {
        let listing = RoomListingMeta {
            metadata: Some(Arc::from(r#"{"map":"dust"}"#)),
            private: false,
            unlisted: false,
        };
        b.iter(|| reg.set_listing("bench", listing.clone()));
    });
    g.bench_function("matchable_rooms_1", |b| {
        b.iter(|| {
            black_box(reg.matchable_rooms("pvp", black_box(&[("map".to_string(), "dust".to_string())])));
        });
    });
    g.bench_function("reserve_seat_ticket_with_data", |b| {
        b.iter(|| {
            let t = reg
                .reserve_seat_ticket_with("bench", 100, 60_000, Some(Arc::from(r#"{"elo":1200}"#)))
                .unwrap();
            black_box(t);
            reg.release_reservation("bench");
        });
    });
    g.bench_function("claim_seat_ticket_fresh", |b| {
        b.iter(|| {
            let t = reg.reserve_seat_ticket("bench", 100, 60_000).unwrap();
            black_box(reg.claim_seat_ticket(&t.token, 101).unwrap());
        });
    });
    g.bench_function("seat_room_fresh", |b| {
        b.iter(|| {
            let t = reg.reserve_seat_ticket("bench", 100, 60_000).unwrap();
            black_box(reg.seat_room(&t.token, 101));
        });
    });
    g.bench_function("take_join_data_fresh", |b| {
        b.iter(|| {
            let t = reg
                .reserve_seat_ticket_with("bench", 100, 60_000, Some(Arc::from("jd")))
                .unwrap();
            black_box(reg.take_join_data(&t.token));
        });
    });
    g.bench_function("join_reserved_full", |b| {
        b.iter(|| {
            let t = reg.reserve_seat_ticket("bench", 100, 60_000).unwrap();
            reg.join_reserved("bench", 101).unwrap();
            black_box(reg.consume_seat_ticket(&t.token, 102).unwrap());
        });
    });
    g.bench_function("hold_claim_held_session_pair", |b| {
        b.iter(|| {
            let tok = smol_str::SmolStr::from(format!("held-{}", rand_suffix()));
            reg.hold_session(tok.clone(), "bench", 60_000);
            black_box(reg.claim_held_session(&tok, 101));
        });
    });
    g.bench_function("drop_held_session", |b| {
        b.iter(|| {
            let tok = smol_str::SmolStr::from(format!("drop-{}", rand_suffix()));
            reg.hold_session(tok.clone(), "bench", 60_000);
            reg.drop_held_session(&tok);
        });
    });
    g.bench_function("remove_room_fresh", |b| {
        b.iter_batched(
            || {
                let reg = RoomRegistry::new(1024);
                reg.create_room("gone", "pvp", 64, false, 0).unwrap();
                reg
            },
            |reg| black_box(reg.remove_room("gone")),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("reap_idle_empty", |b| {
        let cfg = LifecycleConfig::default();
        b.iter(|| black_box(reg.reap_idle(1_000_000, &cfg)));
    });
    g.bench_function("reap_idle_expired_100", |b| {
        b.iter_batched(
            || {
                let reg = RoomRegistry::new(1024);
                for i in 0..100u64 {
                    reg.create_room(format!("old-{i}"), "pvp", 64, false, 0).unwrap();
                }
                (reg, LifecycleConfig::default())
            },
            |(reg, cfg)| black_box(reg.reap_idle(1_000_000, &cfg)),
            BatchSize::LargeInput,
        );
    });
    g.bench_function("registry_contains_room_count", |b| {
        b.iter(|| {
            black_box(reg.contains("bench"));
            black_box(reg.room_count());
        });
    });
    g.bench_function("registry_get_clone_meta", |b| {
        b.iter(|| black_box(reg.get("bench")));
    });
    g.bench_function("set_locked_toggle", |b| {
        b.iter(|| {
            reg.set_locked("bench", true);
            reg.set_locked("bench", false);
        });
    });
    g.bench_function("set_max_clients", |b| {
        b.iter(|| reg.set_max_clients("bench", 64));
    });

    // ─── Telemetry ────────────────────────────────────────────────────────────
    g.bench_function("telemetry_new", |b| {
        b.iter(|| black_box(TickTelemetry::new()));
    });
    g.bench_function("telemetry_summary_1000_samples", |b| {
        let tel = TickTelemetry::new();
        for i in 0..1000u64 {
            tel.record_us(100 + (i % 50));
        }
        b.iter(|| black_box(tel.summary()));
    });
    g.bench_function("telemetry_reset", |b| {
        let tel = TickTelemetry::new();
        tel.record_us(100);
        b.iter(|| tel.reset());
    });

    // ─── ThreadSupervisor (in-process accessors only) ─────────────────────────
    g.bench_function("supervisor_new_and_flags", |b| {
        b.iter(|| {
            let sup = ThreadSupervisor::new();
            black_box(sup.is_shutting_down());
            black_box(sup.shutdown_flag());
        });
    });
    g.bench_function("supervisor_mark_state_of", |b| {
        let sup = ThreadSupervisor::new();
        sup.mark_thread("worker-1", ThreadState::Running);
        b.iter(|| black_box(sup.state_of("worker-1")));
    });
    g.bench_function("supervisor_available_cores", |b| {
        b.iter(|| black_box(ThreadSupervisor::available_cores()));
    });
    g.bench_function("supervisor_request_shutdown_no_bus", |b| {
        let sup = ThreadSupervisor::new();
        b.iter(|| sup.request_shutdown(None));
    });

    g.finish();
}

fn rand_suffix() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

criterion_group!(benches, bench_manager, bench_manager_remaining);
criterion_main!(benches);
