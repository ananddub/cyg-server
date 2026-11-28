//! Bolero fuzzing & property harnesses for `engine-core` rewind, hitboxes, and rate limits.

use engine_core::{EntityId, Hitbox, RewindManager, Shape, TransformSnapshot};
use glam::{Quat, Vec3};

#[test]
fn fuzz_rewind_manager_raycast_and_overlap_never_panic() {
    let mut rm = RewindManager::new(32);
    let e = EntityId(1);
    rm.add_hitbox(
        e,
        Hitbox {
            part: 0,
            shape: Shape::Sphere {
                center: Vec3::ZERO,
                radius: 1.0,
            },
        },
    );
    rm.record(e, TransformSnapshot::new(10, Vec3::ZERO, Quat::IDENTITY));
    rm.record(e, TransformSnapshot::new(20, Vec3::new(4.0, 0.0, 0.0), Quat::IDENTITY));

    bolero::check!()
        .with_type::<([f32; 3], [f32; 3], f32, f32)>()
        .for_each(|&(o, d, max_dist, target_tick)| {
            let origin = Vec3::from_array(o);
            let dir = Vec3::from_array(d);
            if let Some(hit) = rm.raycast(target_tick, origin, dir, max_dist, Some(EntityId(99))) {
                assert!(hit.distance.is_finite());
            }
            let _ = rm.overlap(target_tick, origin, max_dist, Some(EntityId(99)), true);
        });
}
