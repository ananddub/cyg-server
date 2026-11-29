//! Benchmarks for the `engine-schema` crate (group `engine_schema`): pure CPU
//! state-sync primitives — schema descriptors, snapshot history, wire packets,
//! and bandwidth budgeting. No sockets or file I/O anywhere in the crate.
//!
//! Benched (every public method individually):
//! - descriptor: `SchemaDescriptor::{new, flag_masks, validate_op, field_flags,
//!   encode, decode}`, `SchemaField::field_flags`, `WireKind::matches_value`,
//!   free fn `wire_hash`
//! - history: `SnapshotHistory::{new, record, has_tick, get, oldest_tick,
//!   newest_tick, capacity, len, is_empty, clear, diff_baseline_into}`,
//!   free fn `apply_baseline_delta`
//! - packet: `encode_wire`, `decode_wire`, `WireEncoder::{new, encode,
//!   encode_bytes}`, `compress_snapshot` (compressible + incompressible 64 KB),
//!   `decompress_snapshot`, `split_by_reliability`, `partition_owner_fields`,
//!   `BaselineDeltaBatch::{is_full_snapshot, total_patches}`, `DirtyMask::
//!   {mark, is_dirty, is_empty, clear, iter_dirty}`
//! - priority: `PriorityAccumulator::{new, with_capacity, accumulate,
//!   accumulate_distance, accumulate_distance_sq, accumulate_interaction,
//!   get_priority, set_priority, reset, remove, retain, len, is_empty, clear}`,
//!   `BandwidthBudgetConfig::{lan, from_target_rate}`, `BandwidthBudgeter::
//!   {new, with_mtu, from_target_rate, apply_congestion_scale,
//!   reset_congestion, current_budget_bytes, available_payload_budget,
//!   budget_delta_batch, budget_delta_batch_into, budget_baseline_delta_batch,
//!   budget_baseline_delta_batch_into, budget_patches_into}`
//!
//! Skipped: nothing — every public engine-schema item is benchable. The
//! per-client `StateView` and `filter_batch_for_view*` are covered by the
//! `view` bench instead.
//!
//! Fixture notes: `SnapshotHistory::record` consumes its map arguments, so the
//! fixture pair is cloned per iteration and that clone cost is included in the
//! measurement. The history maps are `FxHashMap`s whose concrete type is not
//! nameable from a bench binary (this crate has no `rustc-hash`
//! dev-dependency), so snapshots are seeded through `TickSnapshot` literals to
//! let type inference name the map types. `split_by_reliability` consumes the
//! batch, so it is benched via `iter_batched` with a fresh clone per iteration.
//! Budgeter benches likewise feed a fresh cloned accumulator per iteration
//! because budgeting resets the priorities of included entities.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_schema::{
    BandwidthBudgetConfig, BandwidthBudgeter, BaselineDeltaBatch, DirtyMask, DynamicDeltaBatch,
    EntityPatch, FieldFlags, FieldPatch, PatchOp, PriorityAccumulator, SchemaDescriptor,
    SchemaField, SnapshotHistory, TickSnapshot, WireEncoder, WireKind, WireMessage, WireValue,
    apply_baseline_delta, compress_snapshot, decode_wire, decompress_snapshot, encode_wire,
    partition_owner_fields, split_by_reliability, wire_hash,
};

const ENTITY_COUNT: u32 = 200;
const SNAPSHOT_BYTES: usize = 64 * 1024;
const HISTORY_CAPACITY: usize = 64;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Schema fields: 0 position (VIEW + UNRELIABLE), 1 health (VIEW),
/// 2 secret_token (PRIVATE), 3 inventory (OWNER_ONLY).
fn bench_fields() -> Vec<SchemaField> {
    vec![
        SchemaField {
            name: "position".into(),
            kind: WireKind::Vec3,
            flags: FieldFlags::VIEW.bits() | FieldFlags::UNRELIABLE.bits(),
        },
        SchemaField {
            name: "health".into(),
            kind: WireKind::F32,
            flags: FieldFlags::VIEW.bits(),
        },
        SchemaField {
            name: "secret_token".into(),
            kind: WireKind::U32,
            flags: FieldFlags::PRIVATE.bits(),
        },
        SchemaField {
            name: "inventory".into(),
            kind: WireKind::U32,
            flags: FieldFlags::OWNER_ONLY.bits(),
        },
    ]
}

