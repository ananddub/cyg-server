use super::*;
use bevy_ecs::prelude::*;

// ─── ADVERSARIAL: non-finite velocity must be rejected/sanitized ────────────
#[test]
fn bug19_non_finite_velocity_must_not_poison_body_position() {
    let mut world = PhysicsWorld2D::new(Vec2::new(0.0, -10.0), 1.0 / 60.0);
    world.spawn_body(
        1,
        BodyKind::Dynamic,
        Vec2::ZERO,
        ColliderShape2D::Ball { radius: 0.5 },
        false,
    );
    world.set_velocity(1, Vec2::new(f32::NAN, f32::INFINITY));
    for _ in 0..120 {
        world.step();
    }
    let p = world.position(1).expect("body exists");
    assert!(
        p.is_finite(),
        "BUG-19: NaN/Inf velocity poisoned body position: {p:?}"
    );
    assert!(
        world.velocity(1).unwrap().is_finite(),
        "BUG-19: NaN/Inf velocity was stored back into the world"
    );
}
use bevy_ecs::system::RunSystemOnce;
use engine_core::{EntityId, Position3D};
use glam::{Vec2, Vec3};

#[test]
fn physics_2d_gravity_collision_and_raycast() {
    let mut world = PhysicsWorld2D::new(Vec2::new(0.0, -10.0), 1.0 / 60.0);
    // Floor at y = 0
    world.spawn_body(
        1,
        BodyKind::Fixed,
        Vec2::new(0.0, -1.0),
        ColliderShape2D::Cuboid { hx: 20.0, hy: 1.0 },
        false,
    );
    // Falling ball above floor
    world.spawn_body(
        2,
        BodyKind::Dynamic,
        Vec2::new(0.0, 2.0),
        ColliderShape2D::Ball { radius: 0.5 },
        false,
    );

    let mut collided = false;
    for _ in 0..60 {
        world.step();
        if world
            .collisions
            .iter()
            .any(|c| c.started && ((c.entity_a == 1 && c.entity_b == 2) || (c.entity_a == 2 && c.entity_b == 1)))
        {
            collided = true;
        }
    }
    assert!(collided, "Falling ball should collide with floor");
    assert!(world.position(2).unwrap().y < 2.0);

    // Raycast down from y = 10 -> hits ball (2)
    let hit = world.raycast(Vec2::new(0.0, 10.0), Vec2::new(0.0, -1.0), 20.0, true).unwrap();
    assert_eq!(hit.entity_id, Some(2));
}

