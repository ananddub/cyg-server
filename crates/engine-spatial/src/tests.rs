use super::*;
use engine_config::AoiConfig;

// ─── ADVERSARIAL: NaN must never enter (or poison) the spatial index ────────
#[test]
fn bug18_nan_position_must_not_corrupt_spatial_index() {
    let mut idx = SpatialIndex2D::new();
    idx.upsert(1, [0.0, 0.0]);
    idx.upsert(2, [f64::NAN, 0.0]);
    idx.upsert(3, [f64::INFINITY, 1.0]);

    // A NaN/Inf entity must not show up in any query, and queries must not panic.
    let hits = idx.query_radius([0.0, 0.0], 10.0);
    assert!(
        hits.iter().all(|h| h.entity_id == 1),
        "BUG-18: non-finite entity leaked into radius query: {hits:?}"
    );
    idx.for_each_within([0.0, 0.0], 10.0, |id, _| {
        assert_eq!(id, 1, "BUG-18: non-finite entity leaked into for_each_within");
    });
    assert_eq!(idx.len(), 1, "BUG-18: index kept non-finite entities");
}

#[test]
fn spatial_index_2d_and_3d_upsert_remove_and_nearest() {
    let mut idx2 = SpatialIndex2D::new();
    idx2.upsert(1, [0.0, 0.0]);
    idx2.upsert(2, [3.0, 4.0]); // distance = 5.0
    idx2.upsert(3, [50.0, 50.0]);

    let hits = idx2.query_radius([0.0, 0.0], 6.0);
    let ids: Vec<u32> = hits.iter().map(|h| h.entity_id).collect();
    assert!(ids.contains(&1) && ids.contains(&2));
    assert!(!ids.contains(&3));

    // Move entity 3 close and remove entity 2
    idx2.upsert(3, [1.0, 0.0]);
    assert!(idx2.remove(2));
    assert!(!idx2.remove(999));

    let nearest = idx2.nearest([0.9, 0.0]).unwrap();
    assert_eq!(nearest.entity_id, 3);
    assert!((nearest.distance() - 0.1).abs() < 1e-6);

    // 3D check
    let mut idx3 = SpatialIndex3D::new();
    idx3.upsert(10, [0.0, 10.0, 0.0]);
    idx3.upsert(11, [0.0, 12.0, 0.0]);
    assert_eq!(idx3.query_radius([0.0, 10.0, 0.0], 3.0).len(), 2);
}

#[test]
fn aoi_tracker_enter_stay_leave_with_hysteresis() {
    let mut idx = SpatialIndex2D::new();
    let mut aoi = AoiTracker2D::new(100.0, 115.0);

    idx.upsert(1, [0.0, 0.0]);   // observer
    idx.upsert(2, [80.0, 0.0]);  // inside enter_radius (100)
    idx.upsert(3, [105.0, 0.0]); // outside enter_radius (100), inside exit_radius (115)

    // Tick 1: entity 2 enters, entity 3 does NOT enter yet
    let d1 = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert_eq!(d1.entered, vec![2]);
    assert!(d1.stayed.is_empty());
    assert!(d1.left.is_empty());

    // Tick 2: entity 2 moves to 108m (beyond enter_radius 100, still inside exit_radius 115!)
    // Hysteresis keeps entity 2 visible (no boundary flicker!)
    idx.upsert(2, [108.0, 0.0]);
    let d2 = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert!(d2.entered.is_empty());
    assert_eq!(d2.stayed, vec![2]);
    assert!(d2.left.is_empty());

    // Tick 3: entity 2 moves to 120m (beyond exit_radius 115) -> leaves
    idx.upsert(2, [120.0, 0.0]);
    let d3 = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert!(d3.entered.is_empty());
    assert!(d3.stayed.is_empty());
    assert_eq!(d3.left, vec![2]);
}

#[test]
fn aoi_from_config_sets_hysteresis() {
    let cfg = AoiConfig {
        enabled: true,
        cell_size: 32.0,
        view_radius: 100.0,
    };
    let aoi = AoiTracker3D::from_config(&cfg);
    assert!((aoi.enter_radius - 100.0).abs() < 1e-6);
    assert!((aoi.exit_radius - 115.0).abs() < 1e-6);
}