fn bench_schema() -> SchemaDescriptor {
    SchemaDescriptor::new("Player", bench_fields())
}

/// `entity_count` entities with all four schema fields patched (same shape as
/// the `view` bench batch).
fn bench_batch(entity_count: u32) -> DynamicDeltaBatch {
    let mut updated = Vec::with_capacity(entity_count as usize);
    for id in 0..entity_count {
        updated.push(EntityPatch {
            entity_id: id,
            patches: vec![
                FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::Vec3([10.0, 0.0, 15.0])),
                },
                FieldPatch {
                    field_idx: 1,
                    op: PatchOp::Set(WireValue::F32(100.0 + id as f32)),
                },
                FieldPatch {
                    field_idx: 2,
                    op: PatchOp::Set(WireValue::U32(9999)),
                },
                FieldPatch {
                    field_idx: 3,
                    op: PatchOp::Set(WireValue::U32(42)),
                },
            ],
        });
    }
    DynamicDeltaBatch {
        tick: 1234,
        ack_seq: 100,
        updated,
        removed: vec![999_999],
    }
}

/// Baseline batch with 100 spawned entities (4 fields) + 100 updated entities
/// (1 field) + 1 despawned — the shape the baseline budgeter benches exercise.
fn bench_baseline_batch() -> BaselineDeltaBatch {
    let mut spawned = Vec::with_capacity(100);
    for id in 0..100u32 {
        spawned.push(EntityPatch {
            entity_id: id,
            patches: vec![
                FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::Vec3([5.0, 1.0, 9.0])),
                },
                FieldPatch {
                    field_idx: 1,
                    op: PatchOp::Set(WireValue::F32(50.0)),
                },
                FieldPatch {
                    field_idx: 2,
                    op: PatchOp::Set(WireValue::U32(id)),
                },
                FieldPatch {
                    field_idx: 3,
                    op: PatchOp::Set(WireValue::U32(7)),
                },
            ],
        });
    }
    let updated: Vec<EntityPatch> = (100..200u32)
        .map(|id| EntityPatch {
            entity_id: id,
            patches: vec![FieldPatch {
                field_idx: 1,
                op: PatchOp::Set(WireValue::F32(51.0)),
            }],
        })
        .collect();
    BaselineDeltaBatch {
        base_tick: 100,
        target_tick: 200,
        ack_seq: 7,
        updated,
        spawned,
        despawned: vec![999_999],
    }
}

/// Build a tick snapshot of `entity_count` entities × 4 fields. Map types are
/// inferred through the `TickSnapshot` literal because `FxHashMap` itself is
/// not nameable here (see the module docs).
fn bench_snapshot(tick: u64, entity_count: u32, base: f32) -> TickSnapshot {
    let mut entities = TickSnapshot {
        tick: 0,
        entities: Default::default(),
        dirty_masks: Default::default(),
    }
    .entities;
    let mut dirty_masks = TickSnapshot {
        tick: 0,
        entities: Default::default(),
        dirty_masks: Default::default(),
    }
    .dirty_masks;
    for id in 0..entity_count {
        // Seed the field map from the (already typed) entity map so the
        // concrete map type is inferable without naming `FxHashMap` here.
        let mut fields = entities.remove(&u32::MAX).unwrap_or_default();
        fields.insert(0u8, WireValue::Vec3([base, base * 2.0, base * 3.0]));
        fields.insert(1u8, WireValue::F32(base + id as f32));
        fields.insert(2u8, WireValue::U32(id));
        fields.insert(3u8, WireValue::Bool(id % 2 == 0));
        entities.insert(id, fields);
        dirty_masks.insert(id, DirtyMask(0x0F));
    }
    TickSnapshot {
        tick,
        entities,
        dirty_masks,
    }
}

