//! DHAT heap-allocation verification for `engine-core` rewind & clock hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use engine_core::{EntityId, FixedClock, Hitbox, RewindManager, Shape, TransformSnapshot};
use glam::{Quat, Vec3};

#[test]
#[cfg_attr(miri, ignore = "dhat global allocator/quanta use unsupported asm")]
fn dhat_zero_alloc_core_rewind_and_clock() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let mut clock = FixedClock::new(60);
    let mut rm = RewindManager::new(32);
    let target = EntityId(1);
    let shooter = EntityId(2);
    rm.add_hitbox(
        target,
        Hitbox {
            part: 0,
            shape: Shape::Sphere {
                center: Vec3::ZERO,
                radius: 1.0,
            },
        },
    );

    // Warmup ring buffer to full capacity (32 ticks)
    for t in 0..32u64 {
        rm.record(
            target,
            TransformSnapshot::new(t, Vec3::new(t as f32 * 0.1, 0.0, 0.0), Quat::IDENTITY),
        );
    }
    let _ = rm.raycast(15.5, Vec3::new(0.0, 0.0, -5.0), Vec3::Z, 20.0, Some(shooter));

    // ─── Measure hot-path allocations ────────────────────────────────────────
    let before = dhat::HeapStats::get();

    for t in 32..82u64 {
        let _ctx = clock.advance();
        rm.record(
            target,
            TransformSnapshot::new(t, Vec3::new(t as f32 * 0.1, 0.0, 0.0), Quat::IDENTITY),
        );
        let _hit = rm.raycast(
            (t - 5) as f32 + 0.5,
            Vec3::new(0.0, 0.0, -5.0),
            Vec3::Z,
            20.0,
            Some(shooter),
        );
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in core rewind/clock hot paths, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
