use super::*;
use engine_constants::MAX_SNAPSHOT_BYTES;
use rustc_hash::FxHashMap;

// ─── ADVERSARIAL: schema descriptor decoder must survive arbitrary bytes ─────
#[test]
fn adversarial_schema_descriptor_fuzz_never_panics() {
    let mut state = 0xDEAD_BEEF_CAFE_1234u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for len in 0..1024usize {
        let buf: Vec<u8> = (0..len).map(|_| (next() & 0xFF) as u8).collect();
        let _ = SchemaDescriptor::decode(&buf);
    }
}

#[test]
fn dirty_mask_zero_alloc_bit_tracking() {
    let mut mask = DirtyMask::default();
    assert!(mask.is_empty());

    mask.mark(0);
    mask.mark(5);
    mask.mark(63);
    mask.mark(64); // safely ignored

    assert!(mask.is_dirty(0));
    assert!(mask.is_dirty(5));
    assert!(mask.is_dirty(63));
    assert!(!mask.is_dirty(2));

    let dirty: Vec<u8> = mask.iter_dirty().collect();
    assert_eq!(dirty, vec![0, 5, 63]);

    mask.clear();
    assert!(mask.is_empty());
}

#[test]
fn dynamic_field_patch_and_collection_ops_roundtrip() {
    let delta = WireMessage::Delta(DynamicDeltaBatch {
        tick: 42,
        ack_seq: 10,
        updated: vec![EntityPatch {
            entity_id: 1,
            patches: vec![
                FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::Vec3([10.0, 2.0, -5.0])),
                },
                FieldPatch {
                    field_idx: 1,
                    op: PatchOp::MapSet {
                        key: "gold".into(),
                        value: WireValue::U32(500),
                    },
                },
                FieldPatch {
                    field_idx: 2,
                    op: PatchOp::ArrayPush(WireValue::U16(99)),
                },
            ],
        }],
        removed: vec![],
    });
    assert_eq!(decode_wire(&encode_wire(&delta)).unwrap(), delta);

    let raw_input = WireMessage::Input {
        seq: 77,
        payload: vec![9, 8, 7, 6],
    };
    assert_eq!(decode_wire(&encode_wire(&raw_input)).unwrap(), raw_input);
}

#[test]
fn split_by_reliability_and_owner_only_filtering() {
    let desc = SchemaDescriptor::new(
        "Player",
        vec![
            SchemaField {
                name: "pos".into(),
                kind: WireKind::Vec2,
                flags: FieldFlags::UNRELIABLE.bits(),
            },
            SchemaField {
                name: "hp".into(),
                kind: WireKind::U8,
                flags: FieldFlags::empty().bits(),
            },
            SchemaField {
                name: "hand_cards".into(),
                kind: WireKind::Bytes,
                flags: FieldFlags::OWNER_ONLY.bits(),
            },
            SchemaField {
                name: "server_secret".into(),
                kind: WireKind::U32,
                flags: FieldFlags::PRIVATE.bits(),
            },
        ],
    );

    let batch = DynamicDeltaBatch {
        tick: 100,
        ack_seq: 5,
        updated: vec![
            EntityPatch {
                entity_id: 1,
                patches: vec![
                    FieldPatch {
                        field_idx: 0,
                        op: PatchOp::Set(WireValue::Vec2([1.0, 2.0])),
                    },
                    FieldPatch {
                        field_idx: 1,
                        op: PatchOp::Set(WireValue::U8(90)),
                    },
                    FieldPatch {
                        field_idx: 2,
                        op: PatchOp::Set(WireValue::Bytes(vec![7, 8])),
                    },
                    FieldPatch {
                        field_idx: 3,
                        op: PatchOp::Set(WireValue::U32(9999)),
                    },
                ],
            },
            EntityPatch {
                entity_id: 2,
                patches: vec![FieldPatch {
                    field_idx: 2,
                    op: PatchOp::Set(WireValue::Bytes(vec![1, 2])),
                }],
            },
        ],
        removed: vec![99],
    };

    // 1. Public vs OWNER_ONLY partition for entity 1 (PRIVATE field 3 stripped, entity 2's cards hidden!)
    let (public, owner) = partition_owner_fields(&batch, &desc, 1);
    assert_eq!(public.updated.len(), 1);
    assert_eq!(public.updated[0].patches.len(), 2); // pos + hp only
    assert_eq!(owner.updated.len(), 1);
    assert_eq!(owner.updated[0].entity_id, 1);
    assert_eq!(owner.updated[0].patches[0].field_idx, 2); // hand_cards for entity 1 only

    // 2. Reliable vs Unreliable split (moves batch by value with zero clones)
    let split = split_by_reliability(batch, &desc);
    assert_eq!(split.unreliable.updated[0].patches.len(), 1);
    assert_eq!(split.unreliable.updated[0].patches[0].field_idx, 0);
    assert_eq!(split.reliable.removed, vec![99]);
    assert_eq!(split.reliable.updated[0].patches.len(), 3);

    // 3. Reusable WireEncoder scratch buffer
    let mut enc = WireEncoder::new();
    let msg = WireMessage::Delta(split.reliable);
    let encoded_bytes = enc.encode_bytes(&msg);
    assert_eq!(decode_wire(&encoded_bytes).unwrap(), msg);
}

