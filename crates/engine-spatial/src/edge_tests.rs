//! Edge-case + property tests: non-finite input, boundaries, AOI transitions, grid parity.

use crate::*;
use proptest::prelude::*;

#[test]
fn non_finite_queries_return_nothing() {
    let mut idx = SpatialIndex2D::new();
    idx.upsert(1, [0.0, 0.0]);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(idx.query_radius([bad, 0.0], 10.0).is_empty());
        assert!(idx.query_top_k([0.0, bad], 3).is_empty());
        assert!(idx.nearest([bad, bad]).is_none());
    }
    assert!(idx.query_radius([0.0, 0.0], f64::NAN).is_empty());
    assert!(idx.query_radius([0.0, 0.0], -1.0).is_empty());
    assert_eq!(idx.query_radius([0.0, 0.0], f64::INFINITY).len(), 1);
}

#[test]
fn radius_boundary_is_inclusive_and_zero_radius_hits_exact() {
    let mut idx = SpatialIndex2D::new();
    idx.upsert(1, [0.0, 0.0]);
    idx.upsert(2, [5.0, 0.0]);
    let ids = |r: f64| {
        let mut v: Vec<u32> = idx.query_radius([0.0, 0.0], r).iter().map(|h| h.entity_id).collect();
        v.sort();
        v
    };
    assert_eq!(ids(5.0), vec![1, 2]);
    assert_eq!(ids(4.999_999), vec![1]);
    assert_eq!(ids(0.0), vec![1]);
}

#[test]
fn upsert_nan_does_not_move_existing_entity() {
    let mut idx = SpatialIndex2D::new();
    idx.upsert(1, [1.0, 1.0]);
    idx.upsert(1, [f64::NAN, 0.0]);
    assert_eq!(idx.position(1), Some([1.0, 1.0]));
    assert_eq!(idx.len(), 1);
}

#[test]
fn clear_and_reuse_index() {
    let mut idx = SpatialIndex3D::new();
    for id in 0..300 {
        idx.upsert(id, [0.0; 3]); // forces overflow path
    }
    idx.clear();
    assert!(idx.is_empty());
    assert!(idx.nearest([0.0; 3]).is_none());
    idx.upsert(7, [1.0, 2.0, 3.0]);
    assert_eq!(idx.nearest([0.0; 3]).unwrap().entity_id, 7);
}

#[test]
fn aoi_enter_stay_leave_cycle_and_hysteresis_band() {
    let mut idx = SpatialIndex2D::new();
    let mut aoi = AoiTracker2D::new(10.0, 12.0);
    idx.upsert(1, [0.0, 0.0]);
    idx.upsert(2, [11.0, 0.0]); // in hysteresis band, never seen
    let d = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert!(d.entered.is_empty() && d.stayed.is_empty() && d.left.is_empty());

    idx.upsert(2, [10.0, 0.0]); // exactly on enter boundary -> enters
    let d = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert_eq!(d.entered, vec![2]);

    idx.upsert(2, [12.0, 0.0]); // exactly on exit boundary -> stays
    let d = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert_eq!(d.stayed, vec![2]);

    idx.upsert(2, [12.1, 0.0]); // past exit -> leaves
    let d = aoi.update_observer(&idx, 1, [0.0, 0.0]);
    assert_eq!(d.left, vec![2]);
    assert!(aoi.visible_for(1).unwrap().is_empty());
}

#[test]
fn aoi_removed_target_leaves_and_removed_observer_resets() {
    let mut idx = SpatialIndex2D::new();
    let mut aoi = AoiTracker2D::new(10.0, 12.0);
    idx.upsert(1, [0.0, 0.0]);
    idx.upsert(2, [1.0, 0.0]);
    assert_eq!(aoi.update_observer(&idx, 1, [0.0, 0.0]).entered, vec![2]);
    idx.remove(2);
    assert_eq!(aoi.update_observer(&idx, 1, [0.0, 0.0]).left, vec![2]);
    idx.upsert(2, [1.0, 0.0]);
    aoi.update_observer(&idx, 1, [0.0, 0.0]);
    aoi.remove_observer(1);
    assert!(aoi.visible_for(1).is_none());
    assert_eq!(aoi.update_observer(&idx, 1, [0.0, 0.0]).entered, vec![2]);
}

#[test]
fn aoi_non_finite_observer_pos_is_noop() {
    let mut idx = SpatialIndex2D::new();
    let mut aoi = AoiTracker2D::new(10.0, 12.0);
    idx.upsert(2, [1.0, 0.0]);
    aoi.update_observer(&idx, 1, [0.0, 0.0]);
    let d = aoi.update_observer(&idx, 1, [f64::NAN, 0.0]);
    assert_eq!(d, AoiDiff::default());
    assert_eq!(aoi.visible_for(1).unwrap().len(), 1);
}

#[test]
fn aoi_new_sanitises_radii() {
    let a = AoiTracker2D::new(f64::NAN, f64::NAN);
    assert_eq!((a.enter_radius, a.exit_radius), (1.0, 1.0));
    let b = AoiTracker2D::new(20.0, 5.0);
    assert_eq!(b.exit_radius, 20.0);
}