#[test]
fn physics_3d_raycast_removal_and_ecs_sync() {
    let mut phys = PhysicsWorld3D::new(Vec3::ZERO, 1.0 / 128.0);
    phys.spawn_body(
        10,
        BodyKind::Dynamic,
        Vec3::new(0.0, 0.0, 10.0),
        ColliderShape3D::CapsuleY {
            half_height: 0.5,
            radius: 0.5,
        },
        false,
    );
    phys.set_velocity(10, Vec3::new(10.0, 0.0, 0.0));
    phys.step();

    let pos = phys.position(10).unwrap();
    assert!(pos.x > 0.0);

    // Raycast towards entity 10
    let hit = phys
        .raycast(Vec3::new(pos.x, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 50.0, true)
        .unwrap();
    assert_eq!(hit.entity_id, Some(10));

    // ECS sync check
    let mut ecs = World::new();
    let e = ecs.spawn((EntityId::from(10), Position3D::default())).id();
    ecs.insert_resource(phys);
    ecs.run_system_once(|phys: Res<PhysicsWorld3D>, mut q: Query<(&EntityId, &mut Position3D)>| {
        phys.sync_to_ecs(&mut q);
    })
    .unwrap();
    assert!(ecs.get::<Position3D>(e).unwrap().0.x > 0.0);

    // Removal
    assert!(ecs.resource_mut::<PhysicsWorld3D>().remove_entity(10));
    assert!(ecs.resource::<PhysicsWorld3D>().position(10).is_none());
}

#[test]
fn json_map_loader_2d_and_3d_with_fixed_step() {
    let map_2d_json = r#"{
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

    let mut w2 = PhysicsWorld2D::from_json(map_2d_json, 1.0 / 60.0).unwrap();
    w2.step();
    // Tile 0 is at x=1.0, y=1.0 (id = 100_000)
    let hit = w2.raycast(Vec2::new(1.0, 10.0), Vec2::new(0.0, -1.0), 20.0, true).unwrap();
    assert_eq!(hit.entity_id, Some(100_000));

    let mut acc = 0.0;
    assert_eq!(w2.step_fixed(&mut acc, 1.0 / 30.0), 2);

    let map_3d_json = r#"{
        "bodies": [
            {
                "id": 50,
                "pos": [0.0, 0.0, 5.0],
                "shape": { "Cuboid": { "hx": 1.0, "hy": 1.0, "hz": 1.0 } }
            }
        ]
    }"#;
    let mut w3 = PhysicsWorld3D::from_json(map_3d_json, 1.0 / 128.0).unwrap();
    w3.step();
    let hit3 = w3.raycast(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 20.0, true).unwrap();
    assert_eq!(hit3.entity_id, Some(50));

    assert!(matches!(
        PhysicsWorld2D::from_json("{bad json", 1.0 / 60.0),
        Err(PhysicsError::Json(_))
    ));
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_physics_3d_dynamic_body_stays_finite(
            px in -500.0f32..500.0f32,
            py in -500.0f32..500.0f32,
            pz in -500.0f32..500.0f32,
            vx in -100.0f32..100.0f32,
            vy in -100.0f32..100.0f32,
            vz in -100.0f32..100.0f32,
            steps in 1usize..10,
        ) {
            let mut w = PhysicsWorld3D::new(Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0);
            w.spawn_body(
                1,
                BodyKind::Dynamic,
                Vec3::new(px, py, pz),
                ColliderShape3D::Ball { radius: 0.5 },
                false,
            );
            w.set_velocity(1, Vec3::new(vx, vy, vz));
            for _ in 0..steps {
                w.step();
            }
            let pos = w.position(1).unwrap();
            let vel = w.velocity(1).unwrap();
            prop_assert!(pos.is_finite(), "position became non-finite: {pos:?}");
            prop_assert!(vel.is_finite(), "velocity became non-finite: {vel:?}");
        }

        #[test]
        fn proptest_physics_2d_and_3d_from_json_arbitrary_str_never_panics(s in ".*") {
            let _ = PhysicsWorld2D::from_json(&s, 1.0 / 60.0);
            let _ = PhysicsWorld3D::from_json(&s, 1.0 / 60.0);
        }

        #[test]
        fn proptest_physics_3d_step_fixed_accumulator_bounded(
            dt in 0.005f32..0.05f32,
            elapsed in 0.0f32..0.5f32,
        ) {
            let mut w = PhysicsWorld3D::new(Vec3::new(0.0, -9.81, 0.0), dt);
            let mut acc = 0.0f32;
            let _steps = w.step_fixed(&mut acc, elapsed);
            prop_assert!(acc.is_finite() && acc >= 0.0);
        }
    }
}

#[test]
fn rollback_snapshot_and_restore_determinism_2d_and_3d() {
    let mut w2 = PhysicsWorld2D::new(Vec2::new(0.0, -9.81), 1.0 / 60.0);
    w2.spawn_body(
        1,
        BodyKind::Dynamic,
        Vec2::new(0.0, 10.0),
        ColliderShape2D::Ball { radius: 0.5 },
        false,
    );
    for _ in 0..10 {
        w2.step();
    }
    let mut snap2 = Vec::new();
    w2.snapshot_bodies_into(&mut snap2);
    for _ in 0..15 {
        w2.step();
    }
    let expected2 = w2.position(1).unwrap();
    w2.restore_bodies(&snap2);
    for _ in 0..15 {
        w2.step();
    }
    let replayed2 = w2.position(1).unwrap();
    assert!((expected2 - replayed2).length() < 1e-4);

    let mut w3 = PhysicsWorld3D::new(Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0);
    w3.spawn_body(
        1,
        BodyKind::Dynamic,
        Vec3::new(0.0, 10.0, 0.0),
        ColliderShape3D::Ball { radius: 0.5 },
        false,
    );
    for _ in 0..10 {
        w3.step();
    }
    let snap3 = w3.snapshot_bodies();
    for _ in 0..15 {
        w3.step();
    }
    let expected3 = w3.position(1).unwrap();
    w3.restore_bodies(&snap3);
    for _ in 0..15 {
        w3.step();
    }
    let replayed3 = w3.position(1).unwrap();
    assert!((expected3 - replayed3).length() < 1e-4);
}


