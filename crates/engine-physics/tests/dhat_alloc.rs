//! DHAT heap-allocation verification for `engine-physics` snapshot & raycast hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use engine_physics::{
    BONE_HEAD, BodyKind, BodySnapshot3D, BoneHistoryBuffer, ColliderShape3D, PhysicsWorld3D,
    SkeletalLagCompensator, SkeletonPose,
};
use glam::{Quat, Vec3};

#[test]
fn dhat_zero_alloc_physics_snapshot_and_raycast() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let mut world = PhysicsWorld3D::new(Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0);
    for id in 1..=20u32 {
        world.spawn_body(
            id,
            BodyKind::Dynamic,
            Vec3::new(id as f32 * 2.0, 5.0, 0.0),
            ColliderShape3D::Ball { radius: 0.5 },
            false,
        );
    }
    world.step();

    let mut snap_buf: Vec<BodySnapshot3D> = Vec::with_capacity(32);

    // Warmup snapshot buffer & query pipeline
    world.snapshot_bodies_into(&mut snap_buf);
    let _ = world.raycast(Vec3::new(2.0, 5.0, -5.0), Vec3::Z, 20.0, true);

    // Warmup BoneHistoryBuffer ring & SkeletalLagCompensator (after capacity is full)
    let mut bone_ring = BoneHistoryBuffer::new(16);
    for tick in 0..16u64 {
        bone_ring.record(SkeletonPose {
            entity_id: 1,
            tick,
            time_secs: tick as f64 * 0.016,
            root_pos: Vec3::new(tick as f32, 0.0, 0.0),
            root_rot: Quat::IDENTITY,
            bones: Vec::new(),
        });
    }
    let mut skel_comp = SkeletalLagCompensator::humanoid(16);
    skel_comp.record_pose(1, 1, 1.0, Vec3::new(10.0, 0.0, 0.0), Quat::IDENTITY, Vec::new());
    skel_comp.record_pose(1, 2, 2.0, Vec3::new(20.0, 0.0, 0.0), Quat::IDENTITY, Vec::new());
    let _ = skel_comp.raycast_rewound(Vec3::new(-50.0, 0.0, 0.0), Vec3::Z, 10.0, 1.5, None);
    let _ = BONE_HEAD;

    // ─── Measure hot-path allocations ────────────────────────────────────────
    let before = dhat::HeapStats::get();

    for i in 0..50u64 {
        world.snapshot_bodies_into(&mut snap_buf);
        let _hit = world.raycast(Vec3::new(2.0, 5.0, -5.0), Vec3::Z, 20.0, true);
        // Ring buffer overwrite after warmup -> 0 allocations
        bone_ring.record(SkeletonPose {
            entity_id: 1,
            tick: 16 + i,
            time_secs: (16 + i) as f64 * 0.016,
            root_pos: Vec3::ZERO,
            root_rot: Quat::IDENTITY,
            bones: Vec::new(),
        });
        // Rewound raycast miss -> 0 allocations
        let _miss = skel_comp.raycast_rewound(Vec3::new(-50.0, 0.0, 0.0), Vec3::Z, 10.0, 1.5, None);
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in physics snapshot/raycast hot paths, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
