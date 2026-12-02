//! Hot-path benchmarks for the netcode / SDK work on `feat/netcode-and-sdk`
//! (groups `hot_*`). Every group pairs the *current* implementation with a
//! "legacy" reference (the allocating / pre-optimisation shape) so a single run
//! yields the Past-vs-Now delta without needing the old tree.
//!
//! - `hot_wire`            cyg-wire Reader/Writer + `named_message` (vs hand-rolled Vec build)
//! - `hot_partition`       `partition_owner_fields` (alloc) vs `partition_owner_fields_into` (scratch)
//! - `hot_view_entity`     `MapTracker` public `flush` (broadcast) vs `flush_with_view` (view_entity path)
//! - `hot_auto_sync_time`  `OP_TIME`-stamped state frame vs unstamped: client `feed_packet` + `encode_state_timed`
//! - `hot_predict_world`   `#[derive(PredictWorld)]` encode/decode + `run_typed_world_step`
//! - `hot_client_decode`   cyg-client zero-copy payload decode paths (message / state / datagram)
//! - `hot_locks`           parking_lot vs std Mutex/RwLock, uncontended and 4-thread contended

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex as StdMutex, RwLock as StdRwLock};

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use cyg_client::core::{ClientState, OP_TIME, TAG_STATE};
use cyg_shared_engine::wasm_step::{
    SCRATCH, alloc_cmd_ptr, alloc_vals_ptr, alloc_world_ptr, run_typed_world_step,
};
use cyg_shared_engine::{PredictInput, PredictState, PredictWorld};
use cyg_wire::{Reader, Writer, WriteExt, named_message};
use engine_schema::{
    DynamicDeltaBatch, EntityPatch, FieldFlags, FieldPatch, PatchOp, SchemaDescriptor, SchemaField,
    WireKind, WireValue, partition_owner_fields, partition_owner_fields_into,
};
use engine_sdk::{self as cyg, Client, Deserialize, MapTracker, NetCtx, StateSync, StateView, encode_state_timed};
use serde::Serialize;

// ───────────────────────────── cyg-wire ─────────────────────────────

