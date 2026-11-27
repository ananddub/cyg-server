use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_schema::{
    DynamicDeltaBatch, EntityPatch, FieldFlags, FieldPatch, PatchOp, SchemaDescriptor, SchemaField,
    StateView, WireKind, WireValue, filter_batch_for_view_into,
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

    g.finish();
}

criterion_group!(benches, bench_view);
criterion_main!(benches);
