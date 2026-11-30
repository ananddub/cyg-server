//! Edge-case + property tests for partitioning, history and snapshot limits.

use engine_schema::*;
use proptest::prelude::*;
use rustc_hash::FxHashMap;

fn desc(n: usize) -> SchemaDescriptor {
    let fields = (0..n)
        .map(|i| SchemaField {
            name: format!("f{i}"),
            kind: WireKind::U8,
            flags: match i % 4 {
                0 => 0,
                1 => FieldFlags::PRIVATE.bits(),
                2 => FieldFlags::OWNER_ONLY.bits(),
                _ => FieldFlags::UNRELIABLE.bits(),
            },
        })
        .collect();
    SchemaDescriptor::new("S", fields)
}

fn batch_strategy(n: u8) -> impl Strategy<Value = DynamicDeltaBatch> {
    proptest::collection::vec(
        (1u32..6, proptest::collection::vec((0..n, any::<u8>()), 0..6)),
        0..8,
    )
    .prop_map(|ents| DynamicDeltaBatch {
        tick: 1,
        ack_seq: 2,
        updated: ents
            .into_iter()
            .map(|(entity_id, ps)| EntityPatch {
                entity_id,
                patches: ps
                    .into_iter()
                    .map(|(field_idx, v)| FieldPatch { field_idx, op: PatchOp::Set(WireValue::U8(v)) })
                    .collect(),
            })
            .collect(),
        removed: vec![9],
    })
}

proptest! {
    #[test]
    fn partition_never_leaks_private_and_conserves(b in batch_strategy(8), owner in 1u32..6) {
        let d = desc(8);
        let (p, o) = partition_owner_fields(&b, &d, owner);
        for e in &p.updated { for f in &e.patches {
            let fl = d.field_flags(f.field_idx);
            prop_assert!(!fl.contains(FieldFlags::PRIVATE) && !fl.contains(FieldFlags::OWNER_ONLY));
        }}
        for e in &o.updated {
            prop_assert_eq!(e.entity_id, owner);
            for f in &e.patches { prop_assert!(d.field_flags(f.field_idx).contains(FieldFlags::OWNER_ONLY)); }
        }
        prop_assert!(o.removed.is_empty());
        prop_assert_eq!(&p.removed, &b.removed);
        // _into with dirty scratch yields identical result
        let mut p2 = p.clone(); let mut o2 = o.clone();
        partition_owner_fields_into(&b, &d, owner, &mut p2, &mut o2);
        prop_assert_eq!(p, p2); prop_assert_eq!(o, o2);
    }

    #[test]
    fn split_conserves_patches(b in batch_strategy(8)) {
        let d = desc(8);
        let total: usize = b.updated.iter().map(|e| e.patches.len()).sum();
        let s = split_by_reliability(b, &d);
        let n: usize = s.reliable.updated.iter().chain(&s.unreliable.updated).map(|e| e.patches.len()).sum();
        prop_assert_eq!(total, n);
    }

    #[test]
    fn decompress_roundtrip(raw in proptest::collection::vec(any::<u8>(), 0..4096)) {
        prop_assert_eq!(decompress_snapshot(&compress_snapshot(&raw)).unwrap(), raw);
    }
}

#[test]
fn partition_wide_schema_over_64_fields() {
    let d = desc(70);
    let b = DynamicDeltaBatch {
        tick: 1,
        ack_seq: 0,
        updated: vec![EntityPatch {
            entity_id: 1,
            patches: [65u8, 66, 67, 68]
                .iter()
                .map(|&i| FieldPatch { field_idx: i, op: PatchOp::Set(WireValue::U8(1)) })
                .collect(),
        }],
        removed: vec![],
    };
    let (p, o) = partition_owner_fields(&b, &d, 1);
    // 65 private(dropped), 66 owner-only, 67 unreliable(public), 68 public
    assert_eq!(p.updated[0].patches.iter().map(|x| x.field_idx).collect::<Vec<_>>(), vec![67, 68]);
    assert_eq!(o.updated[0].patches[0].field_idx, 66);
    let (_, o2) = partition_owner_fields(&b, &d, 2);
    assert!(o2.updated.is_empty());
}

#[test]
fn partition_empty_batch() {
    let (p, o) = partition_owner_fields(&DynamicDeltaBatch::default(), &desc(4), 1);
    assert!(p.updated.is_empty() && o.updated.is_empty());
}

fn ents(pairs: &[(u32, u8, u8)]) -> FxHashMap<u32, FxHashMap<u8, WireValue>> {
    let mut m: FxHashMap<u32, FxHashMap<u8, WireValue>> = FxHashMap::default();
    for &(e, f, v) in pairs {
        m.entry(e).or_default().insert(f, WireValue::U8(v));
    }
    m
}

#[test]
fn history_ticks_wraparound_and_baseline_roundtrip() {
    let mut h = SnapshotHistory::new(4);
    assert_eq!((h.oldest_tick(), h.newest_tick()), (None, None));
    for t in 1..=6u64 {
        h.record(t, ents(&[(1, 0, t as u8), (2, 0, 7)]), FxHashMap::default());
    }
    assert_eq!((h.oldest_tick(), h.newest_tick(), h.len()), (Some(3), Some(6), 4));
    assert!(!h.has_tick(2));
    let mut out = BaselineDeltaBatch::default();
    assert!(h.diff_baseline_into(3, 6, 1, &mut out));
    assert_eq!(out.updated.len(), 1); // entity 2 unchanged
    let mut client = h.get(3).unwrap().entities.clone();
    apply_baseline_delta(&mut client, &out);
    assert_eq!(client, h.get(6).unwrap().entities);
    // evicted base -> full snapshot
    assert!(!h.diff_baseline_into(1, 6, 1, &mut out));
    assert!(out.is_full_snapshot());
    // unknown target
    assert!(!h.diff_baseline_into(3, 99, 1, &mut out));
    h.clear();
    assert!(h.is_empty());
}

#[test]
fn snapshot_oversize_header_rejected() {
    let mut bad = u32::MAX.to_le_bytes().to_vec();
    bad.extend_from_slice(&[0; 4]);
    assert!(matches!(decompress_snapshot(&bad), Err(SchemaError::SnapshotTooLarge { .. })));
    assert!(decompress_snapshot(&[]).is_err());
}

#[test]
fn descriptor_decode_garbage_never_panics() {
    bolero::check!().for_each(|b: &[u8]| {
        let _ = SchemaDescriptor::decode(b);
        let _ = decode_wire(b);
        let _ = decompress_snapshot(b);
    });
}
