//! DHAT heap-allocation verification for `engine-schema` 60Hz/128Hz hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use engine_schema::{
    DirtyMask, DynamicDeltaBatch, EntityPatch, FieldFlags, FieldPatch, PatchOp,
    PriorityAccumulator, SchemaDescriptor, SchemaField, StateView, WireEncoder, WireKind,
    WireMessage, WireValue, filter_batch_for_view_into,
};

#[test]
fn dhat_zero_alloc_hot_paths() {
    let _profiler = dhat::Profiler::builder().testing().build();

    // 1. Warmup SchemaDescriptor, StateView, DynamicDeltaBatch, and WireEncoder
    let desc = SchemaDescriptor::new(
        "World",
        vec![
            SchemaField {
                name: "x".into(),
                kind: WireKind::F32,
                flags: FieldFlags::VIEW.bits(),
            },
            SchemaField {
                name: "hp".into(),
                kind: WireKind::U16,
                flags: FieldFlags::OWNER_ONLY.bits(),
            },
        ],
    );

    let mut view = StateView::new();
    let visible_ids: Vec<u32> = (1..=64).collect();
    let mut entered = Vec::with_capacity(64);
    let mut exited = Vec::with_capacity(64);

    // Warmup update_visible (both steady state and alternating visible sets)
    view.update_visible(&visible_ids, &mut entered, &mut exited);
    view.update_visible(&visible_ids, &mut entered, &mut exited);

    let batch = DynamicDeltaBatch {
        tick: 100,
        ack_seq: 5,
        updated: (1..=100)
            .map(|id| EntityPatch {
                entity_id: id,
                patches: vec![
                    FieldPatch {
                        field_idx: 0,
                        op: PatchOp::Set(WireValue::F32(id as f32)),
                    },
                    FieldPatch {
                        field_idx: 1,
                        op: PatchOp::Set(WireValue::U16(100)),
                    },
                ],
            })
            .collect(),
        removed: vec![200, 201],
    };

    let mut out_batch = DynamicDeltaBatch {
        tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(100),
        removed: Vec::with_capacity(16),
    };

    // Warmup filter_batch_for_view_into so Vec capacities are pre-allocated
    filter_batch_for_view_into(&batch, &desc, &view, Some(1), &mut out_batch);

    let mut encoder = WireEncoder::new();
    let msg = WireMessage::Delta(out_batch.clone());
    let _ = encoder.encode(&msg);

    let mut acc = PriorityAccumulator::with_capacity(128);
    for id in 1..=64u32 {
        acc.accumulate_distance(id, id as f32 * 2.0, 100.0);
    }
    let mut dirty = DirtyMask::default();
    dirty.mark(0);
    dirty.mark(5);
    dirty.mark(63);

    // ─── Measure hot-path allocations ────────────────────────────────────────
    let before = dhat::HeapStats::get();

    for _ in 0..50 {
        view.update_visible(&visible_ids, &mut entered, &mut exited);
        filter_batch_for_view_into(&batch, &desc, &view, Some(1), &mut out_batch);
        let _encoded = encoder.encode(&msg);
        for id in 1..=64u32 {
            acc.accumulate_distance(id, id as f32 * 2.0, 100.0);
        }
        let _dirty_count: usize = dirty.iter_dirty().count();
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in schema hot paths, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
