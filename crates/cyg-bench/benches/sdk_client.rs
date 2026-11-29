//! Benchmarks for `cyg-client` `ClientState`: encode/decode, queries, events, session, clock,
//! smoothing, commands, prediction/rollback, sim-reconciliation, and change tracking.
//!
//! SKIPPED (with reason):
//! - `connect_udp/join_udp/join_udp_secure/join_ws/disconnect/poll_net/send_*_net` and the
//!   `UdpTransport`/`WsTransport` types: real network transports (sockets, handshakes).
//! - `server_time_now/render_time_now`: semantically tied to wall-clock `Instant` epoch.
//! - `trust_certificate`: needs a DER certificate fixture.
//! - FFI wrappers: benched separately in `client_ffi.rs`.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use cyg_client::ClientState;
use cyg_client::ffi::{
    cyg_client_alloc, cyg_client_dealloc, cyg_client_feed_packet, cyg_client_free, cyg_client_new,
};
use cyg_client::interpolation::{Blend, FieldRule};

fn bench_sdk(c: &mut Criterion) {
    let mut g = c.benchmark_group("cyg_client");
    let mut client = ClientState::new();
    let payload = [42u8; 20];

    // 1. Encode player input frame
    g.bench_function("encode_input", |b| {
        b.iter(|| black_box(client.encode_input(false, 100, black_box(&payload))));
    });

    // 2. Encode 64B Opus voice frame
    let opus = [0xAAu8; 64];
    g.bench_function("encode_voice_64b", |b| {
        b.iter(|| black_box(client.encode_voice(black_box(&opus))));
    });

    // 3. Encode custom message
    g.bench_function("encode_message", |b| {
        b.iter(|| black_box(client.encode_message(black_box("chat"), black_box(b"hello world"))));
    });

    // 4. Feed incoming packet + pop event
    let msg_pkt = client.encode_message("chat", b"hello world");
    g.bench_function("feed_packet_and_pop", |b| {
        b.iter(|| {
            client.feed_packet(black_box(&msg_pkt));
            while client.pop_event().is_some() {}
        });
    });

    // 5. Entity lookup (get_f32)
    g.bench_function("get_f32_lookup", |b| {
        b.iter(|| black_box(client.get_f32(black_box(1), black_box("x"))));
    });

    // 6. FFI C-ABI alloc + dealloc (64B)
    g.bench_function("ffi_alloc_dealloc_64b", |b| {
        b.iter(|| unsafe {
            let p = cyg_client_alloc(64);
            cyg_client_dealloc(p, 64);
        });
    });

    // 7. FFI C-ABI feed_packet
    let ffi_c = cyg_client_new();
    g.bench_function("ffi_feed_packet", |b| {
        b.iter(|| unsafe {
            cyg_client_feed_packet(ffi_c, msg_pkt.as_ptr(), msg_pkt.len() as i32);
        });
    });
    unsafe { cyg_client_free(ffi_c) };

    g.finish();
}


// ─── ClientState subsystem benches ───────────────────────────────────────────
fn seed_state(n: usize) -> ClientState {
    let mut st = ClientState::new();
    let mut schema = vec![1u8]; // TAG_SCHEMA
    schema.extend_from_slice(b"0:2:x,1:1:hp,2:4:name");
    st.feed_packet(&schema);
    let mut pkt = Vec::with_capacity(n * 3 * 16);
    for e in 0..n {
        let id = e as i32;
        pkt.push(2u8); // TAG_STATE
        pkt.push(1u8); // OP_UPSERT
        pkt.extend_from_slice(&id.to_le_bytes());
        pkt.push(0); pkt.push(2u8); pkt.extend_from_slice(&(e as f32).to_le_bytes());
        pkt.push(2u8); pkt.push(1u8);
        pkt.extend_from_slice(&id.to_le_bytes());
        pkt.push(1); pkt.push(1u8); pkt.extend_from_slice(&100i32.to_le_bytes());
    }
    st.feed_packet(&pkt);
    st
}

fn linear() -> FieldRule {
    FieldRule { blend: Blend::Linear, snap: 10.0 }
}

