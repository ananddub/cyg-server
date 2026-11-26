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

criterion_group!(benches, bench_spatial);
criterion_main!(benches);