#[test]
fn schema_descriptor_validates_field_types_and_magic() {
    let fields = vec![
        SchemaField {
            name: "pos".into(),
            kind: WireKind::Vec3,
            flags: FieldFlags::UNRELIABLE.bits(),
        },
        SchemaField {
            name: "score".into(),
            kind: WireKind::I32,
            flags: FieldFlags::OPTIONAL.bits(),
        },
    ];

    let desc = SchemaDescriptor::new("AnyCustomerEntity", fields.clone());
    assert_eq!(desc.magic, DESCRIPTOR_MAGIC);
    assert_eq!(desc.hash, wire_hash("AnyCustomerEntity", &fields));

    assert!(
        desc.validate_op(0, &PatchOp::Set(WireValue::Vec3([1.0, 2.0, 3.0])))
            .is_ok()
    );
    assert!(matches!(
        desc.validate_op(0, &PatchOp::Set(WireValue::U8(1))),
        Err(SchemaError::FieldMismatch { field_idx: 0 })
    ));
    assert!(matches!(
        desc.validate_op(9, &PatchOp::Set(WireValue::Bool(true))),
        Err(SchemaError::FieldMismatch { field_idx: 9 })
    ));

    let decoded = SchemaDescriptor::decode(&desc.encode()).unwrap();
    assert_eq!(decoded, desc);

    let mut bad_desc = desc;
    bad_desc.magic = *b"NOPE";
    assert!(matches!(
        SchemaDescriptor::decode(&bad_desc.encode()),
        Err(SchemaError::InvalidDescriptor("magic mismatch"))
    ));
}

#[test]
fn lz4_snapshot_compress_and_error_handling() {
    let raw = vec![b'A'; 4096];
    let compressed = compress_snapshot(&raw);
    assert!(compressed.len() < 100);
    assert_eq!(decompress_snapshot(&compressed).unwrap(), raw);
    assert!(matches!(
        decompress_snapshot(&[1, 2, 3]),
        Err(SchemaError::Decompress(_))
    ));
}

#[test]
fn decompress_rejects_oversized_declared_size_before_allocating() {
    // Regression: the 4-byte LZ4 size prefix is untrusted. lz4_flex's
    // decompress_size_prepended reserved the full declared size (up to
    // u32::MAX ~ 4 GiB) from these few input bytes before failing —
    // a memory-amplification DoS. The cap must reject it first.
    for declared in [u32::MAX, u32::MAX / 2, (MAX_SNAPSHOT_BYTES + 1) as u32] {
        let mut bomb = declared.to_le_bytes().to_vec();
        bomb.extend_from_slice(&[0xFF; 16]);
        match decompress_snapshot(&bomb) {
            Err(SchemaError::SnapshotTooLarge { declared: d, .. }) => {
                assert_eq!(d, declared as usize);
            }
            other => panic!("expected SnapshotTooLarge for {declared}, got {other:?}"),
        }
    }
}

#[test]
fn decompress_at_cap_boundary_passes_size_check_then_errors_on_body() {
    // Exactly MAX passes the size gate; the garbage body must then fail as a
    // normal decompression error (not a size rejection).
    let mut payload = (MAX_SNAPSHOT_BYTES as u32).to_le_bytes().to_vec();
    payload.extend_from_slice(&[0u8; 16]);
    assert!(matches!(
        decompress_snapshot(&payload),
        Err(SchemaError::Decompress(_))
    ));
}