#[test]
fn grid_rejects_non_finite_and_handles_extremes() {
    let mut g = GridIndex2D::new(10.0);
    g.upsert(1, [f64::NAN, 0.0]);
    g.upsert(2, [f64::INFINITY, 0.0]);
    assert!(g.is_empty());
    g.upsert(3, [1e300, -1e300]); // saturating cell coords
    g.upsert(4, [0.0, 0.0]);
    let mut out = Vec::new();
    g.query_radius_into([0.0, 0.0], f64::INFINITY, &mut out); // must not hang
    out.sort();
    assert_eq!(out, vec![3, 4]);
    assert_eq!(g.position(3), Some([1e300, -1e300]));
}

#[test]
fn grid_boundary_aabb_and_same_cell_move() {
    let mut g = GridIndex2D::new(10.0);
    g.upsert(1, [10.0, 10.0]);
    g.upsert(1, [11.0, 12.0]); // same cell: position must refresh
    assert_eq!(g.position(1), Some([11.0, 12.0]));
    let mut out = Vec::new();
    g.query_aabb_into([11.0, 12.0], [11.0, 12.0], &mut out);
    assert_eq!(out, vec![1]);
    g.query_aabb_into([f64::NAN, 0.0], [20.0, 20.0], &mut out);
    assert!(out.is_empty());
    g.query_radius_into([11.0, 12.0], 0.0, &mut out);
    assert_eq!(out, vec![1]);
    g.query_radius_into([f64::NAN, 0.0], 5.0, &mut out);
    assert!(out.is_empty());
    assert!(g.remove(1) && !g.remove(1));
    assert!(g.is_empty());
    g.upsert(2, [-0.5, -0.5]); // negative cell
    g.query_radius_into([0.0, 0.0], 1.0, &mut out);
    assert_eq!(out, vec![2]);
    g.clear();
    assert!(g.is_empty());
}

fn coord() -> impl Strategy<Value = f64> {
    -200.0f64..200.0
}

proptest! {
    #[test]
    fn grid_radius_and_aabb_match_bruteforce(
        pts in prop::collection::vec((coord(), coord()), 0..60),
        cx in coord(), cy in coord(), r in 0.0f64..150.0,
        cell in 1.0f64..64.0,
    ) {
        let mut g = GridIndex2D::new(cell);
        for (i, &(x, y)) in pts.iter().enumerate() { g.upsert(i as u32, [x, y]); }
        let mut out = Vec::new();
        g.query_radius_into([cx, cy], r, &mut out);
        out.sort();
        let exp: Vec<u32> = pts.iter().enumerate()
            .filter(|&(_, &(x, y))| (x - cx).powi(2) + (y - cy).powi(2) <= r * r)
            .map(|(i, _)| i as u32).collect();
        prop_assert_eq!(&out, &exp);

        g.query_aabb_into([cx - r, cy - r], [cx + r, cy + r], &mut out);
        out.sort();
        let exp: Vec<u32> = pts.iter().enumerate()
            .filter(|&(_, &(x, y))| x >= cx - r && x <= cx + r && y >= cy - r && y <= cy + r)
            .map(|(i, _)| i as u32).collect();
        prop_assert_eq!(out, exp);
    }

    #[test]
    fn index_radius_matches_bruteforce_after_moves_and_removes(
        ops in prop::collection::vec((0u32..20, coord(), coord(), any::<bool>()), 0..80),
        cx in coord(), cy in coord(), r in 0.0f64..150.0,
    ) {
        let mut idx = SpatialIndex2D::new();
        let mut model = std::collections::BTreeMap::new();
        for &(id, x, y, rm) in &ops {
            if rm { idx.remove(id); model.remove(&id); }
            else { idx.upsert(id, [x, y]); model.insert(id, (x, y)); }
        }
        prop_assert_eq!(idx.len(), model.len());
        let mut got: Vec<u32> = idx.query_radius([cx, cy], r).iter().map(|h| h.entity_id).collect();
        got.sort();
        let exp: Vec<u32> = model.iter()
            .filter(|&(_, &(x, y))| (x - cx).powi(2) + (y - cy).powi(2) <= r * r)
            .map(|(&i, _)| i).collect();
        prop_assert_eq!(got, exp);
    }

    #[test]
    fn aoi_diff_partitions_are_consistent(
        pts in prop::collection::vec((coord(), coord()), 1..30),
        steps in prop::collection::vec((coord(), coord()), 1..10),
    ) {
        let mut idx = SpatialIndex2D::new();
        for (i, &(x, y)) in pts.iter().enumerate() { idx.upsert(i as u32 + 2, [x, y]); }
        let mut aoi = AoiTracker2D::new(50.0, 60.0);
        let mut seen: std::collections::BTreeSet<u32> = Default::default();
        for &(ox, oy) in &steps {
            let d = aoi.update_observer(&idx, 1, [ox, oy]);
            for w in [&d.entered, &d.stayed, &d.left] { prop_assert!(w.windows(2).all(|p| p[0] < p[1])); }
            for id in &d.entered { prop_assert!(seen.insert(*id)); }
            for id in &d.stayed { prop_assert!(seen.contains(id)); }
            for id in &d.left { prop_assert!(seen.remove(id)); }
            let vis = aoi.visible_for(1).unwrap();
            prop_assert_eq!(vis.len(), seen.len());
            prop_assert!(!vis.contains(&1));
        }
    }
}
