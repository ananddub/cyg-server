use super::*;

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