#[test]
fn prod_schema_descriptor_empty_and_truncated_bytes_err() {
    assert!(SchemaDescriptor::decode(&[]).is_err());
    assert!(SchemaDescriptor::decode(&[0x01]).is_err());
    assert!(SchemaDescriptor::decode(&[0xFF, 0xFF, 0xFF]).is_err());
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_lz4_snapshot_roundtrip(raw in prop::collection::vec(any::<u8>(), 0..4096)) {
            let compressed = compress_snapshot(&raw);
            let decompressed = decompress_snapshot(&compressed).unwrap();
            prop_assert_eq!(decompressed, raw);
        }

        #[test]
        fn proptest_schema_and_decompress_arbitrary_bytes_never_panics(
            data in prop::collection::vec(any::<u8>(), 0..512)
        ) {
            let _ = SchemaDescriptor::decode(&data);
            let _ = decompress_snapshot(&data);
            let _ = decode_wire(&data);
        }

        #[test]
        fn proptest_dirty_mask_mark_iter_and_clear_invariant(
            indices in prop::collection::vec(0u8..128, 0..64)
        ) {
            use std::collections::BTreeSet;
            let mut mask = DirtyMask::default();
            let mut expected = BTreeSet::new();
            for idx in indices {
                mask.mark(idx);
                if idx < 64 {
                    expected.insert(idx);
                }
            }
            for idx in 0u8..64 {
                prop_assert_eq!(mask.is_dirty(idx), expected.contains(&idx));
            }
            let got: Vec<u8> = mask.iter_dirty().collect();
            let exp_vec: Vec<u8> = expected.into_iter().collect();
            prop_assert_eq!(got, exp_vec);
            mask.clear();
            prop_assert!(mask.is_empty());
        }

        #[test]
        fn proptest_schema_descriptor_encode_decode_roundtrip(
            name in ".{1,32}",
            field_specs in prop::collection::vec(
                (".{1,16}", 0usize..6, any::<bool>(), any::<bool>()),
                0..12
            )
        ) {
            let kinds = [
                WireKind::Bool,
                WireKind::U16,
                WireKind::U32,
                WireKind::F32,
                WireKind::String,
                WireKind::Vec3,
            ];
            let fields: Vec<SchemaField> = field_specs
                .into_iter()
                .map(|(fname, k_idx, unreliable, owner_only)| {
                    let mut flags = FieldFlags::empty();
                    if unreliable {
                        flags |= FieldFlags::UNRELIABLE;
                    }
                    if owner_only {
                        flags |= FieldFlags::OWNER_ONLY;
                    }
                    SchemaField {
                        name: fname,
                        kind: kinds[k_idx],
                        flags: flags.bits(),
                    }
                })
                .collect();

            let desc = SchemaDescriptor::new(name, fields);
            let decoded = SchemaDescriptor::decode(&desc.encode()).unwrap();
            prop_assert_eq!(decoded, desc);
        }

        #[test]
        fn proptest_wire_message_input_and_delta_roundtrip(
            tick in any::<u64>(),
            ack_seq in any::<u16>(),
            seq in any::<u16>(),
            payload in prop::collection::vec(any::<u8>(), 0..256),
            entity_id in any::<u32>(),
            val in any::<u32>(),
        ) {
            let input_msg = WireMessage::Input {
                seq: seq as u32,
                payload: payload.clone(),
            };
            prop_assert_eq!(decode_wire(&encode_wire(&input_msg)).unwrap(), input_msg);

            let delta_msg = WireMessage::Delta(DynamicDeltaBatch {
                tick,
                ack_seq: ack_seq as u32,
                updated: vec![EntityPatch {
                    entity_id,
                    patches: vec![FieldPatch {
                        field_idx: 0,
                        op: PatchOp::Set(WireValue::U32(val)),
                    }],
                }],
                removed: vec![],
            });
            let mut enc = WireEncoder::new();
            let bytes = enc.encode_bytes(&delta_msg);
            prop_assert_eq!(decode_wire(&bytes).unwrap(), delta_msg);
        }

        #[test]
        fn proptest_split_by_reliability_conserves_all_patches(
            reliable_flags in prop::collection::vec(any::<bool>(), 1..10),
            patch_indices in prop::collection::vec(0u8..10, 1..20),
        ) {
            let fields: Vec<SchemaField> = reliable_flags
                .iter()
                .enumerate()
                .map(|(i, &rel)| SchemaField {
                    name: format!("f{i}"),
                    kind: WireKind::U32,
                    flags: if rel {
                        FieldFlags::empty().bits()
                    } else {
                        FieldFlags::UNRELIABLE.bits()
                    },
                })
                .collect();
            let desc = SchemaDescriptor::new("PropEntity", fields);

            let patches: Vec<FieldPatch> = patch_indices
                .into_iter()
                .map(|idx| FieldPatch {
                    field_idx: idx % (reliable_flags.len() as u8),
                    op: PatchOp::Set(WireValue::U32(42)),
                })
                .collect();
            let total = patches.len();
            let batch = DynamicDeltaBatch {
                tick: 1,
                ack_seq: 1,
                updated: vec![EntityPatch {
                    entity_id: 1,
                    patches,
                }],
                removed: vec![99],
            };

            let split = split_by_reliability(batch, &desc);
            let rel_count: usize = split
                .reliable
                .updated
                .iter()
                .map(|e| e.patches.len())
                .sum();
            let unrel_count: usize = split
                .unreliable
                .updated
                .iter()
                .map(|e| e.patches.len())
                .sum();
            prop_assert_eq!(rel_count + unrel_count, total);
        }
    }
}

#[test]
fn state_view_filters_view_owner_and_private_fields_and_tracks_enter_exit() {
    let desc = SchemaDescriptor::new(
        "Player",
        vec![
            SchemaField {
                name: "x".into(),
                kind: WireKind::F32,
                flags: FieldFlags::VIEW.bits(),
            },
            SchemaField {
                name: "hand".into(),
                kind: WireKind::U32,
                flags: FieldFlags::OWNER_ONLY.bits(),
            },
            SchemaField {
                name: "secret".into(),
                kind: WireKind::U32,
                flags: FieldFlags::PRIVATE.bits(),
            },
            SchemaField {
                name: "score".into(),
                kind: WireKind::U32,
                flags: FieldFlags::empty().bits(),
            },
        ],
    );

    let mut view = StateView::new();
    let mut entered = Vec::new();
    let mut exited = Vec::new();
    view.update_visible(&[1, 2], &mut entered, &mut exited);
    assert_eq!(entered, vec![1, 2]);
    assert!(exited.is_empty());

    let batch = DynamicDeltaBatch {
        tick: 10,
        ack_seq: 1,
        updated: vec![
            EntityPatch {
                entity_id: 1,
                patches: vec![
                    FieldPatch { field_idx: 0, op: PatchOp::Set(WireValue::F32(1.0)) },
                    FieldPatch { field_idx: 1, op: PatchOp::Set(WireValue::U32(99)) },
                    FieldPatch { field_idx: 2, op: PatchOp::Set(WireValue::U32(77)) },
                ],
            },
            EntityPatch {
                entity_id: 3, // NOT in StateView!
                patches: vec![
                    FieldPatch { field_idx: 0, op: PatchOp::Set(WireValue::F32(3.0)) },
                    FieldPatch { field_idx: 3, op: PatchOp::Set(WireValue::U32(5)) },
                ],
            },
        ],
        removed: vec![],
    };

    // Viewer owns entity 1 -> sees entity 1's VIEW + OWNER_ONLY (not PRIVATE),
    // and for entity 3 (outside view) sees only non-VIEW `score` (field 3).
    let filtered = filter_batch_for_view(&batch, &desc, &view, Some(1));
    assert_eq!(filtered.updated.len(), 2);
    assert_eq!(filtered.updated[0].patches.len(), 2);
    assert_eq!(filtered.updated[1].patches.len(), 1);
    assert_eq!(filtered.updated[1].patches[0].field_idx, 3);

    // Move view to [2, 3] -> 3 enters, 1 exits.
    view.update_visible(&[2, 3], &mut entered, &mut exited);
    assert_eq!(entered, vec![3]);
    assert_eq!(exited, vec![1]);
}

