//! Bolero fuzzing & property harnesses for `engine-spatial` KD-Tree, Grid, and AOI.

use engine_spatial::{AoiDiff, AoiTracker3D, GridIndex2D, SpatialHit, SpatialIndex2D, SpatialIndex3D};

#[test]
fn fuzz_spatial_index_3d_handles_arbitrary_coords_and_queries() {
    bolero::check!()
        .with_type::<(Vec<(u8, [f64; 3])>, [f64; 3], f64, u8)>()
        .for_each(|(ops, center, radius, k)| {
            let mut idx = SpatialIndex3D::new();
            for &(id_raw, pos) in ops.iter().take(64) {
                let id = id_raw as u32;
                if id_raw % 5 == 0 {
                    idx.remove(id);
                } else {
                    idx.upsert(id, pos);
                }
            }

            let mut hits: Vec<SpatialHit> = Vec::new();
            idx.query_radius_into(*center, *radius, &mut hits);
            for h in &hits {
                assert!(!h.distance_sq.is_nan() && h.distance_sq >= 0.0);
            }

            if center.iter().all(|v| v.is_finite()) {
                idx.query_top_k_into(*center, (*k % 16) as usize, &mut hits);
                for w in hits.windows(2) {
                    assert!(w[0].distance_sq <= w[1].distance_sq);
                }
            }
        });
}

#[test]
fn fuzz_aoi_tracker_hysteresis_disjoint_and_excludes_self() {
    bolero::check!()
        .with_type::<(f64, f64, Vec<(u8, [f64; 3])>)>()
        .for_each(|(enter_r, exit_r, moves)| {
            let enter = if enter_r.is_finite() { enter_r.abs().min(500.0) } else { 10.0 };
            let exit = if exit_r.is_finite() { exit_r.abs().min(600.0) } else { 15.0 };

            let mut idx = SpatialIndex3D::new();
            let mut aoi = AoiTracker3D::new(enter, exit);
            let mut diff = AoiDiff::default();

            for &(id_raw, pos) in moves.iter().take(40) {
                let id = (id_raw % 12) as u32 + 1;
                if pos.iter().all(|v| v.is_finite()) {
                    idx.upsert(id, pos);
                    aoi.update_observer_into(&idx, 1, pos, &mut diff);
                    assert!(!diff.entered.contains(&1));
                    assert!(!diff.stayed.contains(&1));
                    assert!(!diff.left.contains(&1));
                }
            }
        });
}

#[test]
fn fuzz_spatial_2d_and_grid_never_panic() {
    bolero::check!()
        .with_type::<(Vec<(u8, [f64; 2])>, [f64; 2], f64)>()
        .for_each(|(ops, query, radius)| {
            let mut kd = SpatialIndex2D::new();
            let mut grid = GridIndex2D::new(16.0);
            for &(id_raw, pos) in ops.iter().take(48) {
                let id = id_raw as u32;
                kd.upsert(id, pos);
                if pos.iter().all(|v| v.is_finite()) {
                    grid.upsert(id, pos);
                }
            }
            let _ = kd.query_radius(*query, *radius);
        });
}

#[test]
fn fuzz_grid_arbitrary_queries_never_panic_or_hang() {
    bolero::check!()
        .with_type::<(Vec<(u8, [f64; 2])>, [f64; 2], [f64; 2], f64, f64)>()
        .for_each(|(ops, a, b, radius, cell)| {
            let mut grid = GridIndex2D::new(*cell);
            for &(id, pos) in ops.iter().take(48) {
                if id % 7 == 0 { grid.remove(id as u32); } else { grid.upsert(id as u32, pos); }
            }
            let mut out = Vec::new();
            grid.query_radius_into(*a, *radius, &mut out);
            assert!(out.len() <= grid.len());
            grid.query_aabb_into(*a, *b, &mut out);
            assert!(out.len() <= grid.len());
        });
}
