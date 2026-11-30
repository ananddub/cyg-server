//! Benchmarks for `engine-sdk` public API surface.
//!
//! Benched: MapTracker/StateTracker (take_split/flush/flush_with_view/snapshot/send_snapshot*),
//! typed sends, schema descriptor, RoomClock (tick + scheduler API), envelope encode/decode,
//! collections (Nested/ArraySchema/MapSchema), field registry, sdk StateView, Private/PrivateMap,
//! PluginSet dispatch, LobbyRoom/QueueRoom plugins, message registry, JoinOptions parse,
//! NetCtx representative wrappers.
//!
//! SKIPPED (with reason):
//! - `abi.rs` free fns (send_to/spatial_upsert/rewind_*/voice_*/...): on native they resolve to
//!   no-op stubs — zero signal; only meaningful measured inside a real wasm guest.
//! - `ctx` thin dispatchers beyond the representative NetCtx benches: same stub story.
//! - `messages::write_dts` / `write_state_views_ts`: filesystem output.
//! - `GameRoom` trait methods: guest-facing contract, exercised via `export_game_room!` in
//!   engine-wasm benches instead.
//! - `Syncable` trait default methods: generic dispatch already measured through the tracker
//!   benches below.

use std::collections::BTreeMap;

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_sdk::collections::next_node_id;
use engine_sdk::messages::register_messages;
use engine_sdk::{
    ArraySchema, Client, Deserialize, JoinOptions, LobbyRoom, MapSchema, MapTracker, Nested,
    NetCtx, PluginSet, Private, PrivateMap, QueueRoom, RoomClock, RoomContext, RoomPlugin,
    StateSync, StateTracker, StateView, TimerId, decode_envelope, encode_message, encode_state,
    encode_state_timed, message_descriptor, schema_descriptor,
};
use serde::Serialize;

// NOTE: `state::registry` (register_fields/field_id/push_field/push_field_id) is a private
// module — not part of the public SDK API, so it has no public-API bench.

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, StateSync)]
pub struct BenchHero {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    pub name: String,
}

#[derive(Serialize, Deserialize)]
struct MoveCmd {
    dx: f32,
    dy: f32,
    buttons: u32,
}

fn bench_map_tracker_flush(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_map_tracker_64_entities");

    let mut legacy_map = MapTracker::<BenchHero>::new();
    let mut opt_map = MapTracker::<BenchHero>::new();
    for id in 0..64i32 {
        let hero = BenchHero {
            hp: 100,
            x: id as f32,
            y: id as f32 * 0.5,
            name: format!("hero-player-name-{id:03}"),
        };
        legacy_map.insert(id, hero.clone());
        opt_map.insert(id, hero);
    }
    let net = NetCtx;
    let _ = legacy_map.take_split();
    opt_map.flush(&net);

    group.bench_function("legacy_allocating_take_split", |b| {
        let mut tick = 1i32;
        b.iter(|| {
            tick = tick.wrapping_add(1);
            for id in 0..64i32 {
                if let Some(h) = legacy_map.get_mut(id) {
                    h.x = (tick + id) as f32;
                }
            }
            black_box(legacy_map.take_split());
        });
    });

    group.bench_function("optimized_zero_alloc_flush", |b| {
        let mut tick = 1i32;
        b.iter(|| {
            tick = tick.wrapping_add(1);
            for id in 0..64i32 {
                if let Some(h) = opt_map.get_mut(id) {
                    h.x = (tick + id) as f32;
                }
            }
            black_box(opt_map.flush(&net));
        });
    });

    group.finish();
}

fn bench_typed_send(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_typed_send");
    let net = NetCtx;
    let cmd = MoveCmd {
        dx: 1.0,
        dy: -0.5,
        buttons: 0b101,
    };

    group.bench_function("legacy_postcard_to_allocvec", |b| {
        b.iter(|| {
            let bytes = engine_sdk::postcard::to_allocvec(black_box(&cmd)).unwrap();
            net.msg(1, "move", &bytes);
        });
    });

    group.bench_function("optimized_stack_send_typed", |b| {
        b.iter(|| {
            net.send_typed(1, "move", black_box(&cmd));
        });
    });

    group.finish();
}