mod view_prop_tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    proptest! {
        #[test]
        fn proptest_state_view_enter_exit_disjoint_and_exact_count(
            seq1 in prop::collection::vec(1u32..50, 0..30),
            seq2 in prop::collection::vec(1u32..50, 0..30),
        ) {
            let mut view = StateView::new();
            let mut entered = Vec::new();
            let mut exited = Vec::new();
            view.update_visible(&seq1, &mut entered, &mut exited);
            let set1: BTreeSet<u32> = seq1.iter().copied().collect();
            prop_assert_eq!(view.visible_count(), set1.len());

            view.update_visible(&seq2, &mut entered, &mut exited);
            let set2: BTreeSet<u32> = seq2.iter().copied().collect();
            prop_assert_eq!(view.visible_count(), set2.len());
            for id in &entered {
                prop_assert!(!exited.contains(id));
                prop_assert!(set2.contains(id) && !set1.contains(id));
            }
            for id in &exited {
                prop_assert!(!entered.contains(id));
                prop_assert!(set1.contains(id) && !set2.contains(id));
            }
        }

        #[test]
        fn proptest_baseline_delta_diff_and_apply_matches_exact_target(
            num_ticks in 2usize..20,
        ) {
            let mut history = SnapshotHistory::new(64);
            let mut state = FxHashMap::default();

            for t in 1..=num_ticks as u64 {
                // Mutate some entities
                let mut ent1 = FxHashMap::default();
                ent1.insert(0, WireValue::F32(t as f32 * 10.0));
                ent1.insert(1, WireValue::U32((t % 5) as u32));
                state.insert(1, ent1);

                if t >= 3 && t < 10 {
                    let mut ent2 = FxHashMap::default();
                    ent2.insert(0, WireValue::Vec3([t as f32, 0.0, 1.0]));
                    state.insert(2, ent2);
                } else {
                    state.remove(&2);
                }

                history.record(t, state.clone(), FxHashMap::default());
            }

            let base_tick = 1u64;
            let target_tick = num_ticks as u64;
            let mut batch = BaselineDeltaBatch {
                base_tick: 0,
                target_tick: 0,
                ack_seq: 1,
                updated: Vec::new(),
                spawned: Vec::new(),
                despawned: Vec::new(),
            };

            let is_delta = history.diff_baseline_into(base_tick, target_tick, 1, &mut batch);
            prop_assert!(is_delta);

            // Client starts with base state (at tick 1)
            let mut client_state = history.get(base_tick).unwrap().entities.clone();

            // Client applies single baseline delta packet (leaping directly from 1 to target_tick)
            apply_baseline_delta(&mut client_state, &batch);

            // Reconstructed state must 100% identically match server target state!
            let target_state = &history.get(target_tick).unwrap().entities;
            prop_assert_eq!(&client_state, target_state);
        }
    }
}

// ─── Quake 3 / Gaffer Baseline Delta Tests ────────────────────────────────────

#[test]
fn baseline_delta_diff_across_multiple_ticks_catches_up_identical_to_continuous() {
    let mut history = SnapshotHistory::new(32);

    // Tick 100: Player at (10, 0, 0), HP 100
    let mut t100 = FxHashMap::default();
    let mut p1 = FxHashMap::default();
    p1.insert(0, WireValue::Vec3([10.0, 0.0, 0.0]));
    p1.insert(1, WireValue::F32(100.0));
    t100.insert(1, p1);
    history.record(100, t100.clone(), FxHashMap::default());

    // Ticks 101..104: Fluctuations and movement
    for t in 101..=104 {
        let mut t_state = FxHashMap::default();
        let mut p = FxHashMap::default();
        p.insert(0, WireValue::Vec3([10.0 + (t - 100) as f32, 0.0, 0.0]));
        p.insert(1, WireValue::F32(100.0 - (t - 100) as f32));
        t_state.insert(1, p);
        history.record(t, t_state, FxHashMap::default());
    }

    // Tick 105: Final position (20, 5, 0), HP 85
    let mut t105 = FxHashMap::default();
    let mut p1_final = FxHashMap::default();
    p1_final.insert(0, WireValue::Vec3([20.0, 5.0, 0.0]));
    p1_final.insert(1, WireValue::F32(85.0));
    t105.insert(1, p1_final);
    history.record(105, t105.clone(), FxHashMap::default());

    // Client is stuck at tick 100. Server computes delta(100 -> 105)
    let mut batch = BaselineDeltaBatch {
        base_tick: 0,
        target_tick: 0,
        ack_seq: 10,
        updated: Vec::new(),
        spawned: Vec::new(),
        despawned: Vec::new(),
    };
    let ok = history.diff_baseline_into(100, 105, 10, &mut batch);
    assert!(ok);
    assert_eq!(batch.base_tick, 100);
    assert_eq!(batch.target_tick, 105);
    assert_eq!(batch.updated.len(), 1);
    assert_eq!(batch.updated[0].patches.len(), 2);
    assert!(batch.spawned.is_empty());
    assert!(batch.despawned.is_empty());

    // Client applies the delta directly onto state 100
    let mut client_state = t100;
    apply_baseline_delta(&mut client_state, &batch);

    // Client state is now 100% equal to server state at 105!
    assert_eq!(client_state, t105);
}

