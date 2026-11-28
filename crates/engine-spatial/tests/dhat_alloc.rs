//! DHAT heap-allocation verification for `engine-spatial` query & AOI hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use engine_spatial::{AoiDiff, AoiTracker3D, SpatialHit, SpatialIndex3D};

#[test]
fn dhat_zero_alloc_spatial_queries_and_aoi() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let mut index = SpatialIndex3D::new();
    for id in 1..=200u32 {
        let f = id as f64;
        index.upsert(id, [f * 2.0, 0.0, (f % 10.0) * 3.0]);
    }

    let mut hits: Vec<SpatialHit> = Vec::with_capacity(200);
    let mut aoi = AoiTracker3D::new(25.0, 30.0);
    let mut diff = AoiDiff {
        entered: Vec::with_capacity(64),
        stayed: Vec::with_capacity(64),
        left: Vec::with_capacity(64),
    };

    // Warmup buffers & internal AOI visible map
    index.query_radius_into([50.0, 0.0, 10.0], 25.0, &mut hits);
    aoi.update_observer_into(&index, 1, [50.0, 0.0, 10.0], &mut diff);
    aoi.update_observer_into(&index, 1, [52.0, 0.0, 10.0], &mut diff);

    // ─── Measure hot-path allocations ────────────────────────────────────────
    let before = dhat::HeapStats::get();

    for i in 0..50 {
        let x = 50.0 + (i % 5) as f64;
        index.query_radius_into([x, 0.0, 10.0], 25.0, &mut hits);
        aoi.update_observer_into(&index, 1, [x, 0.0, 10.0], &mut diff);
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in spatial query/AOI hot paths, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