#[test]
fn zero_alloc_into_and_grid_index_2d() {
    let cfg = AoiConfig {
        enabled: true,
        cell_size: 16.0,
        view_radius: 50.0,
    };
    let mut grid = GridIndex2D::from_config(&cfg);
    assert_eq!(grid.cell_size(), 16.0);

    grid.upsert(1, [5.0, 5.0]);
    grid.upsert(2, [20.0, 5.0]);
    grid.upsert(3, [200.0, 200.0]);

    // Move entity 2 across cell boundary
    grid.upsert(2, [10.0, 5.0]);

    let mut out = Vec::new();
    grid.query_radius_into([0.0, 0.0], 15.0, &mut out);
    assert!(out.contains(&1) && out.contains(&2));
    assert!(!out.contains(&3));

    grid.query_aabb_into([0.0, 0.0], [12.0, 12.0], &mut out);
    assert_eq!(out.len(), 2);

    assert!(grid.remove(1));
    assert_eq!(grid.len(), 2);

    // Zero-alloc AoiTracker::update_observer_into & SpatialIndex::query_radius_into
    let mut idx = SpatialIndex2D::new();
    idx.upsert(1, [0.0, 0.0]);
    idx.upsert(2, [10.0, 0.0]);

    let mut hits = Vec::new();
    idx.query_radius_into([0.0, 0.0], 20.0, &mut hits);
    assert_eq!(hits.len(), 2);

    let mut aoi = AoiTracker2D::new(50.0, 60.0);
    let mut diff = AoiDiff::default();
    aoi.update_observer_into(&idx, 1, [0.0, 0.0], &mut diff);
    assert_eq!(diff.entered, vec![2]);
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::{BTreeSet, HashMap};

    fn finite_coord() -> impl Strategy<Value = f64> {
        -10_000.0f64..10_000.0f64
    }

    proptest! {
        #[test]
        fn proptest_spatial_index_3d_matches_bruteforce_radius(
            ops in prop::collection::vec(
                (0u32..40, prop::option::of([finite_coord(), finite_coord(), finite_coord()])),
                1..80
            ),
            center in [finite_coord(), finite_coord(), finite_coord()],
            radius in 0.0f64..5_000.0f64,
        ) {
            let mut idx = SpatialIndex3D::new();
            let mut truth: HashMap<u32, [f64; 3]> = HashMap::new();

            for (id, maybe_pos) in ops {
                match maybe_pos {
                    Some(pos) => {
                        idx.upsert(id, pos);
                        truth.insert(id, pos);
                    }
                    None => {
                        prop_assert_eq!(idx.remove(id), truth.remove(&id).is_some());
                    }
                }
            }

            prop_assert_eq!(idx.len(), truth.len());

            let got: BTreeSet<u32> = idx
                .query_radius(center, radius)
                .into_iter()
                .map(|h| h.entity_id)
                .collect();

            let r2 = radius * radius;
            let expected: BTreeSet<u32> = truth
                .iter()
                .filter_map(|(&id, p)| {
                    let dx = p[0] - center[0];
                    let dy = p[1] - center[1];
                    let dz = p[2] - center[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    // Allow tiny FP epsilon at exact boundary
                    (d2 <= r2 + 1e-6).then_some(id)
                })
                .collect();

            // Every entity strictly inside radius must be returned, and no entity
            // strictly outside radius may be returned.
            for &id in &got {
                let p = truth[&id];
                let d2 = (p[0] - center[0]).powi(2)
                    + (p[1] - center[1]).powi(2)
                    + (p[2] - center[2]).powi(2);
                prop_assert!(d2 <= r2 + 1e-6, "entity {id} outside radius: d2={d2}, r2={r2}");
            }
            for &id in &expected {
                let p = truth[&id];
                let d2 = (p[0] - center[0]).powi(2)
                    + (p[1] - center[1]).powi(2)
                    + (p[2] - center[2]).powi(2);
                if d2 + 1e-6 < r2 {
                    prop_assert!(got.contains(&id), "entity {id} inside radius missing");
                }
            }
        }

        #[test]
        fn proptest_spatial_index_3d_nearest_is_minimum_distance(
            entities in prop::collection::vec(
                (1u32..100, [finite_coord(), finite_coord(), finite_coord()]),
                1..50
            ),
            query in [finite_coord(), finite_coord(), finite_coord()],
        ) {
            let mut idx = SpatialIndex3D::new();
            let mut truth: HashMap<u32, [f64; 3]> = HashMap::new();
            for (id, pos) in entities {
                idx.upsert(id, pos);
                truth.insert(id, pos);
            }

            let hit = idx.nearest(query).expect("non-empty index must have nearest");
            let min_dist = truth
                .values()
                .map(|p| {
                    ((p[0] - query[0]).powi(2)
                        + (p[1] - query[1]).powi(2)
                        + (p[2] - query[2]).powi(2))
                    .sqrt()
                })
                .fold(f64::INFINITY, f64::min);

            prop_assert!((hit.distance() - min_dist).abs() < 1e-6);
        }

        #[test]
        fn proptest_spatial_index_2d_never_panics_on_non_finite_coords(
            x in any::<f64>(),
            y in any::<f64>(),
            r in any::<f64>(),
        ) {
            let mut idx = SpatialIndex2D::new();
            idx.upsert(1, [x, y]);
            let _ = idx.query_radius([x, y], r);
            let _ = idx.nearest([0.0, 0.0]);
        }

        #[test]
        fn proptest_aoi_hysteresis_disjoint_and_excludes_self(
            positions in prop::collection::vec(
                (1u32..20, [-200.0f64..200.0f64, -200.0f64..200.0f64]),
                1..40
            ),
        ) {
            let mut idx = SpatialIndex2D::new();
            idx.upsert(0, [0.0, 0.0]);
            for (id, pos) in &positions {
                idx.upsert(*id, *pos);
            }

            let mut aoi = AoiTracker2D::new(50.0, 75.0);
            let mut diff = AoiDiff::default();
            aoi.update_observer_into(&idx, 0, [0.0, 0.0], &mut diff);

            prop_assert!(!diff.entered.contains(&0));
            prop_assert!(!diff.left.contains(&0));
            for id in &diff.entered {
                prop_assert!(!diff.left.contains(id));
            }
        }
    }
}