#[test]
fn baseline_delta_spawn_and_despawn_tracking() {
    let mut history = SnapshotHistory::new(16);

    // Tick 10: Entity 1 and Entity 2 exist
    let mut s10 = FxHashMap::default();
    let mut e1 = FxHashMap::default();
    e1.insert(0, WireValue::U32(100));
    s10.insert(1, e1);
    let mut e2 = FxHashMap::default();
    e2.insert(0, WireValue::U32(200));
    s10.insert(2, e2);
    history.record(10, s10, FxHashMap::default());

    // Tick 15: Entity 2 despawned, Entity 3 spawned, Entity 1 updated
    let mut s15 = FxHashMap::default();
    let mut e1_new = FxHashMap::default();
    e1_new.insert(0, WireValue::U32(150));
    s15.insert(1, e1_new);
    let mut e3 = FxHashMap::default();
    e3.insert(0, WireValue::U32(300));
    s15.insert(3, e3);
    history.record(15, s15.clone(), FxHashMap::default());

    let mut batch = BaselineDeltaBatch {
        base_tick: 0,
        target_tick: 0,
        ack_seq: 1,
        updated: Vec::new(),
        spawned: Vec::new(),
        despawned: Vec::new(),
    };
    assert!(history.diff_baseline_into(10, 15, 1, &mut batch));

    assert_eq!(batch.updated.len(), 1);
    assert_eq!(batch.updated[0].entity_id, 1);
    assert_eq!(batch.spawned.len(), 1);
    assert_eq!(batch.spawned[0].entity_id, 3);
    assert_eq!(batch.despawned, vec![2]);

    let mut client = history.get(10).unwrap().entities.clone();
    apply_baseline_delta(&mut client, &batch);
    assert_eq!(client, s15);
}

#[test]
fn baseline_delta_evicted_tick_falls_back_to_full_snapshot() {
    // Ring buffer of size 4
    let mut history = SnapshotHistory::new(4);
    for t in 1..=6 {
        let mut s = FxHashMap::default();
        let mut e = FxHashMap::default();
        e.insert(0, WireValue::U32(t as u32));
        s.insert(1, e);
        history.record(t, s, FxHashMap::default());
    }

    // Tick 1 and 2 were evicted! Only 3, 4, 5, 6 remain.
    assert!(!history.has_tick(1));
    assert!(!history.has_tick(2));
    assert!(history.has_tick(3));

    let mut batch = BaselineDeltaBatch {
        base_tick: 0,
        target_tick: 0,
        ack_seq: 1,
        updated: Vec::new(),
        spawned: Vec::new(),
        despawned: Vec::new(),
    };

    // Client requests delta against evicted tick 1 -> returns false and emits full snapshot
    let ok = history.diff_baseline_into(1, 6, 1, &mut batch);
    assert!(!ok);
    assert_eq!(batch.base_tick, 0); // Full snapshot marker!
    assert!(batch.is_full_snapshot());
    assert_eq!(batch.spawned.len(), 1);
    assert_eq!(batch.spawned[0].entity_id, 1);

    // Client with empty or stale state applies full snapshot
    let mut client = FxHashMap::default();
    apply_baseline_delta(&mut client, &batch);
    assert_eq!(client, history.get(6).unwrap().entities);
}


// ─── PRIORITY ACCUMULATOR & BANDWIDTH BUDGETING TESTS ────────────────────────

#[test]
fn priority_accumulator_distance_and_interaction_scoring() {
    let mut acc = PriorityAccumulator::new();

    // Distance decay: closer object (10.0m) gets higher priority than distant object (50.0m)
    acc.accumulate_distance(1, 10.0, 100.0); // 100 / 10 = 10.0
    acc.accumulate_distance(2, 50.0, 100.0); // 100 / 50 = 2.0

    assert!((acc.get_priority(1) - 10.0).abs() < 1e-4);
    assert!((acc.get_priority(2) - 2.0).abs() < 1e-4);
    assert!(acc.get_priority(1) > acc.get_priority(2));

    // Interaction scoring: interacting object gets a boost
    acc.accumulate_interaction(3, true, 50.0, 1.0);
    acc.accumulate_interaction(4, false, 50.0, 1.0);
    assert_eq!(acc.get_priority(3), 50.0);
    assert_eq!(acc.get_priority(4), 1.0);

    // Accumulation over 2 frames
    acc.accumulate(1, 10.0);
    assert!((acc.get_priority(1) - 20.0).abs() < 1e-4);

    // Reset clears priority for sent entity
    acc.reset(1);
    assert_eq!(acc.get_priority(1), 0.0);
    // Entity 2 was not reset
    assert!((acc.get_priority(2) - 2.0).abs() < 1e-4);
}

#[test]
fn bandwidth_budgeter_enforces_payload_limit_and_orders_by_priority() {
    let config = BandwidthBudgetConfig {
        max_packet_bytes: 400,
        packet_header_overhead_bytes: 28,
        batch_preamble_bytes: 16,
        safety_margin_bytes: 16,
        max_entities_per_packet: 10,
    };
    let mut budgeter = BandwidthBudgeter::new(config);
    let mut acc = PriorityAccumulator::new();

    // Create 15 entity updates
    let mut updated = Vec::new();
    for id in 1..=15 {
        // Higher IDs get higher accumulated priority
        acc.set_priority(id, id as f32 * 10.0);
        updated.push(EntityPatch {
            entity_id: id,
            patches: vec![
                FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::U32(id * 100)),
                },
                FieldPatch {
                    field_idx: 1,
                    op: PatchOp::Set(WireValue::Str(format!("entity_{}", id))),
                },
            ],
        });
    }

    let batch = DynamicDeltaBatch {
        tick: 100,
        ack_seq: 42,
        updated,
        removed: vec![999],
    };

    let budgeted = budgeter.budget_delta_batch(&batch, &mut acc, None);

    // Check that entities included are in descending priority order
    assert!(!budgeted.updated.is_empty());
    assert!(budgeted.updated.len() <= config.max_entities_per_packet);

    // Highest priority entity was entity 15 (prio 150.0), then 14, 13...
    assert_eq!(budgeted.updated[0].entity_id, 15);
    assert_eq!(budgeted.updated[1].entity_id, 14);

    // Total wire size of the budgeted entities must be <= available payload budget
    let wire_bytes: usize = budgeted
        .updated
        .iter()
        .map(|e| bitcode::encode(e).len())
        .sum();
    assert!(wire_bytes <= budgeter.available_payload_budget());

    // Verified: entities that were included had their priority reset to 0.0
    for ent in &budgeted.updated {
        assert_eq!(acc.get_priority(ent.entity_id), 0.0);
    }

    // Entities that were NOT included preserved their high priority!
    let last_included = budgeted.updated.last().unwrap().entity_id;
    if last_included > 1 {
        let skipped_id = last_included - 1;
        assert!(acc.get_priority(skipped_id) > 0.0);
    }
}

