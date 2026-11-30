//! Benchmarks for `engine-wasm`: WasmRuntime/WasmRoom (wasmtime-backed) and the host-side
//! `HostState`/`SyncState` structures (benchable without wasmtime).
//!
//! Benched:
//! - WasmRuntime: getters (webhooks_enabled/max_memory_bytes/features/rewind_history_ticks),
//!   room_meta/all_room_metas, get_module/get_pre_instance, serialize_module, tick_epoch.
//! - WasmRoom: instantiate (full cranelift-free linker path), instantiate_pre, call_on_create/
//!   auth/join/tick/input/command/webhook/leave/drop/reconnect/dispose, set_room_info,
//!   set_join_data, set_server_time/set_reported_view_delay/set_peer_rtt, schema_descriptor,
//!   take_schema_update, state_snapshot (populated SyncState via host_mut), forget_player,
//!   collect_garbage, snapshot_memory (64KB LZ4), take_* outbound accessors.
//! - HostState (no wasmtime): new/with_memory_limit/with_features, push_delta, rewind_ms,
//!   seen_tick.
//! - SyncState (no wasmtime): is_empty, set_field (100 entities), interest_set/observe/budget,
//!   configure_interest, declare_map, map_set/map_remove, array_set/array_truncate, set_root,
//!   view_add/view_remove/view_has, forget_player.
//!
//! SKIPPED (with reason):
//! - `WasmRuntime::compile_and_cache` as a measured bench: one-time cranelift compile
//!   (seconds); used as fixture setup instead. `compile_or_load_cached` touches the
//!   filesystem cache dir. `load_precompiled` is `unsafe` + version-pinned serialization.
//! - `MioWsConn`/TLS paths and real socket handshakes: live connections required.
//! - `register_core_host` (Linker registration): one-time setup cost, measured implicitly
//!   through `WasmRuntime::new` fixtures.
//! - Guest-side trait contract (`GameRoom`/`Room`): exercised via the exported WAT entrypoints
//!   benched below.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_config::GameConfig;
use engine_wasm::state::OutboundDelta;
use engine_wasm::sync::{EntityVal, SyncState};
use engine_wasm::{HostState, WasmRoom, WasmRuntime};

