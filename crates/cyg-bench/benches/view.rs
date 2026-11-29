//! Benchmarks for the `engine-schema` per-client visibility layer (group
//! `engine_schema_view`): `StateView` membership/tag primitives and dynamic
//! batch view-filtering. All pure CPU — no sockets or file I/O.
//!
//! Benched (every public method individually):
//! - `StateView::{new, add, remove, has, set_tag, clear_tag, has_tag,
//!   visible_count, clear, update_visible}`
//! - free fns `filter_batch_for_view` (allocating) and
//!   `filter_batch_for_view_into` (reusable output batch)
//!
//! Skipped: nothing in the `view` module — every public item is pure CPU and
//! fully covered. (The rest of engine-schema is benched in the `schema` file.)

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_schema::{
    DynamicDeltaBatch, EntityPatch, FieldFlags, FieldPatch, PatchOp, SchemaDescriptor, SchemaField,
    StateView, WireKind, WireValue, filter_batch_for_view, filter_batch_for_view_into,
};

fn create_bench_schema() -> SchemaDescriptor {
    let fields = vec![
        // 0: position (VIEW)
        SchemaField {
            name: "position".into(),
            kind: WireKind::Vec3,
            flags: FieldFlags::VIEW.bits(),
        },
        // 1: health (VIEW)
        SchemaField {
            name: "health".into(),
            kind: WireKind::F32,
            flags: FieldFlags::VIEW.bits(),
        },
        // 2: secret_token (PRIVATE)
        SchemaField {
            name: "secret_token".into(),
            kind: WireKind::U32,
            flags: FieldFlags::PRIVATE.bits(),
        },
        // 3: inventory (OWNER_ONLY)
        SchemaField {
            name: "inventory".into(),
            kind: WireKind::U32,
            flags: FieldFlags::OWNER_ONLY.bits(),
        },
    ];
    SchemaDescriptor::new("Player", fields)
}

fn create_bench_batch(entity_count: u32) -> DynamicDeltaBatch {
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
                    op: PatchOp::Set(WireValue::F32(100.0)),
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
        removed: vec![99999],
    }
}

/// Fresh 500-entity view fixture (used as `iter_batched` setup for the
/// mutating membership primitives so each iteration starts steady).
fn fresh_view_500() -> StateView {
    let mut view = StateView::new();
    for id in 0..500u32 {
        view.add(id);
    }
    view
}

fn bench_view(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_schema_view");

    // --- Benchmark 1: update_visible (500 entities with 100 entering and 100 exiting) ---
    let mut view = StateView::new();
    for id in 0..500u32 {
        view.add(id);
    }
    // Next set has 100..600 (0..100 exited, 500..600 entered)
    let next_ids: Vec<u32> = (100..600).collect();
    let mut entered = Vec::with_capacity(256);
    let mut exited = Vec::with_capacity(256);

    g.bench_function("update_visible_500_diff", |b| {
        b.iter(|| {
            view.update_visible(
                black_box(&next_ids),
                black_box(&mut entered),
                black_box(&mut exited),
            );
        });
    });

    // --- Benchmark 2: filter_batch_for_view_into (200 entities, 4 fields each) ---
    let schema = create_bench_schema();
    let batch = create_bench_batch(200);

    let mut client_view = StateView::new();
    for id in 50..150u32 {
        client_view.add(id); // Client sees entities 50..150
    }
    let owner_entity = Some(50u32);
    let mut out_batch = DynamicDeltaBatch {
        tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(200),
        removed: Vec::new(),
    };

    g.bench_function("filter_batch_for_view_200_entities", |b| {
        b.iter(|| {
            filter_batch_for_view_into(
                black_box(&batch),
                black_box(&schema),
                black_box(&client_view),
                black_box(owner_entity),
                black_box(&mut out_batch),
            );
        });
    });

    // --- StateView primitives: every public method individually ---
    let mut tagged = StateView::new();
    tagged.set_tag(3);

    g.bench_function("state_view_new", |b| {
        b.iter(|| black_box(StateView::new()));
    });

    // Insert of an id that is already visible (returns false, no mutation).
    g.bench_function("state_view_add_existing", |b| {
        b.iter(|| black_box(view.add(black_box(0u32))));
    });

    // Insert of a genuinely new id (returns true): throwaway view per iteration.
    g.bench_function("state_view_add_new", |b| {
        b.iter_batched(
            fresh_view_500,
            |mut v| v.add(black_box(999_999u32)),
            BatchSize::SmallInput,
        );
    });

    // Removal of a present id (returns true): throwaway view per iteration.
    g.bench_function("state_view_remove_present", |b| {
        b.iter_batched(
            fresh_view_500,
            |mut v| v.remove(black_box(0u32)),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("state_view_has_hit", |b| {
        b.iter(|| black_box(view.has(black_box(100u32))));
    });

    g.bench_function("state_view_set_tag", |b| {
        b.iter(|| view.set_tag(black_box(3u8)));
    });

    // Clearing a tag that is actually set: fresh tagged view per iteration.
    g.bench_function("state_view_clear_tag", |b| {
        b.iter_batched(
            || {
                let mut v = StateView::new();
                v.set_tag(3);
                v
            },
            |mut v| v.clear_tag(black_box(3u8)),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("state_view_has_tag_set", |b| {
        b.iter(|| black_box(tagged.has_tag(black_box(3u8))));
    });

    g.bench_function("state_view_visible_count_500", |b| {
        b.iter(|| black_box(view.visible_count()));
    });

    g.bench_function("state_view_clear_500", |b| {
        b.iter_batched(
            fresh_view_500,
            |mut v| v.clear(),
            BatchSize::SmallInput,
        );
    });

    // --- filter_batch_for_view: allocating wrapper (pairs with the `_into` bench above) ---
    g.bench_function("filter_batch_for_view_200_entities_alloc", |b| {
        b.iter(|| {
            black_box(filter_batch_for_view(
                black_box(&batch),
                black_box(&schema),
                black_box(&client_view),
                black_box(owner_entity),
            ))
        });
    });

    g.finish();
}

criterion_group!(benches, bench_view);
criterion_main!(benches);