// ─── SKELETAL BONE-LEVEL LAG COMPENSATION TESTS ─────────────────────────────

use crate::skeleton::*;
use glam::Quat;

#[test]
fn skeletal_bone_transform_inverse_and_point_mapping() {
    let rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let bone = BoneTransform {
        pos: Vec3::new(10.0, 5.0, -2.0),
        rot,
        scale: Vec3::ONE,
    };

    let local_pt = Vec3::new(1.0, 2.0, 3.0);
    let world_pt = bone.transform_point(local_pt);
    let reconstructed_local = bone.inverse_transform_point(world_pt);

    assert!((reconstructed_local - local_pt).length() < 1e-4);

    let local_dir = Vec3::new(0.0, 1.0, 0.0);
    let world_dir = bone.rot * local_dir;
    let reconstructed_dir = bone.inverse_transform_dir(world_dir);
    assert!((reconstructed_dir - local_dir).length() < 1e-4);
}

#[test]
fn hitbox_geometric_intersections() {
    // 1. Sphere
    let sphere = HitboxShape::Sphere { radius: 1.0 };
    let hit = sphere.intersect_ray_local(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0), 10.0);
    assert!(hit.is_some());
    let (toi, norm) = hit.unwrap();
    assert!((toi - 4.0).abs() < 1e-4); // 5.0 - 1.0 radius = 4.0
    assert!((norm - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4);

    // Miss
    assert!(sphere.intersect_ray_local(Vec3::new(2.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0), 10.0).is_none());

    // 2. Capsule Y
    let capsule = HitboxShape::CapsuleY {
        radius: 0.5,
        half_height: 1.0,
    };
    // Hit cylinder body at y = 0
    let cap_hit = capsule.intersect_ray_local(Vec3::new(-3.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), 10.0);
    assert!(cap_hit.is_some());
    let (cap_toi, cap_norm) = cap_hit.unwrap();
    assert!((cap_toi - 2.5).abs() < 1e-4); // 3.0 - 0.5 = 2.5
    assert!((cap_norm - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-4);

    // Hit top hemisphere cap at y = 1.3
    let cap_top = capsule.intersect_ray_local(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 10.0);
    assert!(cap_top.is_some());
    let (top_toi, _) = cap_top.unwrap();
    assert!((top_toi - 3.5).abs() < 1e-4); // 5.0 - (1.0 + 0.5) = 3.5

    // 3. Box
    let b = HitboxShape::Box {
        half_extents: Vec3::new(1.0, 1.0, 1.0),
    };
    let box_hit = b.intersect_ray_local(Vec3::new(0.0, 0.0, -10.0), Vec3::new(0.0, 0.0, 1.0), 20.0);
    assert!(box_hit.is_some());
    assert!((box_hit.unwrap().0 - 9.0).abs() < 1e-4);
}

#[test]
fn bone_history_ring_buffer_sub_tick_interpolation() {
    let mut history = BoneHistoryBuffer::new(16);

    let pose1 = SkeletonPose {
        entity_id: 1,
        tick: 10,
        time_secs: 1.0,
        root_pos: Vec3::new(0.0, 0.0, 0.0),
        root_rot: Quat::IDENTITY,
        bones: vec![
            BoneTransform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
            BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0)),
        ],
    };

    let pose2 = SkeletonPose {
        entity_id: 1,
        tick: 20,
        time_secs: 2.0,
        root_pos: Vec3::new(10.0, 0.0, 0.0),
        root_rot: Quat::IDENTITY,
        bones: vec![
            BoneTransform::from_translation(Vec3::new(10.0, 1.0, 0.0)),
            BoneTransform::from_translation(Vec3::new(10.0, 2.0, 0.0)),
        ],
    };

    history.record(pose1);
    history.record(pose2);

    // Sample exactly in the middle at t = 1.5
    let sampled = history.sample_rewound(1.5).unwrap();
    assert_eq!(sampled.entity_id, 1);
    assert!((sampled.time_secs - 1.5).abs() < 1e-4);
    assert!((sampled.root_pos - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4);
    assert!((sampled.bones[0].pos - Vec3::new(5.0, 1.0, 0.0)).length() < 1e-4);
    assert!((sampled.bones[1].pos - Vec3::new(5.0, 1.9, 0.0)).length() < 1e-4);
}

