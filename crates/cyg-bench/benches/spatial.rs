use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_spatial::{AoiDiff, AoiTracker2D, GridIndex2D, SpatialIndex2D, SpatialIndex3D};

fn bench_spatial(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_spatial");

    // 1. 3D KD-Tree query across 1000 entities
    let mut idx3 = SpatialIndex3D::new();
    for i in 0..1000u32 {
        idx3.upsert(i, [(i % 50) as f64 * 2.0, 0.0, (i / 50) as f64 * 2.0]);
    }
    let mut hits = Vec::with_capacity(64);
    g.bench_function("3d_query_radius_1000", |b| {
        b.iter(|| idx3.query_radius_into(black_box([25.0, 0.0, 20.0]), 15.0, &mut hits));
    });

    // 2. 2D KD-Tree query + nearest
    let mut idx2 = SpatialIndex2D::new();
    for i in 0..1000u32 {
        idx2.upsert(i, [(i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0]);
    }
    g.bench_function("2d_nearest_1000", |b| {
        b.iter(|| black_box(idx2.nearest(black_box([25.0, 20.0]))));
    });

    // 3. 2D GridIndex query
    let mut grid = GridIndex2D::new(16.0);
    for i in 0..1000u32 {
        grid.upsert(i, [(i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0]);
    }
    let mut gout = Vec::with_capacity(64);
    g.bench_function("grid2d_query_radius_1000", |b| {
        b.iter(|| grid.query_radius_into(black_box([25.0, 20.0]), 15.0, &mut gout));
    });

    // 4. AOI hysteresis tracker update
    let mut aoi = AoiTracker2D::new(20.0, 25.0);
    let mut diff = AoiDiff::default();
    g.bench_function("aoi_2d_update_observer", |b| {
        b.iter(|| aoi.update_observer_into(&idx2, 1, black_box([25.0, 20.0]), &mut diff));
    });

    g.finish();
}


// ─── Remaining public API ─────────────────────────────────────────────────────
fn bench_spatial_remaining(c: &mut Criterion) {
    use criterion::BatchSize;
    use engine_config::AoiConfig;
    use engine_spatial::{AoiDiff, AoiTracker, AoiTracker3D, SpatialHit};

    let mut g = c.benchmark_group("engine_spatial");

    // Generic index ctors (K = 2 and 3)
    g.bench_function("index3_new_default", |b| {
        b.iter(|| {
            black_box(SpatialIndex3D::new());
            black_box(SpatialIndex3D::default());
        });
    });
    g.bench_function("index2_new_default", |b| {
        b.iter(|| {
            black_box(SpatialIndex2D::new());
            black_box(SpatialIndex2D::default());
        });
    });

    // Upsert/remove hot path on a 1000-entity 2D index
    let mut idx2 = SpatialIndex2D::new();
    for i in 0..1000u32 {
        idx2.upsert(i, [(i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0]);
    }
    g.bench_function("index2_upsert_moving_entity", |b| {
        let mut x = 0.0f64;
        b.iter(|| {
            x += 0.01;
            idx2.upsert(999, [x, x]);
        });
    });
    g.bench_function("index2_remove_add_pair", |b| {
        b.iter(|| {
            idx2.remove(999);
            idx2.upsert(999, [50.0, 50.0]);
        });
    });
    g.bench_function("index2_position", |b| {
        b.iter(|| black_box(idx2.position(500)));
    });
    g.bench_function("index2_len_is_empty", |b| {
        b.iter(|| {
            black_box(idx2.len());
            black_box(idx2.is_empty());
        });
    });
    g.bench_function("index2_for_each_within_10", |b| {
        b.iter(|| {
            let mut count = 0u32;
            idx2.for_each_within([50.0, 50.0], 10.0, |id, d| {
                count += 1;
                black_box((id, d));
            });
            black_box(count);
        });
    });
    g.bench_function("index2_query_radius_alloc_10", |b| {
        b.iter(|| black_box(idx2.query_radius([50.0, 50.0], 10.0)));
    });
    g.bench_function("index3_query_top_k_into_10", |b| {
        let mut idx3 = SpatialIndex3D::new();
        for i in 0..1000u32 {
            idx3.upsert(i, [(i % 50) as f64 * 2.0, 0.0, (i / 50) as f64 * 2.0]);
        }
        let mut out: Vec<SpatialHit> = Vec::with_capacity(16);
        b.iter(|| {
            idx3.query_top_k_into([50.0, 0.0, 50.0], 10, &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("index3_query_top_k_alloc_10", |b| {
        let idx3 = SpatialIndex3D::new();
        b.iter(|| black_box(idx3.query_top_k([0.0, 0.0, 0.0], 10)));
    });
    g.bench_function("index2_clear_1000", |b| {
        b.iter_batched(
            || {
                let mut i2 = SpatialIndex2D::new();
                for i in 0..1000u32 {
                    i2.upsert(i, [(i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0]);
                }
                i2
            },
            |mut i2| black_box(i2.clear()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("spatial_hit_distance", |b| {
        let mut hits: Vec<SpatialHit> = Vec::new();
        idx2.query_radius_into([50.0, 50.0], 10.0, &mut hits);
        let first = hits.first().cloned();
        b.iter(|| {
            if let Some(h) = &first {
                black_box(h.distance());
            }
        });
    });

    // GridIndex2D
    g.bench_function("grid2d_new_cell_size", |b| {
        b.iter(|| black_box(GridIndex2D::new(10.0)));
    });
    g.bench_function("grid2d_from_config", |b| {
        b.iter(|| black_box(GridIndex2D::from_config(&AoiConfig::default())));
    });
    let mut grid = GridIndex2D::new(10.0);
    for i in 0..1000u32 {
        grid.upsert(i, [(i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0]);
    }
    g.bench_function("grid2d_upsert_moving_entity", |b| {
        let mut x = 0.0f64;
        b.iter(|| {
            x += 0.01;
            grid.upsert(999, [x, x]);
        });
    });
    g.bench_function("grid2d_remove_add_pair", |b| {
        b.iter(|| {
            grid.remove(999);
            grid.upsert(999, [50.0, 50.0]);
        });
    });
    g.bench_function("grid2d_query_aabb_into_20x20", |b| {
        let mut out: Vec<u32> = Vec::with_capacity(64);
        b.iter(|| {
            grid.query_aabb_into([40.0, 40.0], [80.0, 80.0], &mut out);
            black_box(out.len());
        });
    });
    g.bench_function("grid2d_cell_size_len_is_empty", |b| {
        b.iter(|| {
            black_box(grid.cell_size());
            black_box(grid.len());
            black_box(grid.is_empty());
        });
    });
    g.bench_function("grid2d_clear_1000", |b| {
        b.iter_batched(
            || {
                let mut gr = GridIndex2D::new(10.0);
                for i in 0..1000u32 {
                    gr.upsert(i, [(i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0]);
                }
                gr
            },
            |mut gr| black_box(gr.clear()),
            BatchSize::SmallInput,
        );
    });

    // AoiTracker (generic) — 2D and 3D variants
    g.bench_function("aoi_tracker_new_radii", |b| {
        b.iter(|| black_box(AoiTracker::<2>::new(10.0, 15.0)));
    });
    g.bench_function("aoi_tracker_from_config_2d", |b| {
        b.iter(|| black_box(AoiTracker2D::from_config(&AoiConfig::default())));
    });
    g.bench_function("aoi_tracker_from_config_3d", |b| {
        b.iter(|| black_box(AoiTracker3D::from_config(&AoiConfig::default())));
    });
    let mut aoi2 = AoiTracker2D::new(10.0, 15.0);
    g.bench_function("aoi2_update_observer_alloc_1000", |b| {
        b.iter(|| black_box(aoi2.update_observer(&idx2, 999, [50.0, 50.0])));
    });
    g.bench_function("aoi2_remove_observer", |b| {
        b.iter(|| {
            aoi2.update_observer_into(&idx2, 998, [50.0, 50.0], &mut AoiDiff::default());
            aoi2.remove_observer(998);
        });
    });
    g.bench_function("aoi2_visible_for", |b| {
        aoi2.update_observer_into(&idx2, 997, [50.0, 50.0], &mut AoiDiff::default());
        b.iter(|| black_box(aoi2.visible_for(997)));
    });
    g.bench_function("aoi_diff_clear", |b| {
        let mut diff = AoiDiff::default();
        b.iter(|| black_box(diff.clear()));
    });

    g.finish();
}

criterion_group!(benches, bench_spatial, bench_spatial_remaining);
criterion_main!(benches);