fn bench_wire(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_wire");
    let kind = b"player_moved";
    let payload = [7u8; 48];

    g.bench_function("named_message_now", |b| {
        b.iter(|| black_box(named_message(2, black_box(kind), black_box(&payload))));
    });
    g.bench_function("named_message_legacy_extend", |b| {
        b.iter(|| {
            let mut out = Vec::new();
            out.push(2u8);
            out.extend_from_slice(&(kind.len() as u16).to_le_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(&payload);
            black_box(out)
        });
    });

    g.bench_function("writer_mixed_record", |b| {
        b.iter(|| {
            let mut w = Writer::with_capacity(64);
            w.put_num(42u32);
            w.put_num(1.5f32);
            w.put_vec3(1.0, 2.0, 3.0);
            w.put_bool(true);
            w.put_str_u8("hero");
            w.put_str_u16("a longer utf8 string payload");
            black_box(w.into_vec())
        });
    });
    let mut w = Writer::new();
    w.put_num(42u32);
    w.put_num(1.5f32);
    w.put_vec3(1.0, 2.0, 3.0);
    w.put_bool(true);
    w.put_str_u8("hero");
    w.put_str_u16("a longer utf8 string payload");
    let rec = w.into_vec();
    g.bench_function("reader_mixed_record", |b| {
        b.iter(|| {
            let mut r = Reader::new(black_box(&rec));
            black_box((
                r.u32(),
                r.f32(),
                r.vec3(),
                r.bool(),
                r.str_u8(),
                r.str_u16(),
            ))
        });
    });
    g.bench_function("reader_mixed_record_legacy_from_le_bytes", |b| {
        b.iter(|| {
            let d = black_box(&rec);
            let a = u32::from_le_bytes(d[0..4].try_into().unwrap());
            let f = f32::from_le_bytes(d[4..8].try_into().unwrap());
            let v = [
                f32::from_le_bytes(d[8..12].try_into().unwrap()),
                f32::from_le_bytes(d[12..16].try_into().unwrap()),
                f32::from_le_bytes(d[16..20].try_into().unwrap()),
            ];
            let flag = d[20] != 0;
            let n = d[21] as usize;
            let s = std::str::from_utf8(&d[22..22 + n]).unwrap();
            let l = u16::from_le_bytes(d[22 + n..24 + n].try_into().unwrap()) as usize;
            let s2 = std::str::from_utf8(&d[24 + n..24 + n + l]).unwrap();
            black_box((a, f, v, flag, s, s2))
        });
    });
    g.bench_function("writer_vec_bulk_1k_f32", |b| {
        b.iter(|| {
            let mut out = Vec::with_capacity(4096);
            for i in 0..1024 {
                out.put_num(i as f32);
            }
            black_box(out)
        });
    });
    g.finish();
}

// ───────────────────────── partition_owner_fields ─────────────────────────

fn schema() -> SchemaDescriptor {
    let f = |name: &str, kind, flags: FieldFlags| SchemaField {
        name: name.into(),
        kind,
        flags: flags.bits(),
    };
    SchemaDescriptor::new(
        "Player",
        vec![
            f("position", WireKind::Vec3, FieldFlags::VIEW),
            f("health", WireKind::F32, FieldFlags::VIEW),
            f("secret_token", WireKind::U32, FieldFlags::PRIVATE),
            f("inventory", WireKind::U32, FieldFlags::OWNER_ONLY),
        ],
    )
}

fn batch(n: u32) -> DynamicDeltaBatch {
    let updated = (0..n)
        .map(|id| EntityPatch {
            entity_id: id,
            patches: vec![
                FieldPatch { field_idx: 0, op: PatchOp::Set(WireValue::Vec3([1.0, 2.0, 3.0])) },
                FieldPatch { field_idx: 1, op: PatchOp::Set(WireValue::F32(100.0)) },
                FieldPatch { field_idx: 2, op: PatchOp::Set(WireValue::U32(9)) },
                FieldPatch { field_idx: 3, op: PatchOp::Set(WireValue::U32(4)) },
            ],
        })
        .collect();
    DynamicDeltaBatch { tick: 7, ack_seq: 3, updated, removed: vec![999] }
}

fn bench_partition(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_partition");
    let s = schema();
    for n in [16u32, 200] {
        let b0 = batch(n);
        g.bench_function(format!("partition_owner_fields_alloc_{n}"), |b| {
            b.iter(|| black_box(partition_owner_fields(black_box(&b0), &s, 5)));
        });
        let mut public = DynamicDeltaBatch { tick: 0, ack_seq: 0, updated: vec![], removed: vec![] };
        let mut owner = public.clone();
        g.bench_function(format!("partition_owner_fields_into_scratch_{n}"), |b| {
            b.iter(|| {
                partition_owner_fields_into(black_box(&b0), &s, 5, &mut public, &mut owner);
                black_box((&public, &owner));
            });
        });
    }
    // Schema with no private/owner-only fields: fast-path clone.
    let open = SchemaDescriptor::new(
        "Open",
        vec![SchemaField { name: "x".into(), kind: WireKind::F32, flags: FieldFlags::VIEW.bits() }],
    );
    let ob = DynamicDeltaBatch {
        tick: 1,
        ack_seq: 0,
        updated: (0..200)
            .map(|id| EntityPatch {
                entity_id: id,
                patches: vec![FieldPatch { field_idx: 0, op: PatchOp::Set(WireValue::F32(1.0)) }],
            })
            .collect(),
        removed: vec![],
    };
    g.bench_function("partition_owner_fields_no_private_fastpath_200", |b| {
        b.iter(|| black_box(partition_owner_fields(black_box(&ob), &open, 5)));
    });
    g.finish();
}

// ─────────────────────── StateView: view_entity vs broadcast ───────────────────────

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, StateSync)]
pub struct Hero {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    pub name: String,
}

fn filled_map(secret: bool) -> MapTracker<Hero> {
    let mut m = MapTracker::<Hero>::new();
    if secret {
        m = m.secret();
    }
    for id in 0..64i32 {
        m.insert(id, Hero { hp: 100, x: id as f32, y: 0.5, name: format!("hero-{id:03}") });
    }
    m
}

fn bench_view_entity(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_view_entity");
    let net = NetCtx;

    let mut open = filled_map(false);
    open.flush(&net);
    g.bench_function("flush_broadcast_64_dirty", |b| {
        let mut hp = 0i32;
        b.iter(|| {
            hp = hp.wrapping_add(1);
            for id in 0..64i32 {
                if let Some(h) = open.get_mut(id) {
                    h.hp = hp;
                }
            }
            black_box(open.flush(&net));
        });
    });

    let mut secret = filled_map(true);
    let mut view = StateView::new();
    for id in 0..32i32 {
        view.allow(Client::new(1), id); // client 1 sees half the entities
    }
    secret.flush_with_view(&net, &mut view);
    g.bench_function("flush_with_view_entity_64_dirty_half_visible", |b| {
        let mut hp = 0i32;
        b.iter(|| {
            hp = hp.wrapping_add(1);
            for id in 0..64i32 {
                if let Some(h) = secret.get_mut(id) {
                    h.hp = hp;
                }
            }
            black_box(secret.flush_with_view(&net, &mut view));
        });
    });
    g.bench_function("snapshot_broadcast_64", |b| b.iter(|| black_box(open.snapshot())));
    g.bench_function("snapshot_for_client_view_entity_64", |b| {
        b.iter(|| black_box(secret.snapshot_for_client(&view, 1)));
    });
    g.finish();
}

