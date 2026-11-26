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
        }
    }
}