fn bench_schema_descriptor(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_schema_descriptor");
    BenchHero::register();

    let mut legacy_bt = BTreeMap::<u8, (&'static str, u8)>::new();
    for (i, (name, _)) in BenchHero::descriptor().iter().enumerate() {
        legacy_bt.insert(i as u8, (*name, 1));
    }

    group.bench_function("legacy_format_btreemap", |b| {
        b.iter(|| {
            let s = legacy_bt
                .iter()
                .map(|(id, (name, kind))| format!("{id}:{kind}:{name}"))
                .collect::<Vec<_>>()
                .join(",");
            black_box(s);
        });
    });

    group.bench_function("optimized_array_push_u8_ascii", |b| {
        b.iter(|| {
            black_box(schema_descriptor());
        });
    });

    group.finish();
}

fn bench_room_clock(c: &mut Criterion) {
    struct LegacyTimer {
        remaining_ms: f64,
        interval_ms: f64,
        hits: u64,
    }
    struct LegacyClock {
        timers: Vec<LegacyTimer>,
    }
    impl LegacyClock {
        fn tick(&mut self, dt_ms: f64) {
            for t in &mut self.timers {
                t.remaining_ms -= dt_ms;
                if t.remaining_ms <= 0.0 {
                    while t.remaining_ms <= 0.0 {
                        t.hits += 1;
                        t.remaining_ms += t.interval_ms;
                    }
                }
            }
        }
    }

    let mut group = c.benchmark_group("engine_sdk_room_clock_8_timers");
    let mut legacy = LegacyClock {
        timers: (1..=8)
            .map(|i| LegacyTimer {
                remaining_ms: (i as f64) * 1000.0,
                interval_ms: (i as f64) * 1000.0,
                hits: 0,
            })
            .collect(),
    };

    let ctx = RoomContext;
    let mut hits = 0u64;
    let mut opt = RoomClock::<u64>::new();
    for i in 1..=8 {
        opt.set_interval((i as f64) * 1000.0, |h, _| *h += 1);
    }

    group.bench_function("legacy_vec_linear_decrement_tick", |b| {
        b.iter(|| {
            legacy.tick(black_box(16.6));
            black_box(legacy.timers[0].hits);
        });
    });

    group.bench_function("optimized_smallvec_next_due_tick", |b| {
        b.iter(|| {
            opt.tick(&mut hits, &ctx, black_box(16.6));
            black_box(hits);
        });
    });

    group.finish();
}

fn bench_envelope(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_envelope");
    let state = vec![7u8; 512];
    let state_timed = encode_state_timed(1234, 56, &state);
    let message = encode_message("chat", &vec![9u8; 64]);

    group.bench_function("encode_state_512b", |b| {
        b.iter(|| black_box(encode_state(black_box(&state))));
    });
    group.bench_function("encode_state_timed_512b", |b| {
        b.iter(|| black_box(encode_state_timed(1234, 56, black_box(&state))));
    });
    group.bench_function("encode_message_64b", |b| {
        b.iter(|| black_box(encode_message("chat", black_box(&vec![9u8; 64]))));
    });
    group.bench_function("decode_envelope_state", |b| {
        b.iter(|| black_box(decode_envelope(black_box(&state)).is_some()));
    });
    group.bench_function("decode_envelope_state_timed", |b| {
        b.iter(|| black_box(decode_envelope(black_box(&state_timed)).is_some()));
    });
    group.bench_function("decode_envelope_message", |b| {
        b.iter(|| black_box(decode_envelope(black_box(&message)).is_some()));
    });
    group.finish();
}

fn bench_room_clock_api(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_room_clock_api");
    let ctx = RoomContext;

    let mut clock = RoomClock::<u64>::new();
    group.bench_function("elapsed_ms", |b| {
        b.iter(|| black_box(clock.elapsed_ms()));
    });
    group.bench_function("len_8_timers", |b| {
        b.iter(|| black_box(clock.len()));
    });
    group.bench_function("is_empty", |b| {
        b.iter(|| black_box(clock.is_empty()));
    });
    group.bench_function("set_timeout", |b| {
        b.iter_batched(
            || RoomClock::<u64>::new(),
            |mut c| {
                let _ = c.set_timeout(1000.0, |h, _| *h += 1);
                black_box(c.len());
            },
            BatchSize::SmallInput,
        );
    });
    // NOTE: cancelled timers are only pruned inside RoomClock::tick (the next due-scan), so a
    // clock that never ticks accumulates cancelled markers forever — hence a fresh clock per
    // iteration instead of a shared one (a shared clock made cancel() an O(n²) scan).
    group.bench_function("set_timeout_then_cancel", |b| {
        b.iter_batched(
            || RoomClock::<u64>::new(),
            |mut c| {
                let id = c.set_timeout(1000.0, |_, _| {});
                black_box(c.cancel(id));
            },
            BatchSize::SmallInput,
        );
    });
    group.bench_function("set_8_intervals_then_clear", |b| {
        b.iter(|| {
            for i in 1..=8 {
                clock.set_interval((i as f64) * 1000.0, |_, _| {});
            }
            clock.clear();
        });
    });
    let mut one_shot = RoomClock::<u64>::new();
    let _fire_id: TimerId = one_shot.set_timeout(0.0, |_, _| {});
    one_shot.tick(&mut 0u64, &ctx, 1.0);
    group.finish();
}

fn bench_collections(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_collections");
    // Bounds differ per type: Nested<T: StateSync> (whole structs), ArraySchema<T>/MapSchema<V>
    // take SyncField leaves (primitives/String).

    group.bench_function("next_node_id", |b| {
        b.iter(|| black_box(next_node_id()));
    });
    group.bench_function("nested_new_node_id", |b| {
        b.iter(|| {
            let n = Nested::new(BenchHero { hp: 1, x: 0.0, y: 0.0, name: "n".into() });
            black_box(n.node_id());
        });
    });

    let mut arr = ArraySchema::<i32>::new();
    for i in 0..100 {
        arr.push(i);
    }
    group.bench_function("array_push_100", |b| {
        b.iter(|| {
            let mut a = ArraySchema::<i32>::new();
            for i in 0..100 {
                a.push(i);
            }
            black_box(a.node_id());
        });
    });
    group.bench_function("array_pop_100", |b| {
        b.iter(|| {
            let mut a = ArraySchema::<i32>::new();
            for i in 0..100 {
                a.push(i);
            }
            black_box(a.pop());
        });
    });
    group.bench_function("array_get_mut_100", |b| {
        b.iter(|| {
            for idx in 0..100 {
                if let Some(v) = arr.get_mut(idx) {
                    *v += 1;
                }
            }
        });
    });
    group.bench_function("array_clear_100", |b| {
        b.iter_batched(
            || {
                let mut a = ArraySchema::<i32>::new();
                for i in 0..100 {
                    a.push(i);
                }
                a
            },
            |mut a| black_box(a.clear()),
            BatchSize::SmallInput,
        );
    });

    let mut map = MapSchema::<i32>::new();
    for i in 0..100 {
        map.insert(format!("key_{i}"), i);
    }
    group.bench_function("map_insert_existing", |b| {
        b.iter(|| black_box(map.insert("key_50", 50)));
    });
    group.bench_function("map_insert_remove_pair", |b| {
        b.iter(|| {
            map.insert("bench_tmp", 1);
            black_box(map.remove("bench_tmp"));
        });
    });
    group.bench_function("map_get_hit", |b| {
        b.iter(|| black_box(map.get("key_50")));
    });
    group.bench_function("map_get_mut_100", |b| {
        b.iter(|| {
            for i in 0..100 {
                if let Some(v) = map.get_mut(&format!("key_{i}")) {
                    *v += 1;
                }
            }
        });
    });
    group.bench_function("map_len_is_empty", |b| {
        b.iter(|| {
            black_box(map.len());
            black_box(map.is_empty());
        });
    });
    group.bench_function("map_iter_100", |b| {
        b.iter(|| black_box(map.iter().count()));
    });
    group.bench_function("map_clear_100", |b| {
        b.iter_batched(
            || {
                let mut m = MapSchema::<i32>::new();
                for i in 0..100 {
                    m.insert(format!("key_{i}"), i);
                }
                m
            },
            |mut m| black_box(m.clear()),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn bench_state_tracker(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_state_tracker");
    let net = NetCtx;
    let mut view = StateView::new();
    view.allow(Client::new(1), 0);

    let mut tracker = StateTracker::<BenchHero>::new(BenchHero::default());
    let _ = tracker.take_split();

    group.bench_function("take_split_hp_change", |b| {
        let mut hp = 100i32;
        b.iter(|| {
            hp = hp.wrapping_add(1);
            tracker.state.hp = hp;
            black_box(tracker.take_split());
        });
    });
    group.bench_function("flush_hp_change", |b| {
        let mut hp = 200i32;
        b.iter(|| {
            hp = hp.wrapping_add(1);
            tracker.state.hp = hp;
            black_box(tracker.flush(&net));
        });
    });
    group.bench_function("flush_with_view_hp_change", |b| {
        let mut hp = 300i32;
        b.iter(|| {
            hp = hp.wrapping_add(1);
            tracker.state.hp = hp;
            black_box(tracker.flush_with_view(&net, &mut view));
        });
    });
    group.bench_function("send_snapshot", |b| {
        b.iter(|| tracker.send_snapshot(&net, 1));
    });
    group.bench_function("send_snapshot_with_view", |b| {
        b.iter(|| tracker.send_snapshot_with_view(&net, 1, &view));
    });
    group.finish();
}

fn bench_map_tracker_api(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_map_tracker_api");
    let net = NetCtx;
    let mut view = StateView::new();
    view.allow(Client::new(1), 7);

    let mut map = MapTracker::<BenchHero>::new();
    for id in 0..64i32 {
        map.insert(id, BenchHero { hp: 100, x: id as f32, y: 0.0, name: format!("h{id}") });
    }
    let _ = map.take_split();

    group.bench_function("insert_remove_pair", |b| {
        b.iter(|| {
            map.insert(999, BenchHero { hp: 1, x: 0.0, y: 0.0, name: "tmp".into() });
            black_box(map.remove(999));
        });
    });
    group.bench_function("get_hit", |b| {
        b.iter(|| black_box(map.get(7)));
    });
    group.bench_function("get_mut_64", |b| {
        b.iter(|| {
            for id in 0..64i32 {
                if let Some(h) = map.get_mut(id) {
                    h.x += 1.0;
                }
            }
        });
    });
    group.bench_function("len_is_empty", |b| {
        b.iter(|| {
            black_box(map.len());
            black_box(map.is_empty());
        });
    });
    group.bench_function("take_split_into_64_hp_changes", |b| {
        let mut rel = Vec::with_capacity(4096);
        let mut unrel = Vec::with_capacity(4096);
        let mut hp = 100i32;
        b.iter(|| {
            hp = hp.wrapping_add(1);
            for id in 0..64i32 {
                if let Some(h) = map.get_mut(id) {
                    h.hp = hp;
                }
            }
            rel.clear();
            unrel.clear();
            map.take_split_into(&mut rel, &mut unrel);
            black_box(rel.len() + unrel.len());
        });
    });
    group.bench_function("snapshot_64_entities", |b| {
        b.iter(|| black_box(map.snapshot()));
    });
    group.bench_function("send_snapshot_64_entities", |b| {
        b.iter(|| map.send_snapshot(&net, 1));
    });
    group.bench_function("send_snapshot_with_view", |b| {
        b.iter(|| map.send_snapshot_with_view(&net, 1, &view));
    });
    group.finish();
}

fn bench_state_view(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_state_view");

    group.bench_function("new", |b| {
        b.iter(|| black_box(StateView::new()));
    });
    group.bench_function("allow_revoke_pair", |b| {
        let mut v = StateView::new();
        b.iter(|| {
            v.allow(Client::new(1), 42);
            black_box(v.revoke(Client::new(1), 42));
        });
    });
    group.bench_function("allow_tag_revoke_tag_pair", |b| {
        let mut v = StateView::new();
        b.iter(|| {
            v.allow_tag(Client::new(1), 42, 1);
            black_box(v.revoke_tag(Client::new(1), 42, 1));
        });
    });
    group.bench_function("has_hit", |b| {
        let mut v = StateView::new();
        v.allow(Client::new(1), 42);
        b.iter(|| black_box(v.has(Client::new(1), 42)));
    });
    group.bench_function("has_tag_hit", |b| {
        let mut v = StateView::new();
        v.allow_tag(Client::new(1), 42, 1);
        b.iter(|| black_box(v.has_tag(Client::new(1), 42, 1)));
    });
    group.bench_function("remove_client_64_entities", |b| {
        b.iter_batched(
            || {
                let mut v = StateView::new();
                for e in 0..64 {
                    v.allow(Client::new(1), e);
                }
                v
            },
            |mut v| black_box(v.remove_client(Client::new(1))),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn bench_private(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_private");
    let net = NetCtx;

    group.bench_function("private_new", |b| {
        b.iter(|| black_box(Private::new(Client::new(1), 42i32)));
    });
    group.bench_function("private_for_id", |b| {
        b.iter(|| black_box(Private::for_id(1, 42i32)));
    });
    group.bench_function("private_owner", |b| {
        let p = Private::new(Client::new(1), 42i32);
        b.iter(|| black_box(p.owner()));
    });
    group.bench_function("private_set_owner", |b| {
        let mut p = Private::new(Client::new(1), 42i32);
        b.iter(|| p.set_owner(Client::new(2)));
    });

    let mut pmap = PrivateMap::<BenchHero>::new();
    for id in 0..32i32 {
        pmap.insert(Client::new(id), BenchHero { hp: 100, x: 0.0, y: 0.0, name: format!("p{id}") });
    }
    let _ = pmap.flush(&net);
    group.bench_function("privatemap_insert_remove_pair", |b| {
        b.iter(|| {
            pmap.insert(Client::new(999), BenchHero { hp: 1, x: 0.0, y: 0.0, name: "tmp".into() });
            black_box(pmap.remove(Client::new(999)));
        });
    });
    group.bench_function("privatemap_get_hit", |b| {
        b.iter(|| black_box(pmap.get(Client::new(7))));
    });
    group.bench_function("privatemap_get_mut_32", |b| {
        b.iter(|| {
            for id in 0..32i32 {
                if let Some(h) = pmap.get_mut(Client::new(id)) {
                    h.hp += 1;
                }
            }
        });
    });
    group.bench_function("privatemap_len_is_empty", |b| {
        b.iter(|| {
            black_box(pmap.len());
            black_box(pmap.is_empty());
        });
    });
    group.bench_function("privatemap_flush_32_changes", |b| {
        b.iter(|| {
            for id in 0..32i32 {
                if let Some(h) = pmap.get_mut(Client::new(id)) {
                    h.hp += 1;
                }
            }
            black_box(pmap.flush(&net));
        });
    });
    group.bench_function("privatemap_send_snapshot_32", |b| {
        b.iter(|| pmap.send_snapshot(&net, 1));
    });
    group.finish();
}

struct CountingPlugin {
    ticks: u64,
}

impl RoomPlugin for CountingPlugin {
    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
        self.ticks += 1;
    }
    fn on_message(
        &mut self,
        _ctx: &RoomContext,
        _client: Client,
        _msg_type: &str,
        _payload: &[u8],
    ) -> bool {
        true
    }
}

fn bench_plugins(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_plugins");
    let ctx = RoomContext;

    group.bench_function("plugin_set_new_add_len", |b| {
        b.iter(|| {
            let mut set = PluginSet::new();
            set.add(CountingPlugin { ticks: 0 });
            black_box((set.len(), set.is_empty()));
        });
    });
    group.bench_function("dispatch_create", |b| {
        let mut set = PluginSet::new();
        set.add(CountingPlugin { ticks: 0 });
        b.iter(|| set.dispatch_create(&ctx));
    });
    group.bench_function("dispatch_join", |b| {
        let mut set = PluginSet::new();
        set.add(CountingPlugin { ticks: 0 });
        b.iter(|| set.dispatch_join(&ctx, Client::new(1)));
    });
    group.bench_function("dispatch_tick", |b| {
        let mut set = PluginSet::new();
        set.add(CountingPlugin { ticks: 0 });
        b.iter(|| set.dispatch_tick(&ctx, 1, 0.016));
    });
    group.bench_function("dispatch_message_consumed", |b| {
        let mut set = PluginSet::new();
        set.add(CountingPlugin { ticks: 0 });
        b.iter(|| black_box(set.dispatch_message(&ctx, Client::new(1), "move", &[1u8; 8])));
    });
    group.bench_function("dispatch_leave", |b| {
        let mut set = PluginSet::new();
        set.add(CountingPlugin { ticks: 0 });
        b.iter(|| set.dispatch_leave(&ctx, Client::new(1)));
    });
    group.bench_function("dispatch_dispose", |b| {
        let mut set = PluginSet::new();
        set.add(CountingPlugin { ticks: 0 });
        b.iter(|| set.dispatch_dispose(&ctx));
    });
    group.finish();
}

fn bench_lobby_queue(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_lobby_queue");

    let mut lobby = LobbyRoom::default();
    for i in 0..50 {
        lobby.upsert_room(format!("room-{i}"), i, 64);
    }
    let _ = lobby.encode_listings();
    group.bench_function("lobby_upsert_room_existing", |b| {
        b.iter(|| lobby.upsert_room("room-25", 10, 64));
    });
    group.bench_function("lobby_remove_room", |b| {
        b.iter(|| black_box(lobby.remove_room("bench-tmp")));
    });
    group.bench_function("lobby_encode_listings_50", |b| {
        b.iter(|| black_box(lobby.encode_listings()));
    });

    let mut queue = QueueRoom::new(8, 600);
    group.bench_function("queue_new_with_mmr", |b| {
        b.iter(|| black_box(QueueRoom::new(8, 600).with_mmr(200, 10)));
    });
    group.bench_function("queue_join8_drain", |b| {
        b.iter(|| {
            for p in 0..8 {
                queue.join_with_rating(p, 1000);
            }
            black_box(queue.drain_matches());
        });
    });
    group.finish();
}

fn bench_messages(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_messages");
    register_messages("BenchEnum", &["Move", "Shoot", "Chat"]);

    group.bench_function("register_messages_cached", |b| {
        b.iter(|| register_messages("BenchEnum", &["Move", "Shoot", "Chat"]));
    });
    group.bench_function("message_descriptor", |b| {
        b.iter(|| black_box(message_descriptor()));
    });
    group.finish();
}

fn bench_client_join_options(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_client");
    let opts = JoinOptions::from_raw(r#"{"team":"red","elo":1500,"name":"bench"}"#);

    group.bench_function("join_options_from_raw", |b| {
        b.iter(|| black_box(JoinOptions::from_raw(r#"{"team":"red","elo":1500}"#)));
    });
    group.bench_function("join_options_from_client", |b| {
        b.iter(|| black_box(JoinOptions::from_client(Client::new(1))));
    });
    group.bench_function("join_options_as_str", |b| {
        b.iter(|| black_box(opts.as_str()));
    });
    group.bench_function("join_options_is_empty", |b| {
        b.iter(|| black_box(opts.is_empty()));
    });
    group.bench_function("join_options_try_parse", |b| {
        b.iter(|| black_box(opts.try_parse::<BTreeMap<String, engine_sdk::serde_json::Value>>()));
    });
    group.bench_function("join_options_parse_default", |b| {
        b.iter(|| black_box(opts.parse::<BTreeMap<String, engine_sdk::serde_json::Value>>()));
    });
    group.finish();
}

fn bench_net_ctx(c: &mut Criterion) {
    let mut group = c.benchmark_group("engine_sdk_net_ctx");
    let net = NetCtx;
    let state = vec![3u8; 512];
    let typed = MoveCmd { dx: 1.0, dy: -0.5, buttons: 3 };

    group.bench_function("sync_512b", |b| {
        b.iter(|| net.sync(black_box(&state)));
    });
    group.bench_function("sync_reliable_512b", |b| {
        b.iter(|| net.sync_reliable(black_box(&state)));
    });
    group.bench_function("sync_timed_512b", |b| {
        b.iter(|| net.sync_timed(1, 1000, 42, false, black_box(&state)));
    });
    group.bench_function("sync_to_512b", |b| {
        b.iter(|| net.sync_to(1, true, black_box(&state)));
    });
    group.bench_function("send_pod_u64", |b| {
        let v = 0xDEAD_BEEF_CAFE_F00Du64;
        b.iter(|| net.send_pod(1, false, black_box(&v)));
    });
    group.bench_function("broadcast_pod_u64", |b| {
        let v = 0xDEAD_BEEF_CAFE_F00Du64;
        b.iter(|| net.broadcast_pod(false, black_box(&v)));
    });
    group.bench_function("decode_postcard_movecmd", |b| {
        let bytes = engine_sdk::postcard::to_allocvec(&typed).unwrap();
        b.iter(|| black_box(net.decode::<MoveCmd>(black_box(&bytes))));
    });
    group.bench_function("decode_pod_u64", |b| {
        let bytes = 0xDEAD_BEEF_CAFE_F00Du64.to_le_bytes();
        b.iter(|| black_box(net.decode_pod::<u64>(black_box(&bytes))));
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_map_tracker_flush,
    bench_typed_send,
    bench_schema_descriptor,
    bench_room_clock,
    bench_envelope,
    bench_room_clock_api,
    bench_collections,
    bench_state_tracker,
    bench_map_tracker_api,
    bench_state_view,
    bench_private,
    bench_plugins,
    bench_lobby_queue,
    bench_messages,
    bench_client_join_options,
    bench_net_ctx
);
criterion_main!(benches);