// ───────────────────────── AutoSync / OP_TIME ─────────────────────────

fn stamped(tick: i32, ms: u32) -> Vec<u8> {
    let mut p = vec![TAG_STATE, OP_TIME];
    p.extend_from_slice(&tick.to_le_bytes());
    p.extend_from_slice(&ms.to_le_bytes());
    p
}

fn bench_op_time(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_auto_sync_time");
    let state = [5u8; 64];
    g.bench_function("encode_state_timed_64b", |b| {
        b.iter(|| black_box(encode_state_timed(1234, 77, black_box(&state))));
    });
    let pkt = stamped(9, 1_234);
    g.bench_function("client_feed_op_time_stamp", |b| {
        let mut cs = ClientState::new();
        let mut ms = 0u32;
        b.iter(|| {
            ms = ms.wrapping_add(16);
            let mut p = pkt.clone();
            p[6..10].copy_from_slice(&ms.to_le_bytes());
            cs.feed_packet(black_box(&p));
            while let Some(e) = cs.pop_event() {
                black_box(e);
            }
        });
    });
    g.bench_function("client_feed_op_time_stamp_prebuilt", |b| {
        let mut cs = ClientState::new();
        b.iter(|| {
            cs.feed_packet(black_box(&pkt));
            while let Some(e) = cs.pop_event() {
                black_box(e);
            }
        });
    });
    g.finish();
}

// ───────────────────────── PredictWorld ─────────────────────────

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct Car {
    id: u32,
    x: f32,
    vx: f32,
}

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct Pickup {
    id: u32,
    taken: bool,
}

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct World {
    server_time: f64,
    go_at: f64,
    lap: u8,
    delta: i16,
    #[predict_world(max = 8)]
    cars: Vec<Car>,
    #[predict_world(max = 8)]
    pickups: Vec<Pickup>,
}

#[derive(Debug, Default, PartialEq, PredictState)]
struct Me {
    x: f32,
    score: f32,
}

#[derive(Debug, PartialEq, PredictInput)]
enum Input {
    Run { dt: f32 },
    Grab,
}

#[derive(Default)]
struct BenchRoom;

#[cyg::room(manual_sync)]
impl BenchRoom {
    #[predict]
    fn step(h: &mut Me, input: &Input, world: &World) {
        match input {
            Input::Run { dt } if world.server_time >= world.go_at => {
                let boost = world.cars.first().map_or(1.0, |c| c.vx);
                h.x += dt * boost;
            }
            Input::Grab => {
                if world.pickups.iter().any(|p| !p.taken) {
                    h.score += 1.0;
                }
            }
            _ => {}
        }
    }
}

fn bench_predict_world(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_predict_world");
    let w = World {
        server_time: 1234.5,
        go_at: 1000.0,
        lap: 3,
        delta: -7,
        cars: (0..8).map(|i| Car { id: i, x: i as f32, vx: 2.0 }).collect(),
        pickups: (0..8).map(|i| Pickup { id: i, taken: i % 2 == 0 }).collect(),
    };
    let bytes = w.encode();
    g.bench_function("world_encode_8cars_8pickups", |b| b.iter(|| black_box(w.encode())));
    g.bench_function("world_decode_8cars_8pickups", |b| {
        b.iter(|| black_box(World::decode(black_box(&bytes))));
    });
    g.bench_function("world_schema_json", |b| b.iter(|| black_box(World::schema_json())));
    g.bench_function("world_schema_version", |b| b.iter(|| black_box(World::schema_version())));

    let vals = [0.0f32, 0.0];
    let mut cmd = vec![0u8];
    cmd.extend_from_slice(&0.016f32.to_le_bytes());
    let vp = alloc_vals_ptr(vals.len() as u32);
    let cp = alloc_cmd_ptr(cmd.len() as u32);
    let wp = alloc_world_ptr(bytes.len() as u32);
    // SAFETY: each scratch buffer was just resized to the length copied into it.
    unsafe {
        std::ptr::copy_nonoverlapping(cmd.as_ptr(), cp, cmd.len());
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), wp, bytes.len());
        std::ptr::copy_nonoverlapping(vals.as_ptr(), vp, vals.len());
    }
    g.bench_function("run_typed_world_step", |b| {
        b.iter(|| {
            run_typed_world_step::<Me, Input, World>(
                vals.len() as u32,
                cmd.len() as u32,
                bytes.len() as u32,
                BenchRoom::step,
            );
            black_box(SCRATCH.with(|c| c.borrow().vals[0]));
        });
    });
    g.finish();
}