#[test]
fn priority_accumulator_prevents_entity_starvation_over_time() {
    // Gaffer Katamari model test:
    // 1 red active entity with priority 100/tick
    // 3 white idle entities with priority 15/tick
    // Budget allows only 1 entity per tick!
    let config = BandwidthBudgetConfig {
        max_packet_bytes: 85, // Very tight budget: only 1 patch fits!
        packet_header_overhead_bytes: 20,
        batch_preamble_bytes: 10,
        safety_margin_bytes: 5,
        max_entities_per_packet: 1, // Only 1 entity per packet
    };
    let mut budgeter = BandwidthBudgeter::new(config);
    let mut acc = PriorityAccumulator::new();

    let entities = vec![1, 2, 3, 4]; // 1 = red, 2,3,4 = white
    let mut sent_counts = FxHashMap::default();

    // Run simulation for 25 ticks
    for tick in 1..=25 {
        // Red entity accumulates 100 per tick
        acc.accumulate(1, 100.0);
        // White entities accumulate 15 per tick
        acc.accumulate(2, 15.0);
        acc.accumulate(3, 15.0);
        acc.accumulate(4, 15.0);

        let batch = DynamicDeltaBatch {
            tick,
            ack_seq: 1,
            updated: entities
                .iter()
                .map(|&id| EntityPatch {
                    entity_id: id,
                    patches: vec![FieldPatch {
                        field_idx: 0,
                        op: PatchOp::Set(WireValue::U32(tick as u32)),
                    }],
                })
                .collect(),
            removed: Vec::new(),
        };

        let budgeted = budgeter.budget_delta_batch(&batch, &mut acc, None);
        assert_eq!(budgeted.updated.len(), 1);
        let sent_id = budgeted.updated[0].entity_id;
        *sent_counts.entry(sent_id).or_insert(0) += 1;
    }

    // Red was sent frequently because of high baseline priority
    assert!(sent_counts.get(&1).copied().unwrap_or(0) >= 10);

    // But white entities were NEVER starved! Every white entity accumulated enough to be sent!
    assert!(sent_counts.get(&2).copied().unwrap_or(0) >= 1);
    assert!(sent_counts.get(&3).copied().unwrap_or(0) >= 1);
    assert!(sent_counts.get(&4).copied().unwrap_or(0) >= 1);
}

#[test]
fn owner_entity_is_always_promoted_to_front() {
    let mut budgeter = BandwidthBudgeter::with_mtu(1200);
    let mut acc = PriorityAccumulator::new();

    // Owner player entity has 0 distance priority
    acc.set_priority(10, 0.0);
    // Other entity has very high priority
    acc.set_priority(99, 5000.0);

    let batch = DynamicDeltaBatch {
        tick: 1,
        ack_seq: 1,
        updated: vec![
            EntityPatch {
                entity_id: 99,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::Bool(true)),
                }],
            },
            EntityPatch {
                entity_id: 10, // Owner!
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::Bool(true)),
                }],
            },
        ],
        removed: Vec::new(),
    };

    let budgeted = budgeter.budget_delta_batch(&batch, &mut acc, Some(10));
    assert_eq!(budgeted.updated[0].entity_id, 10); // Owner is first!
}

#[test]
fn bandwidth_budgeter_congestion_scale_throttles_payload() {
    let config = BandwidthBudgetConfig {
        max_packet_bytes: 1000,
        packet_header_overhead_bytes: 28,
        batch_preamble_bytes: 16,
        safety_margin_bytes: 16,
        max_entities_per_packet: 100,
    };
    let mut budgeter = BandwidthBudgeter::new(config);
    let nominal_payload = budgeter.available_payload_budget();

    // Apply 50% congestion backoff
    budgeter.apply_congestion_scale(0.5);
    let throttled_payload = budgeter.available_payload_budget();

    assert!(throttled_payload < nominal_payload);
    assert!((throttled_payload as f32) < (nominal_payload as f32 * 0.55));

    // Reset restores nominal
    budgeter.reset_congestion();
    assert_eq!(budgeter.available_payload_budget(), nominal_payload);
}

#[test]
fn baseline_delta_batch_budgeting_prioritizes_spawns_and_updates() {
    let mut budgeter = BandwidthBudgeter::with_mtu(600);
    let mut acc = PriorityAccumulator::new();

    acc.set_priority(1, 10.0);
    acc.set_priority(2, 20.0);

    let batch = BaselineDeltaBatch {
        base_tick: 10,
        target_tick: 15,
        ack_seq: 1,
        updated: vec![
            EntityPatch {
                entity_id: 1,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::I32(100)),
                }],
            },
            EntityPatch {
                entity_id: 2,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::I32(200)),
                }],
            },
        ],
        spawned: vec![EntityPatch {
            entity_id: 3,
            patches: vec![FieldPatch {
                field_idx: 0,
                op: PatchOp::Set(WireValue::I32(300)),
            }],
        }],
        despawned: vec![4],
    };

    let budgeted = budgeter.budget_baseline_delta_batch(&batch, &mut acc, None);

    assert_eq!(budgeted.despawned, vec![4]);
    assert_eq!(budgeted.spawned.len(), 1);
    assert_eq!(budgeted.spawned[0].entity_id, 3);
    assert_eq!(budgeted.updated.len(), 2);
    // Entity 2 had higher priority (20.0 vs 10.0) -> first in updated
    assert_eq!(budgeted.updated[0].entity_id, 2);
    assert_eq!(budgeted.updated[1].entity_id, 1);
}