fn bench_client_state_subsystems(c: &mut Criterion) {
    let mut g = c.benchmark_group("cyg_client");

    // ─── Encode ───────────────────────────────────────────────────────────────
    g.bench_function("encode_frame_20b", |b| {
        b.iter(|| black_box(ClientState::encode_frame(1, 0, 1, 100, &[42u8; 20])));
    });
    let mut st = ClientState::new();
    g.bench_function("encode_join_16b_token", |b| {
        b.iter(|| black_box(st.encode_join("seat-token-abc123")));
    });
    g.bench_function("encode_ping", |b| {
        b.iter(|| black_box(st.encode_ping(42)));
    });
    g.bench_function("encode_leave", |b| {
        b.iter(|| black_box(st.encode_leave()));
    });

    // ─── Decode ───────────────────────────────────────────────────────────────
    let mut decoded = seed_state(100);
    let state_frame = {
        let mut pkt = Vec::new();
        pkt.push(2u8); pkt.push(1u8);
        pkt.extend_from_slice(&5i32.to_le_bytes());
        pkt.push(0); pkt.push(2u8); pkt.extend_from_slice(&9.9f32.to_le_bytes());
        pkt
    };
    g.bench_function("feed_packet_upsert_1f", |b| {
        b.iter(|| decoded.feed_packet(black_box(&state_frame)));
    });
    let datagram = ClientState::encode_frame(1, 0, 1, 100, &state_frame);
    g.bench_function("feed_datagram_framed_1f", |b| {
        b.iter(|| decoded.feed_datagram(black_box(&datagram), black_box(1000)));
    });

    // ─── Query ────────────────────────────────────────────────────────────────
    let state100 = seed_state(100);
    g.bench_function("query_root", |b| {
        b.iter(|| black_box(state100.root()));
    });
    g.bench_function("query_collection_miss", |b| {
        b.iter(|| black_box(state100.collection(0)));
    });
    g.bench_function("query_get_ref_miss", |b| {
        b.iter(|| black_box(state100.get_ref(1, "next")));
    });
    g.bench_function("query_collection_ids", |b| {
        b.iter(|| black_box(state100.collection_ids()));
    });
    g.bench_function("query_entity_ids_100", |b| {
        b.iter(|| black_box(state100.entity_ids()));
    });
    g.bench_function("query_entity_count_100", |b| {
        b.iter(|| black_box(state100.entity_count()));
    });
    g.bench_function("query_dump_entity", |b| {
        b.iter(|| black_box(state100.dump_entity(1)));
    });
    g.bench_function("query_dump_collection_0_100", |b| {
        b.iter(|| black_box(state100.dump_collection(0)));
    });
    g.bench_function("query_get_field_hit", |b| {
        b.iter(|| black_box(state100.get_field(1, "x")));
    });
    g.bench_function("query_get_i32_hit", |b| {
        b.iter(|| black_box(state100.get_i32(1, "hp")));
    });
    g.bench_function("query_get_bool_miss", |b| {
        b.iter(|| black_box(state100.get_bool(1, "hp")));
    });
    g.bench_function("query_get_str_miss", |b| {
        b.iter(|| black_box(state100.get_str(1, "hp")));
    });
    g.bench_function("query_schema_fields_3", |b| {
        b.iter(|| black_box(state100.schema_fields()));
    });
    g.bench_function("query_reset_state_100", |b| {
        b.iter_batched(
            || seed_state(100),
            |mut s| black_box(s.reset_state()),
            BatchSize::SmallInput,
        );
    });

    // ─── Events ───────────────────────────────────────────────────────────────
    g.bench_function("events_pending_dropped_peek_empty", |b| {
        b.iter(|| {
            black_box(state100.pending_events());
            black_box(state100.dropped_events());
            black_box(state100.peek_event());
        });
    });

    // ─── Session / connection ─────────────────────────────────────────────────
    let mut sess = ClientState::new();
    g.bench_function("session_tick", |b| {
        b.iter(|| sess.session_tick(black_box(1_000)));
    });
    let mut sess2 = ClientState::new();
    sess2.session_tick(1);
    g.bench_function("session_reconnect_idle", |b| {
        b.iter(|| black_box(sess2.session_reconnect(black_box(1_000))));
    });

    // ─── Time / clock sync ────────────────────────────────────────────────────
    let mut tim = ClientState::new();
    g.bench_function("time_set_time", |b| {
        b.iter(|| tim.set_time(black_box(100.0)));
    });
    g.bench_function("time_clock_ping", |b| {
        b.iter(|| black_box(tim.clock_ping(black_box(100.0))));
    });
    g.bench_function("time_server_time", |b| {
        b.iter(|| black_box(tim.server_time(black_box(100.0))));
    });
    g.bench_function("time_clock_round_trip", |b| {
        b.iter(|| black_box(tim.clock_round_trip()));
    });
    g.bench_function("time_state_time", |b| {
        b.iter(|| black_box(tim.state_time()));
    });

    // ─── Smoothing ────────────────────────────────────────────────────────────
    let mut smooth = seed_state(1);
    smooth.interpolate("x", linear());
    smooth.set_interpolation(100.0, 250.0);
    g.bench_function("smoothing_interpolate_bind", |b| {
        b.iter(|| smooth.interpolate(black_box("x"), black_box(linear())));
    });
    g.bench_function("smoothing_set_interpolation", |b| {
        b.iter(|| smooth.set_interpolation(black_box(100.0), black_box(250.0)));
    });
    g.bench_function("smoothing_set_curved", |b| {
        b.iter(|| smooth.set_curved_interpolation(black_box(true)));
    });
    g.bench_function("smoothing_render_time", |b| {
        b.iter(|| black_box(smooth.render_time(black_box(100.0))));
    });
    g.bench_function("smoothing_sample_f32_hit", |b| {
        b.iter(|| black_box(smooth.sample_f32(0, "x", black_box(100.0))));
    });
    g.bench_function("smoothing_reckon_f32_hit", |b| {
        b.iter(|| black_box(smooth.reckon_f32(0, "x", black_box(100.0), black_box(250.0))));
    });

    // ─── Commands ─────────────────────────────────────────────────────────────
    let mut cmd = ClientState::new();
    cmd.set_command_redundancy(2);
    g.bench_function("command_8b_redundancy2", |b| {
        b.iter(|| black_box(cmd.command(black_box(&[1u8; 8]))));
    });
    g.bench_function("command_resend_pending", |b| {
        cmd.command(&[1u8; 8]);
        b.iter(|| black_box(cmd.resend_commands(black_box(100.0))));
    });
    g.bench_function("command_set_redundancy", |b| {
        b.iter(|| cmd.set_command_redundancy(black_box(2)));
    });
    g.bench_function("command_metadata", |b| {
        cmd.command(&[1u8; 8]);
        b.iter(|| {
            black_box(cmd.last_command());
            black_box(cmd.command_ack());
            black_box(cmd.pending_commands().count());
        });
    });

    // ─── Prediction / rollback ────────────────────────────────────────────────
    let mut pred = seed_state(4);
    pred.predict(0, vec![("x".into(), linear()), ("hp".into(), linear())]);
    let mut step = |vals: &mut [f32], _cmd: &[u8]| { vals[0] += 1.0; };
    g.bench_function("prediction_predict_2_fields", |b| {
        b.iter(|| {
            pred.predict(black_box(0), vec![("x".into(), linear()), ("hp".into(), linear())]);
        });
    });
    g.bench_function("prediction_predict_field", |b| {
        b.iter(|| pred.predict_field(black_box("x"), black_box(linear())));
    });
    g.bench_function("prediction_stop_predicting", |b| {
        b.iter(|| pred.stop_predicting());
    });
    g.bench_function("prediction_server_predicted", |b| {
        b.iter(|| {
            black_box(pred.prediction_server());
            black_box(pred.predicted());
        });
    });
    g.bench_function("prediction_set_predicted", |b| {
        b.iter(|| pred.set_predicted(black_box(&[1.0])));
    });
    g.bench_function("prediction_correct", |b| {
        b.iter(|| pred.correct_prediction(black_box(&[1.0])));
    });
    g.bench_function("prediction_view", |b| {
        let mut out = Vec::with_capacity(2);
        b.iter(|| {
            pred.prediction_view(black_box(0.016), black_box(60.0), &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("prediction_view_between", |b| {
        let mut out = Vec::with_capacity(2);
        b.iter(|| {
            pred.prediction_view_between(black_box(0.016), black_box(60.0), black_box(0.5), &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("prediction_replay", |b| {
        let mut vals = vec![0.0f32; 2];
        b.iter(|| pred.replay_prediction(&mut step));
        black_box(&mut vals);
    });
    g.bench_function("prediction_predicted_command", |b| {
        b.iter(|| black_box(pred.predicted_command(black_box(&[1u8; 4]), &mut step)));
    });
    g.bench_function("prediction_predicted_view", |b| {
        let mut out = Vec::with_capacity(2);
        b.iter(|| {
            pred.predicted_view(black_box(0.016), black_box(60.0), &mut step, &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("prediction_spawn_predict", |b| {
        b.iter(|| {
            let _ = pred.spawn_predict(black_box(7), black_box(1), [0.0; 3], [0.0; 3]);
        });
    });
    g.bench_function("prediction_confirm_spawn_fifo", |b| {
        b.iter_batched(
            || {
                let mut s = seed_state(4);
                let local = s.spawn_predict(7, 1, [0.0; 3], [0.0; 3]);
                (s, local)
            },
            |(mut s, local)| black_box(s.confirm_spawn_fifo(Some(7), local as i32, None)),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("prediction_confirm_spawn_token", |b| {
        b.iter_batched(
            || {
                let mut s = seed_state(4);
                s.spawn_predict(7, 1, [0.0; 3], [0.0; 3]);
                s
            },
            |mut s| black_box(s.confirm_spawn_token(black_box(1), black_box(1), None)),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("prediction_tick_spawns_8", |b| {
        let mut s = seed_state(4);
        for i in 0..8u64 {
            s.spawn_predict(7, i, [0.0; 3], [1.0; 3]);
        }
        b.iter(|| s.tick_spawns(black_box(16.0), 0.016));
    });
    g.bench_function("prediction_spawn_metadata", |b| {
        let mut s = seed_state(4);
        let local = s.spawn_predict(7, 1, [0.0; 3], [0.0; 3]);
        let _ = s.confirm_spawn_fifo(Some(7), local as i32, None);
        b.iter(|| {
            black_box(s.spawn_entry(local));
            black_box(s.spawn_by_server(local as i32));
            black_box(s.spawn_count());
        });
    });
    g.bench_function("prediction_predict_event", |b| {
        let mut s = seed_state(4);
        b.iter(|| black_box(s.predict_event(black_box(1), black_box(1), black_box(false), black_box(16))));
    });
    g.bench_function("prediction_confirm_reject_event", |b| {
        let mut s = seed_state(4);
        s.predict_event(1, 1, false, 16);
        b.iter(|| {
            black_box(s.confirm_predicted_event(1, 1));
            s.predict_event(1, 2, false, 16);
            black_box(s.reject_predicted_event(1, 2));
        });
    });
    g.bench_function("prediction_confirm_channel", |b| {
        let mut s = seed_state(4);
        s.predict_event(1, 1, false, 16);
        b.iter(|| black_box(s.confirm_predicted_channel(black_box(1))));
    });
    g.bench_function("prediction_tick_events", |b| {
        let mut s = seed_state(4);
        s.predict_event(1, 1, false, 16);
        b.iter(|| s.tick_predicted_events(black_box(100.0)));
    });
    g.bench_function("prediction_has_event_channel", |b| {
        let mut s = seed_state(4);
        s.predict_event(1, 1, false, 16);
        b.iter(|| {
            black_box(s.has_predicted_event(1, 1));
            black_box(s.has_predicted_channel(1));
        });
    });
    g.bench_function("prediction_drift_drift_status", |b| {
        b.iter(|| {
            black_box(pred.drift());
            black_box(pred.drift_status(black_box(Some(10.0))));
        });
    });

    // ─── Sim reconciliation ───────────────────────────────────────────────────
    let mut sim = seed_state(4);
    sim.sim_bind(0, "x", linear());
    sim.sim_server();
    g.bench_function("sim_bind", |b| {
        b.iter(|| black_box(sim.sim_bind(black_box(0), black_box("x"), black_box(linear()))));
    });
    g.bench_function("sim_clear", |b| {
        b.iter(|| sim.sim_clear());
    });
    g.bench_function("sim_server", |b| {
        b.iter(|| black_box(sim.sim_server()));
    });
    g.bench_function("sim_correct_advance", |b| {
        b.iter(|| {
            sim.sim_correct(black_box(&[1.0]));
            sim.sim_advance(black_box(&[2.0]));
        });
    });
    g.bench_function("sim_view", |b| {
        let mut out = Vec::with_capacity(1);
        b.iter(|| {
            sim.sim_view(black_box(0.016), black_box(60.0), &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("sim_reconcile_world", |b| {
        let mut s = seed_state(4);
        s.sim_bind(0, "x", linear());
        let mut world: f32 = 0.0;
        b.iter(|| {
            black_box(s.sim_reconcile_world(
                &mut world,
                |pose, w| *w = pose[0],
                |w, cmd| *w += cmd[0] as f32,
                |w, out| out.push(*w),
            ));
        });
    });

    // ─── Change tracking ──────────────────────────────────────────────────────
    g.bench_function("changes_track_take_1f", |b| {
        b.iter(|| {
            let mut s = seed_state(4);
            s.track_changes();
            let mut pkt = Vec::new();
            pkt.push(2u8); pkt.push(1u8);
            pkt.extend_from_slice(&0i32.to_le_bytes());
            pkt.push(0); pkt.push(2u8); pkt.extend_from_slice(&5.0f32.to_le_bytes());
            s.feed_packet(&pkt);
            black_box(s.take_changes());
        });
    });
    g.bench_function("changes_begin_resync", |b| {
        let mut s = seed_state(4);
        s.track_changes();
        b.iter(|| s.begin_resync());
    });

    g.finish();
}

criterion_group!(benches, bench_sdk, bench_client_state_subsystems);
criterion_main!(benches);
