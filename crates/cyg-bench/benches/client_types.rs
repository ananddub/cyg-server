//! Benchmarks for `cyg-client` standalone state-machine types (no sockets, no FFI).
//!
//! Benched: ServerClock (clock math), Drift (EMA + classify), Interpolator (rule/record/
//! commit/sample/reckon/render), Session phase machine + ReconnectPolicy + Heartbeat,
//! PredictionState, InterpBuffer, Predictor, PredictedEventStore, SpawnStore, SimReconciler,
//! and the matchmake path helpers.
//!
//! SKIPPED (with reason): none — every public method of these types is benchable in-process.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use cyg_client::clock::ServerClock;
use cyg_client::drift::Drift;
use cyg_client::interpolation::{Blend, FieldRule, Interpolator};
use cyg_client::matchmake::{matchmake_path, reconnect_room_id, rooms_path, seat_url};
use cyg_client::predicted_events::PredictedEventStore;
use cyg_client::prediction::{InterpBuffer, PredictionState};
use cyg_client::predictor::Predictor;
use cyg_client::session::{Heartbeat, ReconnectPolicy, Session};
use cyg_client::sim_reconciler::SimReconciler;
use cyg_client::spawns::SpawnStore;

fn rule() -> FieldRule {
    FieldRule { blend: Blend::Linear, snap: 10.0 }
}

fn angle_rule() -> FieldRule {
    FieldRule { blend: Blend::Angle { turn: 360.0 }, snap: 0.0 }
}