proptest::proptest! {
    #[test]
    fn proptest_budgeter_never_exceeds_available_payload(
        entity_count in 1..30usize,
        max_bytes in 300..1500usize,
    ) {
        let config = BandwidthBudgetConfig {
            max_packet_bytes: max_bytes,
            packet_header_overhead_bytes: 28,
            batch_preamble_bytes: 16,
            safety_margin_bytes: 16,
            max_entities_per_packet: 50,
        };
        let mut budgeter = BandwidthBudgeter::new(config);
        let mut acc = PriorityAccumulator::new();

        let mut updated = Vec::new();
        for id in 1..=entity_count as u32 {
            acc.accumulate(id, (id as f32) * 5.0);
            updated.push(EntityPatch {
                entity_id: id,
                patches: vec![
                    FieldPatch {
                        field_idx: 0,
                        op: PatchOp::Set(WireValue::U32(id)),
                    },
                ],
            });
        }

        let batch = DynamicDeltaBatch {
            tick: 1,
            ack_seq: 1,
            updated,
            removed: vec![],
        };

        let budgeted = budgeter.budget_delta_batch(&batch, &mut acc, None);
        let wire_size: usize = budgeted.updated.iter().map(|e| bitcode::encode(e).len()).sum();

        proptest::prop_assert!(wire_size <= budgeter.available_payload_budget());
    }
}


// ─── SNAPSHOT HISTORY & BUDGETER EDGE-CASE TESTS ──────────────────────────────

#[test]
fn snapshot_history_invalid_and_missing_ticks_fallback_gracefully() {
    let mut history = SnapshotHistory::new(4);
    let mut s1 = FxHashMap::default();
    let mut e1 = FxHashMap::default();
    e1.insert(0, WireValue::U32(42));
    s1.insert(1, e1);
    history.record(10, s1.clone(), FxHashMap::default());

    let mut batch = BaselineDeltaBatch {
        base_tick: 0,
        target_tick: 0,
        ack_seq: 1,
        updated: Vec::new(),
        spawned: Vec::new(),
        despawned: Vec::new(),
    };

    // Missing target_tick returns false without panicking
    assert!(!history.diff_baseline_into(10, 999, 1, &mut batch));

    // base_tick >= target_tick falls back to full snapshot of target_tick
    assert!(!history.diff_baseline_into(20, 10, 1, &mut batch));
    assert!(batch.is_full_snapshot());
    assert_eq!(batch.spawned.len(), 1);
    assert_eq!(batch.spawned[0].entity_id, 1);
}

#[test]
fn bandwidth_budgeter_zero_and_tiny_budget_never_underflows() {
    // Budget smaller than header + preamble + margin -> available_payload_budget == 0
    let config = BandwidthBudgetConfig {
        max_packet_bytes: 10,
        packet_header_overhead_bytes: 28,
        batch_preamble_bytes: 16,
        safety_margin_bytes: 16,
        max_entities_per_packet: 64,
    };
    let mut budgeter = BandwidthBudgeter::new(config);
    assert_eq!(budgeter.available_payload_budget(), 0);

    let mut acc = PriorityAccumulator::new();
    acc.accumulate(1, 500.0);

    let batch = DynamicDeltaBatch {
        tick: 1,
        ack_seq: 1,
        updated: vec![EntityPatch {
            entity_id: 1,
            patches: vec![FieldPatch {
                field_idx: 0,
                op: PatchOp::Set(WireValue::U32(99)),
            }],
        }],
        removed: vec![2],
    };

    let out = budgeter.budget_delta_batch(&batch, &mut acc, Some(1));
    assert!(out.updated.is_empty());
    // Skipped entity keeps its priority
    assert_eq!(acc.get_priority(1), 500.0);

    // Zero tick_rate / kbps in from_target_rate must not divide by zero
    let safe = BandwidthBudgeter::from_target_rate(0, 0, 1200);
    assert!(safe.current_budget_bytes() >= 128);
}


// ─── MUTATION-HARDENED TESTS (SNAPSHOT HISTORY & PRIORITY BUDGETER) ──────────

#[test]
fn snapshot_history_mutation_hardening_accessors_and_clear() {
    let mut history = SnapshotHistory::new(4);
    assert!(history.is_empty());
    assert_eq!(history.len(), 0);
    assert_eq!(history.capacity(), 4);
    assert_eq!(history.oldest_tick(), None);
    assert_eq!(history.newest_tick(), None);

    for t in 10..=15u64 {
        let mut s = FxHashMap::default();
        let mut e = FxHashMap::default();
        e.insert(0, WireValue::U32(t as u32));
        s.insert(1, e);
        history.record(t, s, FxHashMap::default());
    }

    assert!(!history.is_empty());
    assert_eq!(history.len(), 4);
    assert_eq!(history.oldest_tick(), Some(12));
    assert_eq!(history.newest_tick(), Some(15));

    history.clear();
    assert!(history.is_empty());
    assert_eq!(history.len(), 0);
    assert_eq!(history.oldest_tick(), None);
    assert_eq!(history.newest_tick(), None);
}

