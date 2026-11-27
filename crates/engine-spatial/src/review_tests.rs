use crate::SpatialIndex3D;

/// Voice peers all join at the origin until the game positions them.
#[test]
fn many_entities_at_one_position_stay_queryable() {
    let mut index = SpatialIndex3D::new();
    for id in 0..500u32 {
        index.upsert(id, [0.0, 0.0, 0.0]);
    }
    assert_eq!(index.query_radius([0.0, 0.0, 0.0], 1.0).len(), 500);
    for id in 0..500u32 {
        index.upsert(id, [f64::from(id), 0.0, 0.0]);
    }
    assert_eq!(index.query_radius([250.0, 0.0, 0.0], 1.5).len(), 3);
}

#[test]
fn query_top_k_returns_k_nearest_sorted_including_overflow() {
    let mut index = SpatialIndex3D::new();
    for id in 0..100u32 {
        index.upsert(id, [f64::from(id), 0.0, 0.0]);
    }
    let hits = index.query_top_k([10.1, 0.0, 0.0], 3);
    let ids: Vec<u32> = hits.iter().map(|h| h.entity_id).collect();
    assert_eq!(ids, vec![10, 11, 9]);
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_query_top_k_matches_bruteforce(
            pts in prop::collection::vec((-100.0f64..100.0f64, -100.0f64..100.0f64, -100.0f64..100.0f64), 0..40),
            k in 0usize..15,
            qx in -100.0f64..100.0f64,
            qy in -100.0f64..100.0f64,
            qz in -100.0f64..100.0f64,
        ) {
            let mut index = SpatialIndex3D::new();
            let mut dists = Vec::with_capacity(pts.len());
            for (i, &(x, y, z)) in pts.iter().enumerate() {
                index.upsert(i as u32, [x, y, z]);
                let dx = x - qx;
                let dy = y - qy;
                let dz = z - qz;
                dists.push(dx * dx + dy * dy + dz * dz);
            }
            dists.sort_by(|a, b| a.total_cmp(b));
            dists.truncate(k);

            let got = index.query_top_k([qx, qy, qz], k);
            prop_assert_eq!(got.len(), dists.len());
            for (h, exp_d) in got.iter().zip(dists.iter()) {
                prop_assert!((h.distance_sq - exp_d).abs() < 1e-6);
            }
        }
    }
}
