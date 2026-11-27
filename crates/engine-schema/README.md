# `engine-schema`

Dynamic Colyseus/WASM state-sync schema descriptors, `DirtyMask` field-patch deltas, Quake III arbitrary baseline delta compression, per-client `StateView` visibility filtering, Gaffer Priority Accumulator bandwidth budgeting, and LZ4 snapshots.

---

## Architecture & Purpose

`engine-schema` forms the complete server-to-client state replication pipeline:
1. **Schema & Wire Codec (`descriptor.rs`, `packet.rs`):** Self-describing schemas with `bitcode` encoding, 64-bit hardware `DirtyMask`, reliability splitting (`Reliable` vs `Unreliable`), and `lz4_flex` full snapshots.
2. **Arbitrary Baseline Delta Compression (`history.rs`):** Quake III / Gaffer ring buffer (`SnapshotHistory`) diffing against each client's last acknowledged tick, with automatic full-snapshot fallback if the baseline was evicted.
3. **Visibility Filtering (`view.rs`):** Zero-allocation `StateView` filtering `PRIVATE`, `OWNER_ONLY`, and `VIEW`-scoped fields.
4. **Bandwidth Budgeting (`priority.rs`):** Gaffer on Games `PriorityAccumulator` + `BandwidthBudgeter` packing entities into MTU limits (`1200` bytes) with zero entity starvation and dynamic AIMD congestion scaling.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting all descriptors, codecs, history, priority, and view APIs. |
| [`src/descriptor.rs`](src/descriptor.rs) | `SchemaDescriptor`, `SchemaField`, `WireKind`, `JoinOptionsMeta`, `wire_hash`. |
| [`src/flags.rs`](src/flags.rs) | `FieldFlags` (`PRIVATE`, `OWNER_ONLY`, `VIEW`, `UNRELIABLE`, etc.). |
| [`src/packet.rs`](src/packet.rs) | `DynamicDeltaBatch`, `BaselineDeltaBatch`, `EntityPatch`, `FieldPatch`, `PatchOp`, `DirtyMask`, `WireEncoder`, `compress_snapshot`. |
| [`src/history.rs`](src/history.rs) | `SnapshotHistory`, `TickSnapshot`, `diff_baseline_into`, `apply_baseline_delta`. |
| [`src/view.rs`](src/view.rs) | `StateView`, `filter_batch_for_view`, `filter_batch_for_view_into`. |
| [`src/priority.rs`](src/priority.rs) | `PriorityAccumulator`, `BandwidthBudgeter`, `BandwidthBudgetConfig`. |
| [`src/error.rs`](src/error.rs) | `SchemaError` validation and decoding errors. |

---

## Testing

```bash
cargo test -p engine-schema
```
Includes `proptest` fuzzing for schema descriptors, baseline delta equivalence, `StateView` enter/exit invariants, and MTU budget compliance.