#[test]
fn skeletal_lag_compensation_headshot_rewind_detection() {
    // Valve Counter-Strike / TF2 lag compensation scenario:
    // Attacker fires at enemy head at client timestamp 10.0s.
    // Packet travels over network and reaches server at 10.2s.
    // In that time, enemy ran from X = 5.0 to X = 9.0!
    let mut comp = SkeletalLagCompensator::humanoid(64);

    let target_id = 42;
    let attacker_id = 99;

    // Head bone is at index 5, radius 0.2
    let mut bones_t0 = vec![BoneTransform::IDENTITY; 14];
    bones_t0[BONE_HEAD as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0));

    let mut bones_t1 = vec![BoneTransform::IDENTITY; 14];
    bones_t1[BONE_HEAD as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0));

    // Record past state at 10.0s: enemy was at X = 5.0
    comp.record_pose(
        target_id,
        100,
        10.0,
        Vec3::new(5.0, 0.0, 0.0),
        Quat::IDENTITY,
        bones_t0,
    );

    // Record present state at 10.2s: enemy moved to X = 9.0
    comp.record_pose(
        target_id,
        112,
        10.2,
        Vec3::new(9.0, 0.0, 0.0),
        Quat::IDENTITY,
        bones_t1,
    );

    // Attacker shot at the head where they saw it at t = 10.0s: ray aimed at (5.0, 1.8, 0.0)
    let ray_origin = Vec3::new(5.0, 1.8, -5.0);
    let ray_dir = Vec3::new(0.0, 0.0, 1.0);

    // 1. Without lag compensation (evaluated at current server time 10.2s):
    // Enemy is already at X = 9.0, so the ray at X = 5.0 completely MISSES!
    let current_hit = comp.raycast_rewound(ray_origin, ray_dir, 50.0, 10.2, Some(attacker_id));
    assert!(current_hit.is_none());

    // 2. With Valve skeletal lag compensation (rewound to 10.0s):
    // Enemy skeleton is restored to X = 5.0, head is exactly at (5.0, 1.8, 0.0) -> HEADSHOT!
    let rewound_hit = comp.raycast_rewound(ray_origin, ray_dir, 50.0, 10.0, Some(attacker_id));
    assert!(rewound_hit.is_some());

    let hit = rewound_hit.unwrap();
    assert_eq!(hit.entity_id, target_id);
    assert_eq!(hit.bone_id, BONE_HEAD);
    assert_eq!(hit.bone_name, "head");
    assert_eq!(hit.damage_multiplier, 2.5); // 2.5x headshot multiplier!
    assert!((hit.point.x - 5.0).abs() < 0.25);
    assert!((hit.point.y - 1.8).abs() < 0.25);
}

#[test]
fn skeletal_lag_compensation_attacker_self_hit_ignored() {
    let mut comp = SkeletalLagCompensator::humanoid(64);
    let attacker_id = 7;

    let mut bones = vec![BoneTransform::IDENTITY; 14];
    bones[BONE_CHEST as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.0, 0.0));

    comp.record_pose(
        attacker_id,
        1,
        1.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        bones,
    );

    // Ray originating inside attacker chest
    let hit = comp.raycast_rewound(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        10.0,
        1.0,
        Some(attacker_id),
    );
    // Attacker does NOT hit themselves!
    assert!(hit.is_none());
}