// ───────────────────────── cyg-client zero-copy decode ─────────────────────────

fn bench_client_decode(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_client_decode");
    // [TAG_MESSAGE][u16 kind-len][kind][payload] built by the shared codec.
    let msg = named_message(cyg_client::core::TAG_MESSAGE, b"chat", &[1u8; 64]);
    let mut cs = ClientState::new();
    g.bench_function("feed_packet_named_message_64b", |b| {
        b.iter(|| {
            cs.feed_packet(black_box(&msg));
            while let Some(e) = cs.pop_event() {
                black_box(e);
            }
        });
    });
    let big = named_message(cyg_client::core::TAG_MESSAGE, b"snap", &vec![3u8; 1024]);
    g.bench_function("feed_packet_named_message_1kb", |b| {
        b.iter(|| {
            cs.feed_packet(black_box(&big));
            while let Some(e) = cs.pop_event() {
                black_box(e);
            }
        });
    });
    let mut out = ClientState::new();
    g.bench_function("encode_message_smallvec", |b| {
        b.iter(|| black_box(out.encode_message("chat", black_box(&[1u8; 24]))));
    });
    // Garbage / truncated frames must reject quickly without allocating.
    g.bench_function("feed_datagram_garbage_reject", |b| {
        b.iter(|| cs.feed_datagram(black_box(&[0xFFu8, 1, 2]), 0));
    });
    g.finish();
}

// ───────────────────────── parking_lot vs std ─────────────────────────

fn contended<F: Fn() + Send + Sync + 'static>(threads: usize, iters: u64, f: F) -> std::time::Duration {
    let f = Arc::new(f);
    let barrier = Arc::new(Barrier::new(threads + 1));
    let stop = Arc::new(AtomicBool::new(false));
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let (f, bar, stop) = (f.clone(), barrier.clone(), stop.clone());
            std::thread::spawn(move || {
                bar.wait();
                while !stop.load(Ordering::Relaxed) {
                    f();
                }
            })
        })
        .collect();
    barrier.wait();
    let start = std::time::Instant::now();
    for _ in 0..iters {
        f();
    }
    let el = start.elapsed();
    stop.store(true, Ordering::Relaxed);
    for h in handles {
        let _ = h.join();
    }
    el
}

fn bench_locks(c: &mut Criterion) {
    let mut g = c.benchmark_group("hot_locks");
    let pl = parking_lot::Mutex::new(0u64);
    let st = StdMutex::new(0u64);
    g.bench_function("mutex_uncontended_parking_lot", |b| b.iter(|| *pl.lock() += 1));
    g.bench_function("mutex_uncontended_std", |b| b.iter(|| *st.lock().unwrap() += 1));
    let prw = parking_lot::RwLock::new(0u64);
    let srw = StdRwLock::new(0u64);
    g.bench_function("rwlock_read_uncontended_parking_lot", |b| b.iter(|| black_box(*prw.read())));
    g.bench_function("rwlock_read_uncontended_std", |b| b.iter(|| black_box(*srw.read().unwrap())));

    let m = Arc::new(parking_lot::Mutex::new(0u64));
    g.bench_function("mutex_contended_4t_parking_lot", |b| {
        b.iter_custom(|iters| {
            let m = m.clone();
            contended(4, iters, move || *m.lock() += 1)
        });
    });
    let m = Arc::new(StdMutex::new(0u64));
    g.bench_function("mutex_contended_4t_std", |b| {
        b.iter_custom(|iters| {
            let m = m.clone();
            contended(4, iters, move || *m.lock().unwrap() += 1)
        });
    });
    let rw = Arc::new(parking_lot::RwLock::new(0u64));
    g.bench_function("rwlock_read_contended_4t_parking_lot", |b| {
        b.iter_custom(|iters| {
            let rw = rw.clone();
            contended(4, iters, move || {
                black_box(*rw.read());
            })
        });
    });
    let rw = Arc::new(StdRwLock::new(0u64));
    g.bench_function("rwlock_read_contended_4t_std", |b| {
        b.iter_custom(|iters| {
            let rw = rw.clone();
            contended(4, iters, move || {
                black_box(*rw.read().unwrap());
            })
        });
    });
    let _ = BatchSize::SmallInput;
    g.finish();
}

criterion_group!(
    benches,
    bench_wire,
    bench_partition,
    bench_view_entity,
    bench_op_time,
    bench_predict_world,
    bench_client_decode,
    bench_locks
);
criterion_main!(benches);