fn bench_wasm(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_wasm");
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    let wat = r#"
        (module
            (memory (export "memory") 1)
            (func (export "alloc") (param i32) (result i32)
                (i32.const 1024)
            )
            (func (export "on_create"))
            (func (export "on_auth") (param i32) (result i32) (i32.const 1))
            (func (export "on_join") (param i32))
            (func (export "on_tick") (param i32 f32))
            (func (export "on_input") (param i32 i32 i32))
            (func (export "on_command") (param i32 i32 i32 f32))
            (func (export "on_webhook") (param i32 i32 i32 i32))
            (func (export "on_leave") (param i32 i32))
            (func (export "on_drop") (param i32))
            (func (export "on_reconnect") (param i32))
            (func (export "on_dispose"))
            (func (export "__collect"))
        )
    "#;
    rt.compile_and_cache("bench", wat.as_bytes()).unwrap();
    let pre = rt.get_pre_instance("bench").unwrap();
    let mut room = WasmRoom::instantiate_pre(&rt, &pre, "bench-room", 1, 4).unwrap();

    // ─── WasmRuntime API ──────────────────────────────────────────────────────
    g.bench_function("runtime_webhooks_enabled", |b| {
        b.iter(|| black_box(rt.webhooks_enabled()));
    });
    g.bench_function("runtime_max_memory_bytes", |b| {
        b.iter(|| black_box(rt.max_memory_bytes()));
    });
    g.bench_function("runtime_features", |b| {
        b.iter(|| black_box(rt.features()));
    });
    g.bench_function("runtime_rewind_history_ticks", |b| {
        b.iter(|| black_box(rt.rewind_history_ticks()));
    });
    g.bench_function("runtime_room_meta", |b| {
        b.iter(|| black_box(rt.room_meta("bench")));
    });
    g.bench_function("runtime_all_room_metas", |b| {
        b.iter(|| black_box(rt.all_room_metas()));
    });
    g.bench_function("runtime_get_module", |b| {
        b.iter(|| black_box(rt.get_module("bench")));
    });
    g.bench_function("runtime_get_pre_instance", |b| {
        b.iter(|| black_box(rt.get_pre_instance("bench")));
    });
    g.bench_function("runtime_serialize_module", |b| {
        b.iter(|| black_box(rt.serialize_module("bench").unwrap()));
    });
    g.bench_function("runtime_tick_epoch", |b| {
        b.iter(|| rt.tick_epoch());
    });

    // ─── Instantiation ────────────────────────────────────────────────────────
    let module = rt.get_module("bench").unwrap();
    g.bench_function("instantiate_full", |b| {
        b.iter_batched(
            || (),
            |_| black_box(WasmRoom::instantiate(&rt, &module, "r", 1, 4).unwrap()),
            BatchSize::PerIteration,
        );
    });
    g.bench_function("instantiate_pre_room", |b| {
        b.iter(|| black_box(WasmRoom::instantiate_pre(&rt, &pre, "r", 1, 4).unwrap()));
    });

    // ─── Guest lifecycle calls ────────────────────────────────────────────────
    g.bench_function("on_create", |b| {
        b.iter(|| room.call_on_create().unwrap());
    });
    g.bench_function("on_auth", |b| {
        b.iter(|| black_box(room.call_on_auth(black_box(1)).unwrap()));
    });
    g.bench_function("on_join", |b| {
        b.iter(|| room.call_on_join(black_box(1)).unwrap());
    });
    g.bench_function("on_tick_noop", |b| {
        b.iter(|| room.call_on_tick(black_box(1), black_box(0.05)).unwrap());
    });
    g.bench_function("on_input_20b", |b| {
        b.iter(|| room.call_on_input(1, black_box(&[1u8; 20])).unwrap());
    });
    g.bench_function("on_command_20b", |b| {
        b.iter(|| {
            room.call_on_command(1, black_box(7), black_box(&[2u8; 20]), black_box(0.0))
                .unwrap()
        });
    });
    g.bench_function("on_webhook_64b", |b| {
        b.iter(|| {
            room.call_on_webhook(1, black_box(200), black_box(&[3u8; 64]))
                .unwrap()
        });
    });
    g.bench_function("on_leave", |b| {
        b.iter(|| room.call_on_leave(black_box(1), black_box(true)).unwrap());
    });
    g.bench_function("on_drop", |b| {
        b.iter(|| room.call_on_drop(black_box(1)).unwrap());
    });
    g.bench_function("on_reconnect", |b| {
        b.iter(|| room.call_on_reconnect(black_box(1)).unwrap());
    });
    g.bench_function("on_dispose_fresh_room", |b| {
        b.iter_batched(
            || WasmRoom::instantiate_pre(&rt, &pre, "r", 1, 4).unwrap(),
            |mut r| black_box(r.call_on_dispose().unwrap()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("collect_garbage", |b| {
        b.iter(|| room.collect_garbage().unwrap());
    });

    // ─── Room metadata / callbacks ────────────────────────────────────────────
    g.bench_function("set_room_info", |b| {
        b.iter(|| room.set_room_info(black_box("lobby"), black_box(Some(r#"{"a":1}"#))));
    });
    g.bench_function("set_join_data", |b| {
        b.iter(|| room.set_join_data(1, black_box(r#"{"elo":1500}"#)));
    });
    g.bench_function("set_server_time", |b| {
        b.iter(|| room.set_server_time(black_box(1), black_box(123_456)));
    });
    g.bench_function("set_reported_view_delay", |b| {
        b.iter(|| room.set_reported_view_delay(1, black_box(50.0)));
    });
    g.bench_function("set_peer_rtt", |b| {
        b.iter(|| room.set_peer_rtt(1, black_box(45.0), black_box(3.0)));
    });
    g.bench_function("schema_descriptor", |b| {
        b.iter(|| black_box(room.schema_descriptor()));
    });
    g.bench_function("take_schema_update_empty", |b| {
        b.iter(|| black_box(room.take_schema_update()));
    });
    g.bench_function("take_listing_change_empty", |b| {
        b.iter(|| black_box(room.take_listing_change()));
    });
    g.bench_function("take_webhooks_empty", |b| {
        b.iter(|| black_box(room.take_webhooks()));
    });
    g.bench_function("take_reconnect_window_empty", |b| {
        b.iter(|| black_box(room.take_reconnect_window(1)));
    });
    g.bench_function("take_lock_change_empty", |b| {
        b.iter(|| black_box(room.take_lock_change()));
    });
    g.bench_function("take_max_clients_change_empty", |b| {
        b.iter(|| black_box(room.take_max_clients_change()));
    });
    g.bench_function("take_deltas_empty", |b| {
        b.iter(|| black_box(room.take_deltas()));
    });
    g.bench_function("take_outbound_empty", |b| {
        b.iter(|| black_box(room.take_outbound()));
    });
    g.bench_function("take_kicked_empty", |b| {
        b.iter(|| black_box(room.take_kicked()));
    });
    g.bench_function("take_winner_empty", |b| {
        b.iter(|| black_box(room.take_winner()));
    });
    g.bench_function("take_voice_positions_empty", |b| {
        b.iter(|| black_box(room.take_voice_positions()));
    });
    g.bench_function("take_voice_mutes_empty", |b| {
        b.iter(|| black_box(room.take_voice_mutes()));
    });
    g.bench_function("take_voice_deafens_empty", |b| {
        b.iter(|| black_box(room.take_voice_deafens()));
    });
    g.bench_function("take_voice_peer_mutes_empty", |b| {
        b.iter(|| black_box(room.take_voice_peer_mutes()));
    });

    // ─── Synced-state snapshot (populated via host_mut) ──────────────────────
    {
        let host = room.host_mut();
        host.sync.configure_interest(16.0, 100.0);
        host.sync.interest_observe(1, 0.0, 0.0, 100.0);
        for e in 0..64i32 {
            let x = (e % 8) as f32 * 10.0;
            let y = (e / 8) as f32 * 10.0;
            host.sync.interest_set(e + 1, x, y);
            host.sync.set_field(e + 1, 0, false, false, EntityVal::I32(100));
            host.sync.set_field(e + 1, 1, false, false, EntityVal::F32(x));
            host.sync.set_field(e + 1, 2, false, false, EntityVal::Str("bench".into()));
        }
    }
    g.bench_function("state_snapshot_64_entities", |b| {
        b.iter(|| black_box(room.state_snapshot(1)));
    });
    g.bench_function("forget_player", |b| {
        // view_add before every forget so the removal path always has work.
        room.host_mut().sync.view_add(1, 1);
        b.iter(|| {
            room.host_mut().sync.forget_player(1);
            room.host_mut().sync.view_add(1, 1);
        });
    });

    // Full 64KB linear memory LZ4 snapshot
    g.bench_function("snapshot_memory_64kb_lz4", |b| {
        b.iter(|| black_box(room.snapshot_memory()));
    });

    g.finish();
}

/// Host-side state benches that need **no wasmtime**: `HostState` and `SyncState` are plain
/// structs the engine manipulates directly (guest-independent hot paths).
fn bench_wasm_host_state(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_wasm_host_state");

    g.bench_function("host_state_new", |b| {
        b.iter(|| black_box(HostState::new("bench-room", 1)));
    });
    g.bench_function("host_state_with_memory_limit", |b| {
        b.iter(|| black_box(HostState::with_memory_limit("bench-room", 1, 64 * 1024 * 1024)));
    });
    g.bench_function("host_state_with_features", |b| {
        b.iter(|| {
            black_box(HostState::with_features(
                "bench-room",
                1,
                64 * 1024 * 1024,
                engine_config::FeaturesConfig::default(),
                64,
            ))
        });
    });

    let mut host = HostState::new("bench-room", 1);
    g.bench_function("push_delta_unreliable_512b", |b| {
        b.iter(|| {
            host.push_delta(OutboundDelta {
                target_player: Some(1),
                except_player: None,
                reliable: false,
                data: vec![0u8; 512],
            });
        });
    });
    g.bench_function("rewind_ms_empty", |b| {
        b.iter(|| black_box(host.rewind_ms(1)));
    });
    g.bench_function("seen_tick_empty", |b| {
        b.iter(|| black_box(host.seen_tick(1)));
    });

    // ─── SyncState mutators ───────────────────────────────────────────────────
    let mut sync = SyncState::default();
    g.bench_function("sync_is_empty", |b| {
        b.iter(|| black_box(sync.is_empty()));
    });
    g.bench_function("sync_set_field_100", |b| {
        let mut v = 0i32;
        b.iter(|| {
            v = v.wrapping_add(1);
            for e in 0..100i32 {
                sync.set_field(e, 0, false, false, EntityVal::I32(v));
            }
        });
    });
    g.bench_function("sync_interest_set_64", |b| {
        b.iter(|| {
            for e in 0..64i32 {
                let x = (e % 8) as f32 * 10.0;
                let y = (e / 8) as f32 * 10.0;
                sync.interest_set(e + 1, x, y);
            }
        });
    });
    g.bench_function("sync_interest_observe", |b| {
        b.iter(|| sync.interest_observe(1, 0.0, 0.0, 100.0));
    });
    g.bench_function("sync_interest_budget", |b| {
        b.iter(|| sync.interest_budget(8192));
    });
    g.bench_function("sync_configure_interest", |b| {
        b.iter(|| sync.configure_interest(16.0, 100.0));
    });
    g.bench_function("sync_declare_map", |b| {
        b.iter(|| sync.declare_map(1));
    });
    g.bench_function("sync_map_set", |b| {
        b.iter(|| sync.map_set(1, "bench-key".into(), EntityVal::I32(1)));
    });
    g.bench_function("sync_map_remove", |b| {
        b.iter(|| sync.map_remove(1, "bench-key"));
    });
    g.bench_function("sync_array_set", |b| {
        b.iter(|| sync.array_set(1, 0, EntityVal::I32(1)));
    });
    g.bench_function("sync_array_truncate", |b| {
        b.iter(|| sync.array_truncate(1, 0));
    });
    g.bench_function("sync_set_root", |b| {
        b.iter(|| sync.set_root(1));
    });
    g.bench_function("sync_view_add_remove_pair", |b| {
        b.iter(|| {
            sync.view_add(1, 1);
            sync.view_remove(1, 1);
        });
    });
    g.bench_function("sync_view_has", |b| {
        sync.view_add(1, 1);
        b.iter(|| black_box(sync.view_has(1, 1)));
    });
    g.bench_function("sync_forget_player", |b| {
        // Re-add the view row before every forget so the removal path always has work.
        b.iter(|| {
            sync.view_add(1, 1);
            sync.forget_player(1);
        });
    });
    g.finish();
}

criterion_group!(benches, bench_wasm, bench_wasm_host_state);
criterion_main!(benches);