#[test]
fn skeletal_lag_compensation_piercing_raycast_order() {
    let mut comp = SkeletalLagCompensator::humanoid(64);
    let target1 = 1;
    let target2 = 2;

    let mut bones = vec![BoneTransform::IDENTITY; 14];
    bones[BONE_HEAD as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0));

    // Target 1 at z = 5.0
    comp.record_pose(target1, 1, 1.0, Vec3::new(0.0, 0.0, 5.0), Quat::IDENTITY, bones.clone());
    // Target 2 behind Target 1 at z = 10.0
    comp.record_pose(target2, 1, 1.0, Vec3::new(0.0, 0.0, 10.0), Quat::IDENTITY, bones);

    let hits = comp.raycast_all_rewound(
        Vec3::new(0.0, 1.8, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        50.0,
        1.0,
        None,
    );

    assert_eq!(hits.len(), 2);
    // Closest hit first
    assert_eq!(hits[0].entity_id, target1);
    assert_eq!(hits[1].entity_id, target2);
    assert!(hits[0].toi < hits[1].toi);
}

proptest::proptest! {
    #[test]
    fn proptest_skeletal_rewind_raycast_finite_and_stable(
        rx in -10.0f32..10.0,
        ry in 0.0f32..5.0,
        rz in -10.0f32..10.0,
        dx in -1.0f32..1.0,
        dy in -1.0f32..1.0,
        dz in -1.0f32..1.0,
        t in 0.5f64..2.5,
    ) {
        let mut comp = SkeletalLagCompensator::humanoid(16);
        let mut bones = vec![BoneTransform::IDENTITY; 14];
        bones[BONE_HEAD as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0));
        bones[BONE_CHEST as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.0, 0.0));

        comp.record_pose(1, 10, 1.0, Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY, bones.clone());
        comp.record_pose(1, 20, 2.0, Vec3::new(2.0, 0.0, 2.0), Quat::IDENTITY, bones);

        let origin = Vec3::new(rx, ry, rz);
        let dir = Vec3::new(dx, dy, dz);

        let hit = comp.raycast_rewound(origin, dir, 50.0, t, None);
        if let Some(h) = hit {
            proptest::prop_assert!(h.toi >= 0.0 && h.toi <= 50.0);
            proptest::prop_assert!(h.point.is_finite());
            proptest::prop_assert!(h.normal.is_finite());
        }
    }
}


#[test]
fn skeletal_lag_compensation_custom_archetype_and_empty_default() {
    // 1. Generic `new()` does NOT force humanoid hitboxes
    let mut comp = SkeletalLagCompensator::new(32);
    comp.record_pose(
        1,
        1,
        1.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        vec![BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0))],
    );
    let miss = comp.raycast_rewound(
        Vec3::new(0.0, 1.8, -5.0),
        Vec3::new(0.0, 0.0, 1.0),
        20.0,
        1.0,
        None,
    );
    assert!(miss.is_none());

    // 2. Register a custom non-humanoid archetype (e.g. Vehicle / Boss weakspot)
    const VEHICLE_ARCHETYPE: u32 = 100;
    comp.register_archetype(
        VEHICLE_ARCHETYPE,
        vec![BoneHitbox::new(
            0,
            "engine_core",
            HitboxShape::Box {
                half_extents: Vec3::new(0.5, 0.5, 0.5),
            },
            Vec3::ZERO,
            3.0,
        )],
    );

    // Two entities share the same archetype without cloning Vec<BoneHitbox>
    comp.assign_archetype(10, VEHICLE_ARCHETYPE);
    comp.assign_archetype(11, VEHICLE_ARCHETYPE);
    comp.record_pose(
        10,
        1,
        1.0,
        Vec3::new(10.0, 0.0, 0.0),
        Quat::IDENTITY,
        vec![BoneTransform::from_translation(Vec3::new(0.0, 0.5, 0.0))],
    );
    comp.record_pose(
        11,
        1,
        1.0,
        Vec3::new(20.0, 0.0, 0.0),
        Quat::IDENTITY,
        vec![BoneTransform::from_translation(Vec3::new(0.0, 0.5, 0.0))],
    );

    let hit = comp
        .raycast_rewound(
            Vec3::new(20.0, 0.5, -5.0),
            Vec3::new(0.0, 0.0, 1.0),
            20.0,
            1.0,
            None,
        )
        .unwrap();
    assert_eq!(hit.entity_id, 11);
    assert_eq!(hit.bone_name, "engine_core");
    assert_eq!(hit.damage_multiplier, 3.0);

    // 3. Per-entity override takes precedence over archetype
    comp.register_hitboxes(
        10,
        vec![BoneHitbox::new(
            0,
            "armored_plate",
            HitboxShape::Sphere { radius: 1.0 },
            Vec3::ZERO,
            0.2,
        )],
    );
    let override_hit = comp
        .raycast_rewound(
            Vec3::new(10.0, 0.5, -5.0),
            Vec3::new(0.0, 0.0, 1.0),
            20.0,
            1.0,
            None,
        )
        .unwrap();
    assert_eq!(override_hit.entity_id, 10);
    assert_eq!(override_hit.bone_name, "armored_plate");
    assert_eq!(override_hit.damage_multiplier, 0.2);
}