/// History pre-filled with two full 200-entity ticks whose values differ, so
/// `diff_baseline_into` walks every entity and every changed field.
fn bench_history() -> SnapshotHistory {
    let mut history = SnapshotHistory::new(HISTORY_CAPACITY);
    let base = bench_snapshot(1, ENTITY_COUNT, 1.0);
    let target = bench_snapshot(2, ENTITY_COUNT, 2.0);
    history.record(1, base.entities, base.dirty_masks);
    history.record(2, target.entities, target.dirty_masks);
    history
}

fn bench_accumulator() -> PriorityAccumulator {
    let mut acc = PriorityAccumulator::with_capacity(ENTITY_COUNT as usize);
    for id in 0..ENTITY_COUNT {
        acc.accumulate(id, (id % 16) as f32 * 0.5 + 0.1);
    }
    acc
}

fn bench_budgeter() -> BandwidthBudgeter {
    BandwidthBudgeter::new(BandwidthBudgetConfig::lan())
}

/// Deterministic pseudo-random bytes (LCG) for the incompressible LZ4 fixture.
fn bench_random_bytes(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for _ in 0..len {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push((state >> 33) as u8);
    }
    out
}

// ---------------------------------------------------------------------------
// descriptor.rs
// ---------------------------------------------------------------------------

