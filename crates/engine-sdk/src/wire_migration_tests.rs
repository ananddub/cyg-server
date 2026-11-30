//! Edge-case tests for the LE encode/decode sites routed through `cyg-wire`.

use crate::abi::{physics3d_raycast, physics_raycast, reset_mock_host, with_mock_host};
use crate::state::{OP_REMOVE, OP_UPSERT, push_field_id};
use proptest::prelude::*;

#[test]
fn raycast_roundtrips_extreme_values() {
    for (eid, toi) in [(i32::MIN, f32::MIN_POSITIVE), (i32::MAX, 1e30), (-1, 0.0), (0, -0.5)] {
        reset_mock_host();
        with_mock_host(|h| {
            h.physics_hit = Some((eid, toi));
            h.physics3d_hit = Some((eid, toi));
        });
        let a = physics_raycast(0.0, 0.0, 1.0, 0.0, 10.0);
        let b = physics3d_raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 10.0);
        for r in [a, b] {
            assert!(r.hit);
            assert_eq!(r.entity_id, eid);
            assert_eq!(r.toi.to_bits(), toi.to_bits());
        }
    }
}

#[test]
fn raycast_miss_is_default() {
    reset_mock_host();
    assert!(!physics_raycast(0.0, 0.0, 1.0, 0.0, 1.0).hit);
    assert!(!physics3d_raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0).hit);
}

proptest! {
    #[test]
    fn push_field_id_layout_is_le(entity in any::<i32>(), id in any::<u8>(), v in any::<i32>()) {
        let mut buf = Vec::new();
        push_field_id(&mut buf, entity, id, &v);
        prop_assert_eq!(buf[0], OP_UPSERT);
        prop_assert_eq!(&buf[1..5], &entity.to_le_bytes());
        prop_assert_eq!(buf[5], id);
        prop_assert_ne!(OP_UPSERT, OP_REMOVE);
    }
}