// ─── SKELETAL LAG COMPENSATION EDGE-CASE & ADVERSARIAL TESTS ──────────────────

#[test]
fn skeletal_lag_compensation_adversarial_rays_and_inside_hitboxes() {
    let mut comp = SkeletalLagCompensator::new(8);
    comp.register_archetype(
        1,
        vec![
            BoneHitbox::new(0, "sphere", HitboxShape::Sphere { radius: 1.0 }, Vec3::ZERO, 1.0),
            BoneHitbox::new(
                1,
                "capsule",
                HitboxShape::CapsuleY {
                    radius: 0.5,
                    half_height: 1.0,
                },
                Vec3::new(5.0, 0.0, 0.0),
                1.0,
            ),
            BoneHitbox::new(
                2,
                "box",
                HitboxShape::Box {
                    half_extents: Vec3::ONE,
                },
                Vec3::new(10.0, 0.0, 0.0),
                1.0,
            ),
        ],
    );
    comp.assign_archetype(42, 1);
    // Empty bones array -> resolves against root_pos / root_rot
    comp.record_pose(42, 1, 1.0, Vec3::ZERO, Quat::IDENTITY, Vec::new());

    // Zero direction, negative max_dist, NaN origin/dir -> None, never panics
    assert!(comp.raycast_rewound(Vec3::ZERO, Vec3::ZERO, 10.0, 1.0, None).is_none());
    assert!(comp.raycast_rewound(Vec3::ZERO, Vec3::Z, -5.0, 1.0, None).is_none());
    assert!(comp.raycast_rewound(Vec3::NAN, Vec3::Z, 10.0, 1.0, None).is_none());
    assert!(comp.raycast_rewound(Vec3::ZERO, Vec3::NAN, 10.0, 1.0, None).is_none());

    // Ray originating INSIDE sphere, capsule, and box must still register exit hit cleanly
    let hit_sphere = comp.raycast_rewound(Vec3::ZERO, Vec3::Z, 5.0, 1.0, None);
    assert!(hit_sphere.is_some());
    assert_eq!(hit_sphere.unwrap().bone_name, "sphere");

    let hit_capsule = comp.raycast_rewound(Vec3::new(5.0, 0.0, 0.0), Vec3::Z, 5.0, 1.0, None);
    assert!(hit_capsule.is_some());
    assert_eq!(hit_capsule.unwrap().bone_name, "capsule");

    let hit_box = comp.raycast_rewound(Vec3::new(10.0, 0.0, 0.0), Vec3::Z, 5.0, 1.0, None);
    assert!(hit_box.is_some());
    assert_eq!(hit_box.unwrap().bone_name, "box");

    // remove_entity cleans up history, archetype, and hitboxes
    comp.remove_entity(42);
    assert_eq!(comp.tracked_count(), 0);
    assert!(comp.raycast_rewound(Vec3::ZERO, Vec3::Z, 10.0, 1.0, None).is_none());
}