fn bench_client_types(c: &mut Criterion) {
    let mut g = c.benchmark_group("cyg_client_types");

    // ─── ServerClock ──────────────────────────────────────────────────────────
    let mut answered_clock = ServerClock::default();
    {
        let nonce = answered_clock.ping_due(0.0).unwrap();
        answered_clock.answered(nonce, 1_000, 50.0);
    }
    g.bench_function("server_clock_reset", |b| {
        b.iter(|| answered_clock.reset());
    });
    g.bench_function("server_clock_ping_due", |b| {
        let mut c = ServerClock::default();
        b.iter(|| black_box(c.ping_due(black_box(100.0))));
    });
    g.bench_function("server_clock_ping_soon", |b| {
        let mut c = ServerClock::default();
        b.iter(|| c.ping_soon());
    });
    g.bench_function("server_clock_owns_static", |b| {
        b.iter(|| black_box(ServerClock::owns(black_box(42))));
    });
    g.bench_function("server_clock_answered", |b| {
        let mut c = ServerClock::default();
        let mut nonce = c.ping_due(0.0).unwrap_or(1);
        b.iter(|| {
            c.answered(nonce, 1_000, 50.0);
            nonce = nonce.wrapping_add(1);
        });
    });
    g.bench_function("server_clock_unwrap_ms", |b| {
        let mut c = ServerClock::default();
        let nonce = c.ping_due(0.0).unwrap();
        c.answered(nonce, 1_000, 50.0);
        b.iter(|| black_box(c.unwrap_ms(black_box(1_001))));
    });
    g.bench_function("server_clock_round_trip_ms", |b| {
        let c = ServerClock::default();
        b.iter(|| black_box(c.round_trip_ms()));
    });
    g.bench_function("server_clock_server_time", |b| {
        let mut c = ServerClock::default();
        b.iter(|| black_box(c.server_time(black_box(100.0))));
    });

    // ─── Drift ────────────────────────────────────────────────────────────────
    g.bench_function("drift_new", |b| {
        b.iter(|| black_box(Drift::new()));
    });
    g.bench_function("drift_update", |b| {
        let mut d = Drift::new();
        b.iter(|| d.update(black_box(1.5)));
    });
    g.bench_function("drift_reset", |b| {
        let mut d = Drift::new();
        d.update(2.0);
        b.iter(|| d.reset());
    });
    g.bench_function("drift_classify", |b| {
        let mut d = Drift::new();
        d.update(2.5);
        b.iter(|| black_box(d.classify(black_box(Some(10.0)))));
    });

    // ─── Interpolator ─────────────────────────────────────────────────────────
    g.bench_function("interpolator_add_rule", |b| {
        let mut it = Interpolator::default();
        b.iter(|| it.add_rule("x", rule()));
    });
    g.bench_function("interpolator_is_active_rule", |b| {
        let mut it = Interpolator::default();
        it.add_rule("x", rule());
        b.iter(|| {
            black_box(it.is_active());
            black_box(it.rule("x"));
        });
    });
    g.bench_function("interpolator_record_100", |b| {
        let mut it = Interpolator::default();
        b.iter(|| {
            for (fid, v) in (0..100u8).zip((0..100u32).map(|v| v as f32)) {
                it.record(1, fid, rule(), v);
            }
        });
    });
    g.bench_function("interpolator_commit_sample", |b| {
        let mut it = Interpolator::default();
        it.add_rule("x", rule());
        it.record(1, 0, rule(), 1.0);
        it.record(1, 0, rule(), 2.0);
        b.iter(|| {
            it.commit(1.0);
            black_box(it.sample(1, 0, 1.0));
        });
    });
    g.bench_function("interpolator_reckon", |b| {
        let mut it = Interpolator::default();
        it.add_rule("x", rule());
        it.record(1, 0, rule(), 1.0);
        it.record(1, 0, rule(), 2.0);
        it.commit(1.0);
        b.iter(|| black_box(it.reckon(1, 0, 1.0, 0.016)));
    });
    g.bench_function("interpolator_render_time", |b| {
        let mut it = Interpolator::default();
        it.add_rule("x", rule());
        b.iter(|| black_box(it.render_time(black_box(100.0), black_box(0.1))));
    });
    g.bench_function("interpolator_has_pending_discard", |b| {
        let mut it = Interpolator::default();
        it.record(1, 0, rule(), 1.0);
        b.iter(|| {
            black_box(it.has_pending());
            it.discard_pending();
            it.record(1, 0, rule(), 1.0);
        });
    });
    g.bench_function("interpolator_remove_entity_field", |b| {
        let mut it = Interpolator::default();
        it.add_rule("x", rule());
        b.iter(|| {
            it.remove_field(1, 0);
            it.remove_entity(1);
            it.add_rule("x", rule());
        });
    });
    g.bench_function("interpolator_clear", |b| {
        b.iter_batched(
            || {
                let mut it = Interpolator::default();
                it.add_rule("x", rule());
                it
            },
            |mut it| black_box(it.clear()),
            BatchSize::SmallInput,
        );
    });

    // ─── Session phase machine ────────────────────────────────────────────────
    let policy = ReconnectPolicy { enabled: true, max_retries: 3, min_delay_ms: 100, max_delay_ms: 1_000 };
    g.bench_function("reconnect_policy_delay_ms", |b| {
        b.iter(|| black_box(policy.delay_ms(black_box(2))));
    });
    g.bench_function("session_start", |b| {
        b.iter(|| {
            let mut s = Session::default();
            s.start(policy, true, 0);
        });
    });
    g.bench_function("session_set_heartbeat", |b| {
        let mut s = Session::default();
        s.start(policy, true, 0);
        b.iter(|| s.set_heartbeat(Some(Heartbeat::default())));
    });
    g.bench_function("session_heard", |b| {
        let mut s = Session::default();
        s.start(policy, true, 0);
        s.joined();
        b.iter(|| s.heard(black_box(1_000)));
    });
    g.bench_function("session_joined", |b| {
        b.iter_batched(
            || {
                let mut s = Session::default();
                s.start(policy, true, 0);
                s
            },
            |mut s| s.joined(),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("session_closed", |b| {
        b.iter_batched(
            || {
                let mut s = Session::default();
                s.start(policy, true, 0);
                s.joined();
                s
            },
            |mut s| s.closed(black_box(1000), black_box(1_000)),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("session_tick_seated", |b| {
        let mut s = Session::default();
        s.start(policy, true, 0);
        s.joined();
        b.iter(|| black_box(s.tick(black_box(1_000))));
    });
    g.bench_function("session_reconnect", |b| {
        b.iter_batched(
            || {
                let mut s = Session::default();
                s.start(policy, true, 0);
                s.joined();
                s.closed(1000, 1_000);
                s
            },
            |mut s| black_box(s.reconnect(black_box(1_100))),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("session_leave", |b| {
        b.iter_batched(
            || {
                let mut s = Session::default();
                s.start(policy, true, 0);
                s.joined();
                s
            },
            |mut s| s.leave(black_box(true)),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("session_flags", |b| {
        let mut s = Session::default();
        s.start(policy, true, 0);
        s.joined();
        b.iter(|| {
            black_box(s.is_awaiting_seat());
            black_box(s.is_seated());
            black_box(s.is_holding());
            black_box(s.deadline());
        });
    });
    g.bench_function("session_hold_1kb", |b| {
        let mut s = Session::default();
        s.start(policy, true, 0);
        s.closed(1000, 1_000);
        b.iter(|| black_box(s.hold(black_box(&[0u8; 1024]))));
    });
    g.bench_function("session_peek_pop_action", |b| {
        let mut s = Session::default();
        s.start(policy, true, 0);
        s.closed(1000, 1_000);
        s.hold(&[0u8; 16]);
        s.reconnect(1_100);
        b.iter(|| {
            black_box(s.peek_action());
            black_box(s.pop_action());
        });
    });

    // ─── PredictionState ──────────────────────────────────────────────────────
    g.bench_function("prediction_state_new", |b| {
        b.iter(|| black_box(PredictionState::new()));
    });
    g.bench_function("prediction_push_and_predict", |b| {
        let mut p = PredictionState::new();
        b.iter(|| p.push_and_predict(black_box(1), 1.0, 0.0, 0.0, 0.016));
    });
    g.bench_function("prediction_reconcile", |b| {
        let mut p = PredictionState::new();
        for i in 0..10u32 {
            p.push_and_predict(i, 1.0, 0.0, 0.0, 0.016);
        }
        b.iter(|| p.reconcile(black_box(8), black_box(9.0), 0.0, 0.0));
    });
    g.bench_function("prediction_smooth_visual", |b| {
        let mut p = PredictionState::new();
        p.push_and_predict(1, 1.0, 0.0, 0.0, 0.016);
        b.iter(|| p.smooth_visual(black_box(0.016), black_box(10.0)));
    });

    // ─── InterpBuffer ─────────────────────────────────────────────────────────
    let mut ib = InterpBuffer::default();
    for i in 0..32 {
        ib.push_snapshot(1, 100 + i * 16, i as f32, 0.0, 0.0);
    }
    g.bench_function("interp_buffer_push_snapshot", |b| {
        b.iter(|| ib.push_snapshot(1, 100, black_box(1.0), 0.0, 0.0));
    });
    g.bench_function("interp_buffer_sample", |b| {
        b.iter(|| black_box(ib.sample(1, black_box(104.0))));
    });
    g.bench_function("interp_buffer_sample_reckoned", |b| {
        b.iter(|| black_box(ib.sample_reckoned(1, black_box(104.0), black_box(0.016))));
    });
    g.bench_function("interp_buffer_remove", |b| {
        b.iter(|| ib.remove(black_box(1)));
    });

    // ─── Predictor ────────────────────────────────────────────────────────────
    g.bench_function("predictor_new_3_fields", |b| {
        b.iter(|| {
            black_box(Predictor::new(
                1,
                vec![("x".into(), rule()), ("y".into(), rule()), ("yaw".into(), angle_rule())],
            ))
        });
    });
    g.bench_function("predictor_add_field", |b| {
        let mut p = Predictor::new(1, vec![]);
        b.iter(|| p.add_field("x".into(), rule()));
    });
    g.bench_function("predictor_field_names", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule()), ("y".into(), rule()), ("yaw".into(), angle_rule())]);
        b.iter(|| black_box(p.field_names().count()));
    });
    g.bench_function("predictor_capture", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule()), ("y".into(), rule()), ("yaw".into(), angle_rule())]);
        b.iter(|| p.capture(black_box(&[1.0, 2.0, 3.0])));
    });
    g.bench_function("predictor_server_predicted", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule())]);
        p.capture(&[1.0]);
        b.iter(|| {
            black_box(p.server());
            black_box(p.predicted());
        });
    });
    g.bench_function("predictor_advance", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule())]);
        p.capture(&[1.0]);
        b.iter(|| p.advance(black_box(&[2.0])));
    });
    g.bench_function("predictor_correct", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule())]);
        p.capture(&[1.0]);
        b.iter(|| p.correct(black_box(&[2.0])));
    });
    g.bench_function("predictor_view", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule())]);
        p.capture(&[1.0]);
        let mut out = Vec::with_capacity(1);
        b.iter(|| {
            p.view(black_box(0.016), black_box(60.0), &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("predictor_view_between", |b| {
        let mut p = Predictor::new(1, vec![("x".into(), rule())]);
        p.capture(&[1.0]);
        let mut out = Vec::with_capacity(1);
        b.iter(|| {
            p.view_between(black_box(0.016), black_box(60.0), black_box(0.5), &mut out);
            black_box(out.len());
        });
    });

    // ─── PredictedEventStore ──────────────────────────────────────────────────
    g.bench_function("predicted_events_new", |b| {
        b.iter(|| black_box(PredictedEventStore::new()));
    });
    g.bench_function("predicted_events_predict", |b| {
        let mut s = PredictedEventStore::new();
        b.iter(|| {
            let ok = s.predict(1, black_box(1), None, 16, black_box(0.0), None);
            s.clear();
            ok
        });
    });
    g.bench_function("predicted_events_confirm", |b| {
        let mut s = PredictedEventStore::new();
        s.predict(1, 1, None, 16, 0.0, None);
        b.iter(|| black_box(s.confirm(black_box(1), black_box(1))));
    });
    g.bench_function("predicted_events_confirm_oldest", |b| {
        let mut s = PredictedEventStore::new();
        s.predict(1, 1, None, 16, 0.0, None);
        b.iter(|| black_box(s.confirm_oldest(black_box(1))));
    });
    g.bench_function("predicted_events_reject", |b| {
        let mut s = PredictedEventStore::new();
        s.predict(1, 1, None, 16, 0.0, None);
        b.iter(|| black_box(s.reject(black_box(1), black_box(1))));
    });
    g.bench_function("predicted_events_on_ack", |b| {
        let mut s = PredictedEventStore::new();
        s.predict(1, 1, Some(1), 16, 0.0, None);
        let mut out = Vec::new();
        b.iter(|| black_box(s.on_ack(black_box(2), &mut out)));
    });
    g.bench_function("predicted_events_tick", |b| {
        let mut s = PredictedEventStore::new();
        s.predict(1, 1, None, 16, 0.0, None);
        let mut out = Vec::new();
        b.iter(|| black_box(s.tick(black_box(10.0), &mut out)));
    });
    g.bench_function("predicted_events_has_has_channel", |b| {
        let s = PredictedEventStore::new();
        b.iter(|| {
            black_box(s.has(1, 1));
            black_box(s.has_channel(1));
        });
    });
    g.bench_function("predicted_events_len_is_empty", |b| {
        let s = PredictedEventStore::new();
        b.iter(|| {
            black_box(s.len());
            black_box(s.is_empty());
        });
    });
    g.bench_function("predicted_events_clear_10", |b| {
        b.iter_batched(
            || {
                let mut st = PredictedEventStore::new();
                for i in 0..10u64 {
                    st.predict(1, i, None, 16, 0.0, None);
                }
                st
            },
            |mut st| black_box(st.clear()),
            BatchSize::SmallInput,
        );
    });

    // ─── SpawnStore ───────────────────────────────────────────────────────────
    g.bench_function("spawn_store_new", |b| {
        b.iter(|| black_box(SpawnStore::new()));
    });
    g.bench_function("spawn_store_spawn", |b| {
        let mut st = SpawnStore::new();
        b.iter(|| {
            st.spawn(black_box(7), black_box(1), 0.0, None, [0.0; 3], [0.0; 3]);
            st.clear();
        });
    });
    g.bench_function("spawn_store_confirm_fifo", |b| {
        let mut st = SpawnStore::new();
        st.spawn(7, 1, 0.0, None, [0.0; 3], [0.0; 3]);
        b.iter(|| black_box(st.confirm_fifo(Some(black_box(77)), black_box(1), None)));
    });
    g.bench_function("spawn_store_confirm_by_token", |b| {
        let mut st = SpawnStore::new();
        st.spawn(7, 1, 0.0, None, [0.0; 3], [0.0; 3]);
        b.iter(|| black_box(st.confirm_by_token(black_box(1), black_box(1), None)));
    });
    g.bench_function("spawn_store_on_server_removed", |b| {
        let mut st = SpawnStore::new();
        st.spawn(7, 1, 0.0, None, [0.0; 3], [0.0; 3]);
        let _ = st.confirm_fifo(Some(77), 1, None);
        b.iter(|| black_box(st.on_server_removed(black_box(77))));
    });
    g.bench_function("spawn_store_tick_8", |b| {
        let mut st = SpawnStore::new();
        for i in 0..8u64 {
            st.spawn(7, i, 0.0, None, [0.0; 3], [1.0; 3]);
        }
        let mut rejected = Vec::new();
        b.iter(|| black_box(st.tick(black_box(16.0), 0.016, &mut rejected)));
    });
    g.bench_function("spawn_store_get_get_by_server", |b| {
        let mut st = SpawnStore::new();
        let local = st.spawn(7, 1, 0.0, None, [0.0; 3], [0.0; 3]);
        let _ = st.confirm_fifo(Some(77), local as i32, None);
        b.iter(|| {
            black_box(st.get(local));
            black_box(st.get_by_server(77));
        });
    });
    g.bench_function("spawn_store_pending_len_is_empty", |b| {
        let st = SpawnStore::new();
        b.iter(|| {
            black_box(st.pending_count());
            black_box(st.len());
            black_box(st.is_empty());
        });
    });
    g.bench_function("spawn_store_clear_8", |b| {
        b.iter_batched(
            || {
                let mut st = SpawnStore::new();
                for i in 0..8u64 {
                    st.spawn(7, i, 0.0, None, [0.0; 3], [0.0; 3]);
                }
                st
            },
            |mut st| black_box(st.clear()),
            BatchSize::SmallInput,
        );
    });

    // ─── SimReconciler ────────────────────────────────────────────────────────
    g.bench_function("sim_reconciler_new", |b| {
        b.iter(|| black_box(SimReconciler::new()));
    });
    g.bench_function("sim_reconciler_bind", |b| {
        let mut s = SimReconciler::new();
        b.iter(|| s.bind(black_box(1), black_box("x"), rule()));
    });
    g.bench_function("sim_reconciler_clear_bindings", |b| {
        let mut s = SimReconciler::new();
        s.bind(1, "x", rule());
        b.iter(|| s.clear_bindings());
    });
    g.bench_function("sim_reconciler_bindings", |b| {
        let mut s = SimReconciler::new();
        s.bind(1, "x", rule());
        b.iter(|| black_box(s.bindings()));
    });
    g.bench_function("sim_reconciler_capture_server_predicted", |b| {
        let mut s = SimReconciler::new();
        s.bind(1, "x", rule());
        b.iter(|| {
            s.capture(black_box(&[1.0]));
            black_box(s.server());
            black_box(s.predicted());
        });
    });
    g.bench_function("sim_reconciler_advance_correct", |b| {
        let mut s = SimReconciler::new();
        s.bind(1, "x", rule());
        s.capture(&[1.0]);
        b.iter(|| {
            s.advance(black_box(&[2.0]));
            s.correct(black_box(&[2.0]));
        });
    });
    g.bench_function("sim_reconciler_reconcile_world", |b| {
        let mut s = SimReconciler::new();
        s.bind(1, "x", rule());
        s.capture(&[1.0]);
        let mut world: f32 = 0.0;
        b.iter(|| {
            black_box(s.reconcile_world(
                &mut world,
                |pose, w| *w = pose[0],
                |w, cmd| *w += cmd[0] as f32,
                |w, out| out.push(*w),
                std::iter::empty(),
            ));
        });
    });
    g.bench_function("sim_reconciler_view", |b| {
        let mut s = SimReconciler::new();
        s.bind(1, "x", rule());
        s.capture(&[1.0]);
        let mut out = Vec::with_capacity(1);
        b.iter(|| black_box(s.view(black_box(0.016), black_box(60.0), &mut out)));
    });

    // ─── Matchmake path helpers ───────────────────────────────────────────────
    g.bench_function("matchmake_path", |b| {
        b.iter(|| black_box(matchmake_path(black_box("pvp"), black_box("arena 1"))));
    });
    g.bench_function("rooms_path", |b| {
        b.iter(|| black_box(rooms_path(black_box("pvp"))));
    });
    g.bench_function("seat_url", |b| {
        b.iter(|| black_box(seat_url(black_box("cyg.example"), black_box(9000), black_box("/seat"), black_box("tok"))));
    });
    g.bench_function("reconnect_room_id", |b| {
        b.iter(|| black_box(reconnect_room_id(black_box("tok"))));
    });

    g.finish();
}

criterion_group!(benches, bench_client_types);
criterion_main!(benches);