#[test]
fn priority_and_budgeter_mutation_hardening_all_methods() {
    // 1. PriorityAccumulator helpers: accumulate_distance_sq, remove, retain, len, is_empty, clear, invalid inputs
    let mut acc = PriorityAccumulator::with_capacity(16);
    assert!(acc.is_empty());
    assert_eq!(acc.len(), 0);

    // Invalid / non-positive priorities are ignored
    acc.accumulate(1, 0.0);
    acc.accumulate(1, -5.0);
    acc.accumulate(1, f32::NAN);
    acc.accumulate_distance(1, f32::NAN, 100.0);
    acc.accumulate_distance(1, 10.0, 0.0);
    acc.accumulate_distance_sq(1, -1.0, 100.0);
    acc.accumulate_distance_sq(1, f32::NAN, 100.0);
    assert!(acc.is_empty());

    acc.accumulate_distance_sq(1, 100.0, 200.0); // sqrt(100) = 10 -> 20.0
    assert!((acc.get_priority(1) - 20.0).abs() < 1e-4);
    acc.accumulate(2, 5.0);
    acc.accumulate(3, 50.0);
    assert_eq!(acc.len(), 3);
    assert!(!acc.is_empty());

    assert_eq!(acc.remove(2), Some(5.0));
    assert_eq!(acc.remove(999), None);
    assert_eq!(acc.len(), 2);

    acc.retain(|&id, _| id != 1);
    assert_eq!(acc.len(), 1);
    assert_eq!(acc.get_priority(1), 0.0);
    assert_eq!(acc.get_priority(3), 50.0);

    acc.clear();
    assert!(acc.is_empty());

    // 2. BandwidthBudgetConfig::lan & from_target_rate exact arithmetic
    let lan = BandwidthBudgetConfig::lan();
    assert_eq!(lan.max_packet_bytes, 1400);
    assert_eq!(lan.max_entities_per_packet, 256);

    // 256 kbps @ 64 Hz -> (256 * 1000 / 8) / 64 = 32000 / 64 = 500 bytes/tick
    let rate_cfg = BandwidthBudgetConfig::from_target_rate(256, 64, 1200);
    assert_eq!(rate_cfg.max_packet_bytes, 500);

    // 3. budget_patches_into & tight baseline delta budget truncation
    let mut budgeter = BandwidthBudgeter::new(BandwidthBudgetConfig {
        max_packet_bytes: 95, // ~35 bytes payload budget -> fits 1-2 patches
        packet_header_overhead_bytes: 28,
        batch_preamble_bytes: 16,
        safety_margin_bytes: 16,
        max_entities_per_packet: 2,
    });
    assert_eq!(budgeter.available_payload_budget(), 35);

    acc.set_priority(1, 10.0);
    acc.set_priority(2, 20.0);
    acc.set_priority(3, 30.0);

    let patches = vec![
        EntityPatch {
            entity_id: 1,
            patches: vec![FieldPatch {
                field_idx: 0,
                op: PatchOp::Set(WireValue::U32(1)),
            }],
        },
        EntityPatch {
            entity_id: 2,
            patches: vec![FieldPatch {
                field_idx: 0,
                op: PatchOp::Set(WireValue::U32(2)),
            }],
        },
        EntityPatch {
            entity_id: 3,
            patches: vec![FieldPatch {
                field_idx: 0,
                op: PatchOp::Set(WireValue::U32(3)),
            }],
        },
    ];

    let mut out_patches = Vec::new();
    let used = budgeter.budget_patches_into(&patches, &mut acc, Some(1), &mut out_patches);
    assert!(used > 0 && used <= budgeter.available_payload_budget());
    assert!(!out_patches.is_empty() && out_patches.len() <= 2);
    assert_eq!(out_patches[0].entity_id, 1); // Owner promoted first

    // Tight baseline delta batch budgeting (tests remaining_payload_budget subtraction for spawns & updates)
    acc.set_priority(10, 100.0);
    acc.set_priority(11, 50.0);
    let baseline_batch = BaselineDeltaBatch {
        base_tick: 1,
        target_tick: 2,
        ack_seq: 1,
        spawned: vec![
            EntityPatch {
                entity_id: 20,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::U32(20)),
                }],
            },
            EntityPatch {
                entity_id: 21,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::U32(21)),
                }],
            },
        ],
        updated: vec![
            EntityPatch {
                entity_id: 10,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::U32(10)),
                }],
            },
            EntityPatch {
                entity_id: 11,
                patches: vec![FieldPatch {
                    field_idx: 0,
                    op: PatchOp::Set(WireValue::U32(11)),
                }],
            },
        ],
        despawned: vec![99],
    };
    let budgeted_base = budgeter.budget_baseline_delta_batch(&baseline_batch, &mut acc, None);
    let total_included = budgeted_base.spawned.len() + budgeted_base.updated.len();
    assert!(total_included >= 1 && total_included <= 2);
}

#[test]
fn state_view_update_visible_exited_out_is_sorted() {
    let mut view = StateView::new();
    let mut entered = Vec::new();
    let mut exited = Vec::new();

    view.update_visible(&[42, 7, 19, 1, 100, 3, 55, 12], &mut entered, &mut exited);
    assert!(exited.is_empty());

    // Normal path: partial exit must be sorted ascending
    view.update_visible(&[19, 55], &mut entered, &mut exited);
    assert_eq!(exited, vec![1, 3, 7, 12, 42, 100]);

    // Fast path 2: empty next_ids (despawn all) must also be sorted ascending
    view.update_visible(&[], &mut entered, &mut exited);
    assert_eq!(exited, vec![19, 55]);
}
