//! Benchmarks for `engine-physics`: 2D/3D world stepping, body management, snapshots,
//! JSON map loading, and the skeletal lag-compensation stack.
//!
//! SKIPPED (with reason):
//! - `sync_to_ecs` (2D/3D): requires a bevy_ecs `World` + query fixture; ECS sync cost is
//!   exercised through engine-wasm room benches.
//! - `PhysicsError`/data-only types: no methods to bench.
use criterion::{Criterion, black_box, criterion_group, criterion_main};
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


// ─── Remaining public API ─────────────────────────────────────────────────────
fn bench_physics_remaining(c: &mut Criterion) {
    use criterion::BatchSize;
    use engine_physics::{
        BoneHitbox, BoneHistoryBuffer, BoneTransform, HitboxShape, MapLevel2D, PhysicsError,
        SkeletonPose, SkeletalLagCompensator,
    };
    use glam::Quat;
    use std::time::Instant;

    let mut g = c.benchmark_group("engine_physics");

    // ─── PhysicsWorld2D body management ───────────────────────────────────────
    let mut w2 = PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0);
    w2.spawn_body(1, BodyKind::Dynamic, Vec2::new(5.0, 5.0), ColliderShape2D::Ball { radius: 0.5 }, false);
    g.bench_function("world2d_spawn_body_ball", |b| {
        let mut n = 1000u32;
        b.iter(|| {
            n += 1;
            w2.spawn_body(n, BodyKind::Dynamic, Vec2::new(0.0, 10.0), ColliderShape2D::Ball { radius: 0.5 }, false);
            w2.remove_entity(n);
        });
    });
    g.bench_function("world2d_remove_entity", |b| {
        b.iter(|| {
            w2.spawn_body(999, BodyKind::Dynamic, Vec2::ZERO, ColliderShape2D::Ball { radius: 0.5 }, false);
            black_box(w2.remove_entity(999));
        });
    });
    g.bench_function("world2d_set_velocity", |b| {
        b.iter(|| w2.set_velocity(1, Vec2::new(1.0, 0.0)));
    });
    g.bench_function("world2d_position", |b| {
        b.iter(|| black_box(w2.position(1)));
    });
    g.bench_function("world2d_velocity", |b| {
        b.iter(|| black_box(w2.velocity(1)));
    });
    g.bench_function("world2d_step_fixed_16ms", |b| {
        let mut acc = 0.0f32;
        b.iter(|| black_box(w2.step_fixed(&mut acc, 0.016)));
    });
    g.bench_function("world2d_raycast_ball", |b| {
        b.iter(|| black_box(w2.raycast(Vec2::new(5.0, 20.0), Vec2::new(0.0, -1.0), 100.0, true)));
    });

    // ─── Snapshots ────────────────────────────────────────────────────────────
    let mut w2_snap = PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0);
    for i in 1..=50u32 {
        w2_snap.spawn_body(i, BodyKind::Dynamic, Vec2::new(i as f32, 10.0), ColliderShape2D::Ball { radius: 0.5 }, false);
    }
    let snap = w2_snap.snapshot_bodies();
    g.bench_function("world2d_snapshot_bodies_50_alloc", |b| {
        b.iter(|| black_box(w2_snap.snapshot_bodies()));
    });
    g.bench_function("world2d_snapshot_bodies_into_50", |b| {
        let mut out = Vec::with_capacity(50);
        b.iter(|| {
            w2_snap.snapshot_bodies_into(&mut out);
            black_box(out.len());
        });
    });
    g.bench_function("world2d_restore_bodies_50", |b| {
        b.iter(|| w2_snap.restore_bodies(black_box(&snap)));
    });

    // ─── JSON map loading ─────────────────────────────────────────────────────
    const MAP_2D_JSON: &str = r#"{
        "gravity": [0.0, 0.0],
        "bodies": [
            {
                "id": 1,
                "kind": "Dynamic",
                "pos": [5.0, 5.0],
                "shape": { "Ball": { "radius": 0.5 } }
            }
        ],
        "grid": {
            "tile_size": 2.0,
            "width": 3,
            "height": 1,
            "solid": [1, 0, 1]
        }
    }"#;
    g.bench_function("world2d_from_json_small_map", |b| {
        b.iter(|| black_box(PhysicsWorld2D::from_json(MAP_2D_JSON, 1.0 / 60.0).unwrap()));
    });
    g.bench_function("world2d_load_map_json_small_map", |b| {
        b.iter(|| black_box(w2_empty_reset().load_map_json(MAP_2D_JSON)));
    });
    g.bench_function("world2d_spawn_level_parsed", |b| {
        let level: MapLevel2D = serde_json::from_str(MAP_2D_JSON).unwrap();
        b.iter_batched(
            || PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0),
            |mut w| black_box(w.spawn_level(&level)),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("physics_error_display", |b| {
        let err = PhysicsError::Json(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData, "bench",
        )));
        b.iter(|| black_box(err.to_string()));
    });

    // ─── BoneTransform math ───────────────────────────────────────────────────
    let bt_a = BoneTransform::from_pos_rot(Vec3::ONE, Quat::IDENTITY);
    let bt_b = BoneTransform::from_translation(Vec3::new(1.0, 2.0, 3.0));
    g.bench_function("bone_transform_from_translation", |b| {
        b.iter(|| black_box(BoneTransform::from_translation(Vec3::ONE)));
    });
    g.bench_function("bone_transform_from_pos_rot", |b| {
        b.iter(|| black_box(BoneTransform::from_pos_rot(Vec3::ONE, Quat::IDENTITY)));
    });
    g.bench_function("bone_transform_point", |b| {
        b.iter(|| black_box(bt_a.transform_point(Vec3::ONE)));
    });
    g.bench_function("bone_transform_inverse_point", |b| {
        b.iter(|| black_box(bt_a.inverse_transform_point(Vec3::ONE)));
    });
    g.bench_function("bone_transform_inverse_dir", |b| {
        b.iter(|| black_box(bt_a.inverse_transform_dir(Vec3::Z)));
    });
    g.bench_function("bone_transform_interpolate", |b| {
        b.iter(|| black_box(bt_a.interpolate(&bt_b, black_box(0.5))));
    });

    // ─── HitboxShape ray tests (all 3 shapes) ─────────────────────────────────
    let hs_sphere = HitboxShape::Sphere { radius: 0.5 };
    let hs_capsule = HitboxShape::CapsuleY { radius: 0.3, half_height: 0.7 };
    let hs_box = HitboxShape::Box { half_extents: Vec3::new(0.5, 1.0, 0.3) };
    let ray_o = Vec3::new(0.0, 0.0, -5.0);
    let ray_d = Vec3::Z;
    g.bench_function("hitbox_shape_ray_sphere_hit", |b| {
        b.iter(|| black_box(hs_sphere.intersect_ray_local(ray_o, ray_d, 100.0)));
    });
    g.bench_function("hitbox_shape_ray_capsule_hit", |b| {
        b.iter(|| black_box(hs_capsule.intersect_ray_local(ray_o, ray_d, 100.0)));
    });
    g.bench_function("hitbox_shape_ray_box_hit", |b| {
        b.iter(|| black_box(hs_box.intersect_ray_local(ray_o, ray_d, 100.0)));
    });

    // ─── BoneHitbox ctors ─────────────────────────────────────────────────────
    g.bench_function("bone_hitbox_new", |b| {
        b.iter(|| {
            black_box(BoneHitbox::new(
                1,
                "head",
                HitboxShape::Sphere { radius: 0.15 },
                Vec3::new(0.0, 1.7, 0.0),
                4.0,
            ))
        });
    });
    g.bench_function("bone_hitbox_head", |b| {
        b.iter(|| black_box(BoneHitbox::head(0.15, 4.0)));
    });
    g.bench_function("bone_hitbox_chest", |b| {
        b.iter(|| black_box(BoneHitbox::chest(0.6, 0.3)));
    });
    g.bench_function("bone_hitbox_limb", |b| {
        b.iter(|| black_box(BoneHitbox::limb(5, "left-arm", 0.4, 0.12)));
    });

    // ─── SkeletonPose / history / lag compensator ─────────────────────────────
    fn hero_pose(entity_id: u32, tick: u64, time_secs: f64) -> SkeletonPose {
        SkeletonPose {
            entity_id,
            tick,
            time_secs,
            root_pos: Vec3::new(0.0, 1.0, 0.0),
            root_rot: Quat::IDENTITY,
            bones: (0..16)
                .map(|i| BoneTransform::from_pos_rot(Vec3::new(i as f32 * 0.1, 1.0, 0.0), Quat::IDENTITY))
                .collect(),
        }
    }

    let pose1 = hero_pose(1, 10, 1.0);
    let pose2 = hero_pose(1, 11, 1.008);
    g.bench_function("skeleton_pose_interpolate_16_bones", |b| {
        b.iter(|| black_box(pose1.interpolate(&pose2, black_box(1.004))));
    });

    let mut hist = BoneHistoryBuffer::new(64);
    for i in 0..16u64 {
        hist.record(hero_pose(1, 10 + i, 1.0 + i as f64 * 0.008));
    }
    g.bench_function("bone_history_record_16_bones", |b| {
        b.iter(|| hist.record(hero_pose(1, 99, 9.0)));
    });
    g.bench_function("bone_history_get_sample", |b| {
        b.iter(|| black_box(hist.get_sample(8)));
    });
    g.bench_function("bone_history_sample_rewound", |b| {
        b.iter(|| black_box(hist.sample_rewound(black_box(1.004))));
    });
    g.bench_function("bone_history_latest_oldest", |b| {
        b.iter(|| {
            black_box(hist.latest());
            black_box(hist.oldest());
        });
    });
    g.bench_function("bone_history_len_is_empty", |b| {
        b.iter(|| {
            black_box(hist.len());
            black_box(hist.is_empty());
        });
    });
    g.bench_function("bone_history_clear_16", |b| {
        b.iter_batched(
            || {
                let mut h = BoneHistoryBuffer::new(64);
                for i in 0..16u64 {
                    h.record(hero_pose(1, 10 + i, 1.0 + i as f64 * 0.008));
                }
                h
            },
            |mut h| black_box(h.clear()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("bone_history_new", |b| {
        b.iter(|| black_box(BoneHistoryBuffer::new(64)));
    });

    let mut comp = SkeletalLagCompensator::humanoid(64);
    for i in 0..8u64 {
        comp.record_pose(1, 10 + i, 1.0 + i as f64 * 0.008, Vec3::ONE, Quat::IDENTITY,
            (0..16).map(|bi| BoneTransform::from_pos_rot(Vec3::new(bi as f32 * 0.1, 1.0, 0.0), Quat::IDENTITY)).collect());
    }
    g.bench_function("compensator_humanoid_ctor", |b| {
        b.iter(|| black_box(SkeletalLagCompensator::humanoid(64)));
    });
    g.bench_function("compensator_with_default_hitboxes", |b| {
        let hb = vec![BoneHitbox::head(0.15, 4.0), BoneHitbox::chest(0.6, 0.3)];
        b.iter(|| black_box(SkeletalLagCompensator::with_default_hitboxes(64, hb.clone())));
    });
    g.bench_function("compensator_register_assign_archetype", |b| {
        b.iter(|| {
            comp.register_archetype(1, vec![BoneHitbox::chest(0.6, 0.3)]);
            comp.assign_archetype(777, 1);
        });
    });
    g.bench_function("compensator_register_hitboxes", |b| {
        b.iter(|| comp.register_hitboxes(778, vec![BoneHitbox::head(0.15, 4.0)]));
    });
    g.bench_function("compensator_record_pose_16_bones", |b| {
        let mut t = 100u64;
        let mut secs = 10.0f64;
        b.iter(|| {
            t += 1;
            secs += 0.008;
            comp.record_pose(1, t, secs, Vec3::ONE, Quat::IDENTITY,
                (0..16).map(|bi| BoneTransform::from_pos_rot(Vec3::new(bi as f32 * 0.1, 1.0, 0.0), Quat::IDENTITY)).collect());
        });
    });
    g.bench_function("compensator_raycast_rewound_hit", |b| {
        b.iter(|| {
            black_box(comp.raycast_rewound(
                Vec3::new(0.0, 1.0, -10.0),
                Vec3::Z,
                100.0,
                1.004,
                None,
            ))
        });
    });
    g.bench_function("compensator_raycast_all_rewound", |b| {
        b.iter(|| {
            black_box(comp.raycast_all_rewound(
                Vec3::new(0.0, 1.0, -10.0),
                Vec3::Z,
                100.0,
                1.004,
                None,
            ))
        });
    });
    g.bench_function("compensator_remove_entity", |b| {
        b.iter(|| {
            comp.record_pose(555, 1, 0.0, Vec3::ONE, Quat::IDENTITY, vec![]);
            comp.remove_entity(555);
        });
    });
    g.bench_function("compensator_prune_older_than", |b| {
        b.iter(|| comp.prune_older_than(0.0));
    });
    g.bench_function("compensator_tracked_count", |b| {
        b.iter(|| black_box(comp.tracked_count()));
    });
    black_box(Instant::now());

    g.finish();
}

fn w2_empty_reset() -> engine_physics::PhysicsWorld2D {
    engine_physics::PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0)
}

criterion_group!(benches, bench_physics, bench_physics_remaining);
criterion_main!(benches);
