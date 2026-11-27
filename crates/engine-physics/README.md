# `engine-physics`

Authoritative 2D & 3D Rapier physics worlds, JSON map loader, ECS sync, and **Valve Source-style Skeletal Bone-Level Lag Compensation**.

---

## Architecture & Purpose

`engine-physics` provides two complementary collision & raycast tiers:
1. **Macro World Physics (`world2d.rs`, `world3d.rs`):** Full `rapier2d` / `rapier3d` simulation with fixed-step accumulators, `BodySnapshot2D`/`3D` rollback, collision pair events, and ECS synchronization (`bevy_ecs`).
2. **Skeletal Bone-Level Lag Compensation (`skeleton.rs`):** Valve Source Engine-style circular pose history (`BoneHistoryBuffer`, 128 ticks) with sub-tick `lerp`/`slerp` interpolation and $O(1)$ zero-allocation local-space ray-vs-hitbox intersections (`Sphere`, `CapsuleY`, `Box`) for headshots (`2.5x`), chest (`1.0x`), and limbs (`0.75x`).

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting physics worlds, map loaders, types, and skeletal lag compensation APIs. |
| [`src/types.rs`](src/types.rs) | `BodyKind`, `ColliderShape2D`, `ColliderShape3D`, `RayHit2D`, `RayHit3D`, `CollisionPair`. |
| [`src/world2d.rs`](src/world2d.rs) | `PhysicsWorld2D` and `BodySnapshot2D` backed by `rapier2d`. |
| [`src/world3d.rs`](src/world3d.rs) | `PhysicsWorld3D` and `BodySnapshot3D` backed by `rapier3d`. |
| [`src/map_json.rs`](src/map_json.rs) | `MapLevel2D`, `MapLevel3D`, `MapBody2D`, `MapBody3D`, `TileGrid2D`, `PhysicsError` JSON map loader. |
| [`src/skeleton.rs`](src/skeleton.rs) | `SkeletalLagCompensator`, `BoneHistoryBuffer`, `SkeletonPose`, `BoneTransform`, `BoneHitbox`, `HitboxShape`, `BoneRayHit`. |

---

## Key Constants

Re-exported from [`engine-constants`](../engine-constants/README.md) (`engine_constants::physics`):
- `BONE_ROOT`..`BONE_RIGHT_CALF` (`0..=13`)
- `HEADSHOT_DAMAGE_MULTIPLIER` (`2.5`), `CHEST_DAMAGE_MULTIPLIER` (`1.0`), `LIMB_DAMAGE_MULTIPLIER` (`0.75`)
- `DEFAULT_HISTORY_SECONDS` (`1.5`), `DEFAULT_SKELETON_HISTORY_CAPACITY` (`128`)

---

## Testing

```bash
cargo test -p engine-physics
```
Includes proptest fuzzing for JSON map loading, fixed-step accumulators, and skeletal rewind raycasts.
