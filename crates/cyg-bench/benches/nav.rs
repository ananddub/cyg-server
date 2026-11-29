//! Benchmarks for `engine-nav`: grid A*, navmesh paths, and mesh construction.
//!
//! SKIPPED (with reason):
//! - `NavMesh2D::from_file`: reads a mesh file from the filesystem.
//! - `NavMesh2D::from_bytes`: polyanya 0.16 exposes no public serializer to produce fixture
//!   bytes from within the workspace (external tooling writes them).
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_nav::{NavGrid2D, NavMesh2D, NavMesh3D};

fn bench_nav(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_nav");

    // 1. 64x64 open grid A*
    let nav_open = NavGrid2D::new(64, 64, vec![0u8; 64 * 64]);
    g.bench_function("astar_64x64_open", |b| {
        b.iter(|| black_box(nav_open.find_path(black_box((0, 0)), black_box((60, 60)))));
    });

    // 2. 64x64 grid with wall obstacle
    let mut solid = vec![0u8; 64 * 64];
    for y in 0..50 {
        solid[y * 64 + 32] = 1;
    }
    let nav_wall = NavGrid2D::new(64, 64, solid);
    g.bench_function("astar_64x64_with_wall", |b| {
        b.iter(|| black_box(nav_wall.find_path(black_box((10, 10)), black_box((50, 10)))));
    });

    // 3. Out-of-bounds / unreachable fast reject
    g.bench_function("astar_oob_reject", |b| {
        b.iter(|| black_box(nav_open.find_path(black_box((0, 0)), black_box((999, 999)))));
    });

    // 4. O(1) walkable check
    g.bench_function("is_walkable_check", |b| {
        b.iter(|| black_box(nav_wall.is_walkable(black_box(32), black_box(25))));
    });

    // 5. NavMesh2D point_in_mesh & find_path
    let mesh2d = NavMesh2D::from_trimesh(
        vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    g.bench_function("navmesh2d_point_in_mesh", |b| {
        b.iter(|| black_box(mesh2d.point_in_mesh(black_box((5.0, 5.0)))));
    });
    g.bench_function("navmesh2d_find_path", |b| {
        b.iter(|| black_box(mesh2d.find_path(black_box((1.0, 1.0)), black_box((9.0, 9.0)))));
    });

    // 6. NavMesh3D bounds check
    let nav3d = NavMesh3D::default();
    g.bench_function("navmesh3d_is_in_bounds", |b| {
        b.iter(|| black_box(nav3d.is_in_bounds(black_box([5.0, 0.0, 5.0]))));
    });

    g.finish();
}

criterion_group!(benches, bench_nav, bench_nav_remaining);
criterion_main!(benches);

// ─── Remaining public API (see file header for skip reasons) ─────────────────
fn bench_nav_remaining(c: &mut Criterion) {
    use criterion::BatchSize;
    use glam30::Vec2;
    use polyanya::{Polygon, Vertex};

    let mut g = c.benchmark_group("engine_nav");

    // 64x64 open grid, 8-direction A* (corner-safe, octile heuristic)
    let nav_open = NavGrid2D::new(64, 64, vec![0u8; 64 * 64]);
    g.bench_function("astar_8dir_64x64_open", |b| {
        b.iter(|| black_box(nav_open.find_path_8dir(black_box((0, 0)), black_box((60, 60)))));
    });
    g.bench_function("grid_from_json", |b| {
        let json = r#"{"width":4,"height":4,"solid":[0,0,0,0,0,1,0,0,0,0,0,0,0,0,1,0]}"#;
        b.iter(|| black_box(NavGrid2D::from_json(json).unwrap()));
    });
    g.bench_function("grid_new", |b| {
        b.iter_batched(
            || vec![0u8; 64 * 64],
            |solid| black_box(NavGrid2D::new(64, 64, solid)),
            BatchSize::SmallInput,
        );
    });

    // NavMesh2D::new — direct polyanya Mesh build from a 2-triangle square
    let vertices = vec![
        Vertex { coords: Vec2::new(0.0, 0.0), polygons: vec![0, 1], is_corner: false },
        Vertex { coords: Vec2::new(10.0, 0.0), polygons: vec![0, u32::MAX], is_corner: true },
        Vertex { coords: Vec2::new(10.0, 10.0), polygons: vec![0, 1], is_corner: false },
        Vertex { coords: Vec2::new(0.0, 10.0), polygons: vec![1, u32::MAX], is_corner: true },
    ];
    let polygons = vec![
        Polygon { vertices: vec![0, 1, 2], is_one_way: false },
        Polygon { vertices: vec![0, 2, 3], is_one_way: false },
    ];
    g.bench_function("navmesh2d_new_2tris", |b| {
        b.iter(|| black_box(NavMesh2D::new(vertices.clone(), polygons.clone()).unwrap()));
    });

    // NavMesh3D ctor + baked-data wrapper (rerecast payload is opaque here)
    g.bench_function("navmesh3d_new", |b| {
        b.iter(|| black_box(NavMesh3D::new()));
    });
    g.bench_function("navmesh3d_from_baked", |b| {
        b.iter(|| black_box(NavMesh3D::from_baked(vec![0u8; 128])));
    });

    g.finish();
}
