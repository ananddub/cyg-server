//! DHAT heap-allocation verification for `engine-schema` 60Hz/128Hz hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use engine_constants::MAX_SNAPSHOT_BYTES;
use engine_schema::{
    DirtyMask, DynamicDeltaBatch, EntityPatch, FieldFlags, FieldPatch, PatchOp,
    PriorityAccumulator, SchemaDescriptor, SchemaField, SchemaError, StateView, WireEncoder,
    WireKind, WireMessage, WireValue, decompress_snapshot, filter_batch_for_view_into,
    partition_owner_fields_into,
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

    // Warmup filter_batch_for_view_into & partition_owner_fields_into so Vec capacities are pre-allocated
    filter_batch_for_view_into(&batch, &desc, &view, Some(1), &mut out_batch);
    let mut part_pub = DynamicDeltaBatch {
        tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(100),
        removed: Vec::with_capacity(16),
    };
    let mut part_own = DynamicDeltaBatch {
        tick: 0,
        ack_seq: 0,
        updated: Vec::with_capacity(1),
        removed: Vec::new(),
    };
    partition_owner_fields_into(&batch, &desc, 1, &mut part_pub, &mut part_own);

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
        partition_owner_fields_into(&batch, &desc, 1, &mut part_pub, &mut part_own);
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

    // ─── Malformed snapshot headers must never reserve large buffers ─────────
    // Regression for the decompression-bomb finding: a crafted 4-byte size
    // prefix (up to u32::MAX ~ 4 GiB) used to be reserved up front by
    // lz4_flex before the decompression failed. The cap must reject the
    // header while allocating only a few bytes.
    let before = dhat::HeapStats::get();
    for declared in [u32::MAX, u32::MAX / 2, (MAX_SNAPSHOT_BYTES + 1) as u32] {
        let mut bomb = declared.to_le_bytes().to_vec();
        bomb.extend_from_slice(&[0xFF; 16]);
        assert!(matches!(
            decompress_snapshot(&bomb),
            Err(SchemaError::SnapshotTooLarge { .. })
        ));
    }
    let after = dhat::HeapStats::get();
    let bomb_bytes = after.total_bytes - before.total_bytes;
    assert!(
        bomb_bytes < 4_096,
        "oversized snapshot headers allocated {bomb_bytes} bytes; the size cap must reject before allocating"
    );
}
