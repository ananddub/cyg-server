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
