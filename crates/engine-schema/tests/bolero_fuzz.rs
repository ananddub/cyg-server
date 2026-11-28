//! Bolero fuzzing & property harnesses for `engine-schema` untrusted wire boundaries.
//!
//! Runs automatically under `cargo test -p engine-schema --test bolero_fuzz`
//! and can be driven by libFuzzer/AFL/Kani via `cargo bolero test`.

use engine_schema::{
    BandwidthBudgetConfig, BandwidthBudgeter, BaselineDeltaBatch, DynamicDeltaBatch, EntityPatch,
    FieldFlags, FieldPatch, PatchOp, PriorityAccumulator, SchemaDescriptor, SchemaField,
    SnapshotHistory, StateView, WireKind, WireValue, apply_baseline_delta, decode_wire,
    decompress_snapshot, filter_batch_for_view_into, split_by_reliability,
};
use rustc_hash::FxHashMap;

#[test]
fn fuzz_schema_descriptor_wire_and_lz4() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let _ = SchemaDescriptor::decode(bytes);
        let _ = decode_wire(bytes);
        let _ = decompress_snapshot(bytes);
    });
}

#[test]
fn fuzz_bandwidth_budgeter_never_exceeds_payload() {
    bolero::check!()
        .with_type::<(u16, u8)>()
        .for_each(|&(raw_max_bytes, raw_count)| {
            let max_packet_bytes = raw_max_bytes as usize;
            let count = (raw_count % 32) as u32;

            let mut budgeter = BandwidthBudgeter::new(BandwidthBudgetConfig {
                max_packet_bytes,
                packet_header_overhead_bytes: 28,
                batch_preamble_bytes: 16,
                safety_margin_bytes: 16,
                max_entities_per_packet: 64,
            });
            let mut acc = PriorityAccumulator::new();

            let updated: Vec<EntityPatch> = (1..=count)
                .map(|id| {
                    acc.accumulate(id, id as f32 * 3.0);
                    EntityPatch {
                        entity_id: id,
                        patches: vec![FieldPatch {
                            field_idx: 0,
                            op: PatchOp::Set(WireValue::U32(id)),
                        }],
                    }
                })
                .collect();

            let batch = DynamicDeltaBatch {
                tick: 1,
                ack_seq: 1,
                updated,
                removed: Vec::new(),
            };

            let out = budgeter.budget_delta_batch(&batch, &mut acc, None);
            let wire_bytes: usize = out.updated.iter().map(|e| bitcode::encode(e).len()).sum();
            assert!(wire_bytes <= budgeter.available_payload_budget());
        });
}

#[test]
fn fuzz_baseline_delta_history_roundtrip() {
    bolero::check!()
        .with_type::<(u8, u8, Vec<(u8, u32)>)>()
        .for_each(|(cap_raw, base_idx, mutations)| {
            let cap = ((cap_raw % 16) + 2) as usize;
            let mut history = SnapshotHistory::new(cap);
            let mut world: FxHashMap<u32, FxHashMap<u8, WireValue>> = FxHashMap::default();

            for t in 1..=8u64 {
                for &(eid_raw, val) in mutations.iter().take(6) {
                    let eid = (eid_raw % 6) as u32 + 1;
                    if val % 5 == 0 {
                        world.remove(&eid);
                    } else {
                        let fields = world.entry(eid).or_default();
                        fields.insert(0, WireValue::U32(val.wrapping_add(t as u32)));
                    }
                }
                history.record(t, world.clone(), FxHashMap::default());
            }

            let base_tick = ((base_idx % 8) + 1) as u64;
            let target_tick = 8u64;
            let mut batch = BaselineDeltaBatch {
                base_tick: 0,
                target_tick: 0,
                ack_seq: 1,
                updated: Vec::new(),
                spawned: Vec::new(),
                despawned: Vec::new(),
            };

            let is_delta = history.diff_baseline_into(base_tick, target_tick, 1, &mut batch);
            let mut client_state = if is_delta {
                history.get(base_tick).unwrap().entities.clone()
            } else {
                FxHashMap::default()
            };
            apply_baseline_delta(&mut client_state, &batch);
            assert_eq!(client_state, history.get(target_tick).unwrap().entities);
        });
}

#[test]
fn fuzz_view_filter_and_reliability_split() {
    let desc = SchemaDescriptor::new(
        "FuzzView",
        vec![
            SchemaField {
                name: "pub_u32".into(),
                kind: WireKind::U32,
                flags: FieldFlags::UNRELIABLE.bits(),
            },
            SchemaField {
                name: "view_u32".into(),
                kind: WireKind::U32,
                flags: FieldFlags::VIEW.bits(),
            },
            SchemaField {
                name: "owner_u32".into(),
                kind: WireKind::U32,
                flags: FieldFlags::OWNER_ONLY.bits(),
            },
            SchemaField {
                name: "priv_u32".into(),
                kind: WireKind::U32,
                flags: FieldFlags::PRIVATE.bits(),
            },
        ],
    );

    bolero::check!()
        .with_type::<(Vec<u8>, Vec<u8>)>()
        .for_each(|(visible_raw, entity_raw)| {
            let visible: Vec<u32> = visible_raw.iter().map(|&b| (b % 16) as u32 + 1).collect();
            let mut view = StateView::new();
            let mut entered = Vec::new();
            let mut exited = Vec::new();
            view.update_visible(&visible, &mut entered, &mut exited);

            let updated: Vec<EntityPatch> = entity_raw
                .iter()
                .take(16)
                .map(|&b| {
                    let eid = (b % 16) as u32 + 1;
                    EntityPatch {
                        entity_id: eid,
                        patches: (0..4u8)
                            .map(|fidx| FieldPatch {
                                field_idx: fidx,
                                op: PatchOp::Set(WireValue::U32(b as u32)),
                            })
                            .collect(),
                    }
                })
                .collect();

            let batch = DynamicDeltaBatch {
                tick: 1,
                ack_seq: 1,
                updated,
                removed: Vec::new(),
            };

            let mut filtered = DynamicDeltaBatch {
                tick: 0,
                ack_seq: 0,
                updated: Vec::new(),
                removed: Vec::new(),
            };
            filter_batch_for_view_into(&batch, &desc, &view, Some(1), &mut filtered);

            // Private field (idx 3) must NEVER leak
            for ent in &filtered.updated {
                assert!(ent.patches.iter().all(|p| p.field_idx != 3));
                if ent.entity_id != 1 {
                    assert!(ent.patches.iter().all(|p| p.field_idx != 2));
                }
            }

            let total_before: usize = filtered.updated.iter().map(|e| e.patches.len()).sum();
            let split = split_by_reliability(filtered, &desc);
            let total_rel: usize = split.reliable.updated.iter().map(|e| e.patches.len()).sum();
            let total_unrel: usize = split.unreliable.updated.iter().map(|e| e.patches.len()).sum();
            assert_eq!(total_before, total_rel + total_unrel);
        });
}
