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