#[test]
fn bone_history_ring_buffer_wraparound_and_clamping() {
    // Minimum capacity enforced is 8
    let mut buf = BoneHistoryBuffer::new(4);
    for t in 1..=20u64 {
        buf.record(SkeletonPose {
            entity_id: 1,
            tick: t,
            time_secs: t as f64,
            root_pos: Vec3::new(t as f32, 0.0, 0.0),
            root_rot: Quat::IDENTITY,
            bones: Vec::new(),
        });
    }
    assert_eq!(buf.len(), 8);
    assert_eq!(buf.oldest().unwrap().tick, 13);
    assert_eq!(buf.latest().unwrap().tick, 20);

    // Before oldest clamps to oldest (13)
    let before = buf.sample_rewound(1.0).unwrap();
    assert!((before.root_pos.x - 13.0).abs() < 1e-4);

    // After latest clamps to latest (20)
    let after = buf.sample_rewound(99.0).unwrap();
    assert!((after.root_pos.x - 20.0).abs() < 1e-4);
}


#[test]
fn skeleton_mutation_hardening_scale_caps_and_clear() {
    // 1. Non-unit scale & from_pos_rot
    let rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let b = BoneTransform {
        pos: Vec3::new(1.0, 2.0, 3.0),
        rot,
        scale: Vec3::new(2.0, 4.0, 2.0),
    };
    let b2 = BoneTransform::from_pos_rot(Vec3::new(1.0, 2.0, 3.0), rot);
    assert_ne!(b, b2);

    let local = Vec3::new(1.0, -0.5, 2.0);
    let world = b.transform_point(local);
    assert!((b.inverse_transform_point(world) - local).length() < 1e-4);

    let dir = Vec3::new(0.5, 1.0, -0.5);
    let wdir = b.rot * (dir * b.scale);
    assert!((b.inverse_transform_dir(wdir) - dir).length() < 1e-4);

    // 2. BoneHistoryBuffer::is_empty & clear
    let mut hist = BoneHistoryBuffer::new(8);
    assert!(hist.is_empty());
    hist.record(SkeletonPose {
        entity_id: 1,
        tick: 1,
        time_secs: 1.0,
        root_pos: Vec3::ZERO,
        root_rot: Quat::IDENTITY,
        bones: Vec::new(),
    });
    assert!(!hist.is_empty());
    hist.clear();
    assert!(hist.is_empty());
    assert_eq!(hist.len(), 0);

    // 3. Capsule bottom hemisphere cap & miss, Box miss & normal
    let cap = HitboxShape::CapsuleY {
        radius: 0.5,
        half_height: 1.0,
    };
    let bot_hit = cap
        .intersect_ray_local(Vec3::new(0.0, -5.0, 0.0), Vec3::new(0.0, 1.0, 0.0), 10.0)
        .unwrap();
    assert!((bot_hit.0 - 3.5).abs() < 1e-4);
    assert!((bot_hit.1 - Vec3::new(0.0, -1.0, 0.0)).length() < 1e-4);
    assert!(cap
        .intersect_ray_local(Vec3::new(5.0, 0.0, 0.0), Vec3::Y, 10.0)
        .is_none());

    let bx = HitboxShape::Box {
        half_extents: Vec3::new(1.0, 2.0, 1.0),
    };
    let bx_hit = bx
        .intersect_ray_local(Vec3::new(-4.0, 0.0, 0.0), Vec3::X, 10.0)
        .unwrap();
    assert!((bx_hit.0 - 3.0).abs() < 1e-4);
    assert!((bx_hit.1 - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-4);
    assert!(bx
        .intersect_ray_local(Vec3::new(5.0, 5.0, 0.0), Vec3::Z, 10.0)
        .is_none());
}
