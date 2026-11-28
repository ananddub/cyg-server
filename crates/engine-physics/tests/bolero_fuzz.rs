//! Bolero fuzzing & property harnesses for `engine-physics` map loaders and skeletal rewind.
//!
//! Runs automatically under `cargo test -p engine-physics --test bolero_fuzz`
//! and can be driven by libFuzzer/AFL/Kani via `cargo bolero test`.

use engine_physics::{
    BONE_HEAD, BoneTransform, PhysicsWorld2D, PhysicsWorld3D, SkeletalLagCompensator,
};
use glam::{Quat, Vec3};

#[test]
fn fuzz_map_json_loaders_never_panic() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Ok(s) = std::str::from_utf8(bytes) {
            let _ = PhysicsWorld2D::from_json(s, 1.0 / 60.0);
            let _ = PhysicsWorld3D::from_json(s, 1.0 / 60.0);
        }
    });
}

#[test]
fn fuzz_skeletal_lag_compensator_arbitrary_rays() {
    let mut comp = SkeletalLagCompensator::humanoid(16);
    let mut bones = vec![BoneTransform::IDENTITY; 14];
    bones[BONE_HEAD as usize] = BoneTransform::from_translation(Vec3::new(0.0, 1.8, 0.0));
    comp.record_pose(1, 10, 1.0, Vec3::ZERO, Quat::IDENTITY, bones.clone());
    comp.record_pose(1, 20, 2.0, Vec3::new(4.0, 0.0, 0.0), Quat::IDENTITY, bones);

    bolero::check!()
        .with_type::<([f32; 3], [f32; 3], f32, f64)>()
        .for_each(|&(o, d, max_dist, t)| {
            let origin = Vec3::from_array(o);
            let dir = Vec3::from_array(d);
            if let Some(hit) = comp.raycast_rewound(origin, dir, max_dist, t, None) {
                assert!(hit.toi >= 0.0 && hit.toi <= max_dist);
                assert!(hit.point.is_finite());
                assert!(hit.normal.is_finite());
            }
            let all = comp.raycast_all_rewound(origin, dir, max_dist, t, None);
            for w in all.windows(2) {
                assert!(w[0].toi <= w[1].toi);
            }
        });
}