fn bench_descriptor(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_schema");

    let desc = bench_schema();
    let encoded = desc.encode();
    let fields = bench_fields();
    let field = SchemaField {
        name: "health".into(),
        kind: WireKind::F32,
        flags: FieldFlags::VIEW.bits(),
    };
    let vec3_val = WireValue::Vec3([1.0, 2.0, 3.0]);

    g.bench_function("descriptor_new_4_fields", |b| {
        b.iter_batched(
            || bench_fields(),
            |f| black_box(SchemaDescriptor::new("Player", f)),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("descriptor_flag_masks", |b| {
        b.iter(|| black_box(desc.flag_masks()));
    });

    g.bench_function("descriptor_validate_op_ok", |b| {
        b.iter(|| {
            black_box(
                desc.validate_op(black_box(0), black_box(&PatchOp::Set(vec3_val.clone())))
                    .is_ok(),
            )
        });
    });

    g.bench_function("descriptor_validate_op_type_mismatch", |b| {
        b.iter(|| {
            black_box(
                desc.validate_op(black_box(0), black_box(&PatchOp::Set(WireValue::U32(7))))
                    .is_err(),
            )
        });
    });

    g.bench_function("descriptor_field_flags", |b| {
        b.iter(|| black_box(desc.field_flags(black_box(2))));
    });

    g.bench_function("descriptor_schema_field_field_flags", |b| {
        b.iter(|| black_box(field.field_flags()));
    });

    g.bench_function("descriptor_encode", |b| {
        b.iter(|| black_box(desc.encode()));
    });

    g.bench_function("descriptor_decode", |b| {
        b.iter(|| black_box(SchemaDescriptor::decode(black_box(&encoded)).is_ok()));
    });

    g.bench_function("wire_hash_free_fn", |b| {
        b.iter(|| black_box(wire_hash(black_box("Player"), black_box(&fields))));
    });

    g.bench_function("wire_kind_matches_value_hit", |b| {
        b.iter(|| black_box(WireKind::Vec3.matches_value(black_box(&vec3_val))));
    });

    g.bench_function("wire_kind_matches_value_miss", |b| {
        b.iter(|| black_box(WireKind::Vec3.matches_value(black_box(&WireValue::U32(7)))));
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// history.rs
// ---------------------------------------------------------------------------

fn bench_history_benches(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_schema");

    let history = bench_history();
    let small_snap = bench_snapshot(0, 8, 0.0);
    let mut out_batch = BaselineDeltaBatch {
        base_tick: 0,
        target_tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(256),
        spawned: Vec::with_capacity(256),
        despawned: Vec::with_capacity(16),
    };
    // Client-side entity state for `apply_baseline_delta` (map type via fixture).
    let mut client_state = bench_snapshot(0, ENTITY_COUNT, 1.0).entities;
    let delta_batch = bench_baseline_batch();

    g.bench_function("history_new_64", |b| {
        b.iter(|| black_box(SnapshotHistory::new(black_box(HISTORY_CAPACITY))));
    });

    g.bench_function("history_record_8_entities", |b| {
        let mut history = SnapshotHistory::new(HISTORY_CAPACITY);
        b.iter(|| {
            let snap = black_box(small_snap.clone());
            history.record(black_box(1000), snap.entities, snap.dirty_masks);
        });
    });

    g.bench_function("history_has_tick_hit", |b| {
        b.iter(|| black_box(history.has_tick(black_box(2))));
    });

    g.bench_function("history_get_hit_200_entities", |b| {
        b.iter(|| black_box(history.get(black_box(2)).is_some()));
    });

    g.bench_function("history_oldest_tick", |b| {
        b.iter(|| black_box(history.oldest_tick()));
    });

    g.bench_function("history_newest_tick", |b| {
        b.iter(|| black_box(history.newest_tick()));
    });

    g.bench_function("history_capacity", |b| {
        b.iter(|| black_box(history.capacity()));
    });

    g.bench_function("history_len", |b| {
        b.iter(|| black_box(history.len()));
    });

    g.bench_function("history_is_empty", |b| {
        b.iter(|| black_box(history.is_empty()));
    });

    // `clear` mutates, so a throwaway filled history is provided per iteration.
    g.bench_function("history_clear_filled", |b| {
        b.iter_batched(
            || {
                let mut h = SnapshotHistory::new(HISTORY_CAPACITY);
                let snap = bench_snapshot(1, 8, 1.0);
                h.record(1, snap.entities, snap.dirty_masks);
                h
            },
            |mut h| h.clear(),
            BatchSize::SmallInput,
        );
    });

    // Heaviest path: base tick available, 200 entities × 4 changed fields.
    g.bench_function("history_diff_baseline_200_entities", |b| {
        b.iter(|| {
            black_box(history.diff_baseline_into(
                black_box(1),
                black_box(2),
                black_box(9),
                &mut out_batch,
            ))
        });
    });

    // Fallback path: base_tick 0 → full baseline snapshot of 200 entities.
    g.bench_function("history_diff_baseline_full_snapshot_200", |b| {
        b.iter(|| {
            black_box(history.diff_baseline_into(
                black_box(0),
                black_box(2),
                black_box(9),
                &mut out_batch,
            ))
        });
    });

    g.bench_function("apply_baseline_delta_200_updated", |b| {
        b.iter(|| apply_baseline_delta(black_box(&mut client_state), black_box(&delta_batch)));
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// packet.rs
// ---------------------------------------------------------------------------

fn bench_packet(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_schema");

    let schema = bench_schema();
    let batch = bench_batch(ENTITY_COUNT);
    let baseline = bench_baseline_batch();
    let wire_msg = WireMessage::Delta(batch.clone());
    let encoded = encode_wire(&wire_msg);
    let mut encoder = WireEncoder::new();

    let zeros = vec![0u8; SNAPSHOT_BYTES];
    let random = bench_random_bytes(SNAPSHOT_BYTES);
    let compressed_zeros = compress_snapshot(&zeros);

    let mask = DirtyMask(0xFFFF_FFFF_FFFF_FFFF);

    g.bench_function("encode_wire_delta_200", |b| {
        b.iter(|| black_box(encode_wire(black_box(&wire_msg))));
    });

    g.bench_function("decode_wire_delta_200", |b| {
        b.iter(|| black_box(decode_wire(black_box(&encoded)).is_ok()));
    });

    g.bench_function("wire_encoder_new", |b| {
        b.iter(|| black_box(WireEncoder::new()));
    });

    g.bench_function("wire_encoder_encode_delta_200", |b| {
        b.iter(|| black_box(encoder.encode(black_box(&wire_msg)).len()));
    });

    g.bench_function("wire_encoder_encode_bytes_delta_200", |b| {
        b.iter(|| black_box(encoder.encode_bytes(black_box(&wire_msg)).len()));
    });

    g.bench_function("compress_snapshot_compressible_64kb", |b| {
        b.iter(|| black_box(compress_snapshot(black_box(&zeros))));
    });

    g.bench_function("compress_snapshot_incompressible_64kb", |b| {
        b.iter(|| black_box(compress_snapshot(black_box(&random))));
    });

    g.bench_function("decompress_snapshot_64kb", |b| {
        b.iter(|| {
            black_box(decompress_snapshot(black_box(&compressed_zeros)).is_ok());
        });
    });

    // `split_by_reliability` consumes the batch: fresh clone per iteration.
    g.bench_function("split_by_reliability_200", |b| {
        b.iter_batched(
            || batch.clone(),
            |b| black_box(split_by_reliability(b, &schema)),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("partition_owner_fields_200", |b| {
        b.iter(|| {
            black_box(partition_owner_fields(black_box(&batch), &schema, black_box(50u32)));
        });
    });

    g.bench_function("baseline_batch_is_full_snapshot", |b| {
        b.iter(|| black_box(baseline.is_full_snapshot()));
    });

    g.bench_function("baseline_batch_total_patches", |b| {
        b.iter(|| black_box(baseline.total_patches()));
    });

    g.bench_function("dirty_mask_mark", |b| {
        b.iter(|| {
            let mut m = black_box(mask);
            m.mark(black_box(63u8));
            black_box(m);
        });
    });

    g.bench_function("dirty_mask_is_dirty", |b| {
        b.iter(|| black_box(mask.is_dirty(black_box(63u8))));
    });

    g.bench_function("dirty_mask_is_empty", |b| {
        b.iter(|| black_box(mask.is_empty()));
    });

    g.bench_function("dirty_mask_clear", |b| {
        b.iter(|| {
            let mut m = black_box(mask);
            m.clear();
            black_box(m);
        });
    });

    g.bench_function("dirty_mask_iter_dirty_64", |b| {
        b.iter(|| black_box(black_box(mask).iter_dirty().count()));
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// priority.rs
// ---------------------------------------------------------------------------

fn bench_priority(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_schema");

    let mut acc = bench_accumulator();
    let mut budgeter = bench_budgeter();
    let batch = bench_batch(ENTITY_COUNT);
    let baseline = bench_baseline_batch();
    let patches: Vec<EntityPatch> = batch.updated.clone();
    let mut out_batch = DynamicDeltaBatch {
        tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(64),
        removed: Vec::new(),
    };
    let mut out_baseline = BaselineDeltaBatch {
        base_tick: 0,
        target_tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(64),
        spawned: Vec::with_capacity(64),
        despawned: Vec::new(),
    };
    let mut out_patches: Vec<EntityPatch> = Vec::with_capacity(64);

    g.bench_function("accumulator_new", |b| {
        b.iter(|| black_box(PriorityAccumulator::new()));
    });

    g.bench_function("accumulator_with_capacity_200", |b| {
        b.iter(|| black_box(PriorityAccumulator::with_capacity(black_box(200))));
    });

    g.bench_function("accumulator_accumulate", |b| {
        b.iter(|| acc.accumulate(black_box(5u32), black_box(1.5f32)));
    });

    g.bench_function("accumulator_accumulate_distance", |b| {
        b.iter(|| acc.accumulate_distance(black_box(5u32), black_box(128.0f32), black_box(1.0f32)));
    });

    g.bench_function("accumulator_accumulate_distance_sq", |b| {
        b.iter(|| {
            acc.accumulate_distance_sq(black_box(5u32), black_box(16384.0f32), black_box(1.0f32))
        });
    });

    g.bench_function("accumulator_accumulate_interaction", |b| {
        b.iter(|| {
            acc.accumulate_interaction(
                black_box(5u32),
                black_box(true),
                black_box(10.0f32),
                black_box(1.0f32),
            )
        });
    });

    g.bench_function("accumulator_get_priority", |b| {
        b.iter(|| black_box(acc.get_priority(black_box(5u32))));
    });

    g.bench_function("accumulator_set_priority", |b| {
        b.iter(|| acc.set_priority(black_box(5u32), black_box(5.0f32)));
    });

    g.bench_function("accumulator_reset", |b| {
        b.iter(|| acc.reset(black_box(5u32)));
    });

    // `remove` deletes the entry: a fresh fixture accumulator per iteration.
    g.bench_function("accumulator_remove", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| black_box(a.remove(black_box(5u32))),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("accumulator_retain_keep_all_200", |b| {
        b.iter(|| acc.retain(|id, _prio| *id < 1_000_000));
    });

    g.bench_function("accumulator_len", |b| {
        b.iter(|| black_box(acc.len()));
    });

    g.bench_function("accumulator_is_empty", |b| {
        b.iter(|| black_box(acc.is_empty()));
    });

    g.bench_function("accumulator_clear_200", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| a.clear(),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("budget_config_lan", |b| {
        b.iter(|| black_box(BandwidthBudgetConfig::lan()));
    });

    g.bench_function("budget_config_from_target_rate", |b| {
        b.iter(|| {
            black_box(BandwidthBudgetConfig::from_target_rate(
                black_box(2048u32),
                black_box(128u32),
                black_box(1400usize),
            ))
        });
    });

    g.bench_function("budgeter_new_lan", |b| {
        b.iter(|| black_box(BandwidthBudgeter::new(BandwidthBudgetConfig::lan())));
    });

    g.bench_function("budgeter_with_mtu", |b| {
        b.iter(|| black_box(BandwidthBudgeter::with_mtu(black_box(1200usize))));
    });

    g.bench_function("budgeter_from_target_rate", |b| {
        b.iter(|| {
            black_box(BandwidthBudgeter::from_target_rate(
                black_box(2048u32),
                black_box(128u32),
                black_box(1400usize),
            ))
        });
    });

    // Idempotent absolute scale set — safe to repeat in place.
    g.bench_function("budgeter_apply_congestion_scale", |b| {
        b.iter(|| budgeter.apply_congestion_scale(black_box(0.5f32)));
    });

    g.bench_function("budgeter_reset_congestion", |b| {
        b.iter(|| budgeter.reset_congestion());
    });

    g.bench_function("budgeter_current_budget_bytes", |b| {
        b.iter(|| black_box(budgeter.current_budget_bytes()));
    });

    g.bench_function("budgeter_available_payload_budget", |b| {
        b.iter(|| black_box(budgeter.available_payload_budget()));
    });

    // Budgeting resets included entities' priorities, so each iteration gets a
    // fresh cloned accumulator to stay in a steady state.
    g.bench_function("budgeter_budget_delta_batch_200_alloc", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| black_box(budgeter.budget_delta_batch(&batch, &mut a, black_box(None))),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("budgeter_budget_delta_batch_200_into", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| {
                budgeter.budget_delta_batch_into(
                    black_box(&batch),
                    &mut a,
                    black_box(None),
                    &mut out_batch,
                )
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("budgeter_budget_baseline_delta_batch_200_alloc", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| {
                black_box(budgeter.budget_baseline_delta_batch(&baseline, &mut a, black_box(None)))
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("budgeter_budget_baseline_delta_batch_200_into", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| {
                budgeter.budget_baseline_delta_batch_into(
                    black_box(&baseline),
                    &mut a,
                    black_box(None),
                    &mut out_baseline,
                )
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("budgeter_budget_patches_into_200", |b| {
        b.iter_batched(
            || bench_accumulator(),
            |mut a| {
                black_box(budgeter.budget_patches_into(
                    black_box(&patches),
                    &mut a,
                    black_box(None),
                    &mut out_patches,
                ))
            },
            BatchSize::SmallInput,
        );
    });

    g.finish();
}

criterion_group!(
    benches,
    bench_descriptor,
    bench_history_benches,
    bench_packet,
    bench_priority
);
criterion_main!(benches);
