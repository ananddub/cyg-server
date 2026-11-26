use criterion::{Criterion, criterion_group, criterion_main};
use engine_physics::{
    BodyKind, ColliderShape2D, ColliderShape3D, PhysicsWorld2D, PhysicsWorld3D,
};
use glam::{Vec2, Vec3};

fn bench_physics(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_physics");

    // 1. 2D empty world step
    let mut w2_empty = PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0);
    g.bench_function("world2d_step_empty", |b| {
        b.iter(|| w2_empty.step());
    });

    // 2. 2D world with 50 dynamic bodies
    let mut w2_50 = PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0);
    for i in 1..=50u32 {
        w2_50.spawn_body(
            i,
            BodyKind::Dynamic,
            Vec2::new((i % 10) as f32 * 2.0, (i / 10) as f32 * 2.0),
            ColliderShape2D::Ball { radius: 0.5 },
            false,
        );
    }
    g.bench_function("world2d_step_50_bodies", |b| {
        b.iter(|| w2_50.step());
    });

    // 3. 3D empty world step
    let mut w3_empty = PhysicsWorld3D::new(Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0);
    g.bench_function("world3d_step_empty", |b| {
        b.iter(|| w3_empty.step());
    });

    // 4. 3D world with 50 dynamic bodies
    let mut w3_50 = PhysicsWorld3D::new(Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0);
    for i in 1..=50u32 {
        w3_50.spawn_body(
            i,
            BodyKind::Dynamic,
            Vec3::new((i % 10) as f32 * 2.0, (i / 10) as f32 * 2.0, 0.0),
            ColliderShape3D::Ball { radius: 0.5 },
            false,
        );
    }
    g.bench_function("world3d_step_50_bodies", |b| {
        b.iter(|| w3_50.step());
    });

    g.finish();
}

criterion_group!(benches, bench_physics);
criterion_main!(benches);
