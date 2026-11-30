//! Edge-case, degenerate-input and property tests for worlds, raycasts and rewind.

use super::*;
use glam::{Quat, Vec2, Vec3};
use proptest::prelude::*;

fn ball2(w: &mut PhysicsWorld2D, id: u32, kind: BodyKind, p: Vec2, r: f32) {
    w.spawn_body(id, kind, p, ColliderShape2D::Ball { radius: r }, false);
}

#[test]
fn step_fixed_ignores_non_finite_and_negative_elapsed() {
    let mut w = PhysicsWorld2D::default();
    let mut acc = 0.0;
    for e in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0] {
        assert_eq!(w.step_fixed(&mut acc, e), 0, "elapsed={e}");
        assert!(acc.is_finite() && acc >= 0.0);
    }
    // A poisoned accumulator self-heals instead of spinning forever.
    let mut bad = f32::NAN;
    assert_eq!(w.step_fixed(&mut bad, 0.0), 0);
    assert_eq!(bad, 0.0);
    let mut inf = f32::INFINITY;
    assert_eq!(w.step_fixed(&mut inf, 0.0), 0);
    assert_eq!(inf, 0.0);
}

#[test]
fn step_fixed_caps_substeps_and_drops_backlog() {
    let mut w = PhysicsWorld3D::default();
    let mut acc = 0.0;
    assert_eq!(w.step_fixed(&mut acc, 100.0), 8);
    assert!(acc < w.integration_parameters.dt, "backlog must be dropped, acc={acc}");
    assert_eq!(w.step_fixed(&mut acc, 0.0), 0);
}

#[test]
fn collisions_report_started_then_stopped_and_clear_each_step() {
    let mut w = PhysicsWorld2D::new(Vec2::ZERO, 1.0 / 60.0);
    // Sensor zone crossed by a dynamic body (fixed/kinematic pairs never generate events).
    w.spawn_body(1, BodyKind::Fixed, Vec2::ZERO, ColliderShape2D::Ball { radius: 1.0 }, true);
    ball2(&mut w, 2, BodyKind::Dynamic, Vec2::new(5.0, 0.0), 0.5);
    w.set_velocity(2, Vec2::new(-10.0, 0.0));
    let (mut started, mut stopped) = (false, false);
    for _ in 0..200 {
        w.step();
        for c in &w.collisions {
            assert!(matches!((c.entity_a, c.entity_b), (1, 2) | (2, 1)));
            if c.started {
                started = true;
            } else {
                stopped = true;
            }
        }
    }
    assert!(started && stopped, "started={started} stopped={stopped}");
    w.step();
    let first = w.collisions.len();
    w.step();
    assert!(first <= 2 && w.collisions.len() <= 2);
}

#[test]
fn removed_entity_collider_events_are_not_reported() {
    let mut w = PhysicsWorld3D::new(Vec3::ZERO, 1.0 / 60.0);
    w.spawn_body(1, BodyKind::Fixed, Vec3::ZERO, ColliderShape3D::Ball { radius: 1.0 }, false);
    w.spawn_body(2, BodyKind::Dynamic, Vec3::new(0.5, 0.0, 0.0), ColliderShape3D::Ball { radius: 1.0 }, false);
    assert!(w.remove_entity(2));
    assert!(!w.remove_entity(2));
    w.step();
    assert!(w.collisions.is_empty());
    assert!(w.position(2).is_none() && w.velocity(2).is_none());
}

#[test]
fn respawn_same_entity_replaces_body() {
    let mut w = PhysicsWorld2D::default();
    ball2(&mut w, 7, BodyKind::Fixed, Vec2::new(1.0, 1.0), 0.5);
    ball2(&mut w, 7, BodyKind::Fixed, Vec2::new(9.0, 9.0), 0.5);
    assert_eq!(w.rigid_body_set.len(), 1);
    assert_eq!(w.collider_set.len(), 1);
    assert_eq!(w.position(7), Some(Vec2::new(9.0, 9.0)));
}

#[test]
fn raycast_2d_rejects_degenerate_inputs() {
    let mut w = PhysicsWorld2D::default();
    ball2(&mut w, 1, BodyKind::Fixed, Vec2::new(5.0, 0.0), 1.0);
    w.step();
    let o = Vec2::ZERO;
    let x = Vec2::X;
    assert!(w.raycast(o, x, 100.0, true).is_some());
    assert!(w.raycast(o, Vec2::ZERO, 100.0, true).is_none());
    assert!(w.raycast(o, Vec2::new(f32::NAN, 0.0), 100.0, true).is_none());
    assert!(w.raycast(Vec2::new(f32::INFINITY, 0.0), x, 100.0, true).is_none());
    assert!(w.raycast(o, x, f32::NAN, true).is_none());
    assert!(w.raycast(o, x, 0.0, true).is_none());
    assert!(w.raycast(o, x, -1.0, true).is_none());
    assert!(w.raycast(o, x, 3.0, true).is_none(), "max_toi short of target");
    let h = w.raycast(o, Vec2::new(10.0, 0.0), f32::INFINITY, true).unwrap();
    assert!((h.toi - 4.0).abs() < 1e-3 && h.entity_id == Some(1));
    assert!((h.normal - Vec2::NEG_X).length() < 1e-3);
}

#[test]
fn raycast_3d_rejects_degenerate_inputs_and_origin_inside() {
    let mut w = PhysicsWorld3D::default();
    w.spawn_body(1, BodyKind::Fixed, Vec3::new(0.0, 0.0, 5.0), ColliderShape3D::Cuboid { hx: 1.0, hy: 1.0, hz: 1.0 }, false);
    w.step();
    let z = Vec3::Z;
    let h = w.raycast(Vec3::ZERO, z * 3.0, 50.0, true).unwrap();
    assert!((h.toi - 4.0).abs() < 1e-3);
    assert!(w.raycast(Vec3::ZERO, Vec3::new(0.0, f32::NAN, 1.0), 50.0, true).is_none());
    assert!(w.raycast(Vec3::new(f32::NAN, 0.0, 0.0), z, 50.0, true).is_none());
    assert!(w.raycast(Vec3::ZERO, Vec3::ZERO, 50.0, true).is_none());
    assert!(w.raycast(Vec3::ZERO, z, f32::NAN, true).is_none());
    // Origin inside: solid -> immediate hit at toi 0; non-solid -> exits the far face.
    let inside = Vec3::new(0.0, 0.0, 5.0);
    assert_eq!(w.raycast(inside, z, 50.0, true).unwrap().toi, 0.0);
    assert!((w.raycast(inside, z, 50.0, false).unwrap().toi - 1.0).abs() < 1e-3);
}

#[test]
fn degenerate_colliders_do_not_panic_and_stay_finite() {
    let mut w = PhysicsWorld2D::default();
    for (i, shape) in [
        ColliderShape2D::Ball { radius: 0.0 },
        ColliderShape2D::Cuboid { hx: 0.0, hy: 0.0 },
        ColliderShape2D::CapsuleY { half_height: 0.0, radius: 0.0 },
    ]
    .into_iter()
    .enumerate()
    {
        w.spawn_body(i as u32, BodyKind::Dynamic, Vec2::new(i as f32, 0.0), shape, false);
    }
    let mut w3 = PhysicsWorld3D::default();
    for (i, shape) in [
        ColliderShape3D::Ball { radius: 0.0 },
        ColliderShape3D::Cuboid { hx: 0.0, hy: 0.0, hz: 0.0 },
        ColliderShape3D::CapsuleY { half_height: 0.0, radius: 0.0 },
    ]
    .into_iter()
    .enumerate()
    {
        w3.spawn_body(i as u32, BodyKind::Dynamic, Vec3::new(i as f32, 0.0, 0.0), shape, false);
    }
    for _ in 0..30 {
        w.step();
        w3.step();
    }
    for i in 0..3 {
        assert!(w.position(i).unwrap().is_finite());
        assert!(w3.position(i).unwrap().is_finite());
    }
    let _ = w.raycast(Vec2::new(-1.0, 0.0), Vec2::X, 10.0, true);
    let _ = w3.raycast(Vec3::new(-1.0, 0.0, 0.0), Vec3::X, 10.0, true);
}

#[test]
fn tile_grid_degenerate_inputs_do_not_panic() {
    let mut w = PhysicsWorld2D::default();
    w.spawn_level(&MapLevel2D {
        gravity: [0.0, 0.0],
        bodies: vec![],
        grid: Some(TileGrid2D { tile_size: 1.0, width: 0, height: 0, solid: vec![1, 1], id_offset: 0 }),
    });
    assert_eq!(w.rigid_body_set.len(), 0);
    w.spawn_level(&MapLevel2D {
        gravity: [0.0, 0.0],
        bodies: vec![],
        grid: Some(TileGrid2D { tile_size: 0.0, width: 2, height: 1, solid: vec![1, 0, 1], id_offset: u32::MAX }),
    });
    // id_offset saturates, so both solid cells map onto the same entity id (second replaces first).
    assert_eq!(w.rigid_body_set.len(), 1);
}

#[test]
fn json_map_errors_and_defaults() {
    assert!(PhysicsWorld2D::from_json("{", 1.0 / 60.0).is_err());
    assert!(PhysicsWorld3D::from_json("42", 1.0 / 60.0).is_err());
    let w = PhysicsWorld2D::from_json("{}", 0.0).unwrap();
    assert!(w.integration_parameters.dt > 0.0, "dt must be clamped positive");
    assert_eq!(w.gravity.y, -9.81);
    let mut w3 = PhysicsWorld3D::default();
    w3.load_map_json(r#"{"bodies":[{"id":3,"pos":[1,2,3],"shape":{"Ball":{"radius":1.0}}}]}"#).unwrap();
    assert_eq!(w3.position(3), Some(Vec3::new(1.0, 2.0, 3.0)));
}

#[test]
fn snapshot_into_reuses_buffer_and_restore_ignores_unknown() {
    let mut w = PhysicsWorld3D::default();
    for i in 0..4 {
        w.spawn_body(i, BodyKind::Dynamic, Vec3::splat(i as f32), ColliderShape3D::Ball { radius: 0.2 }, false);
    }
    let mut buf = Vec::with_capacity(16);
    w.snapshot_bodies_into(&mut buf);
    assert_eq!(buf.len(), 4);
    let cap = buf.capacity();
    w.snapshot_bodies_into(&mut buf);
    assert_eq!((buf.len(), buf.capacity()), (4, cap));
    let mut snap = buf.clone();
    snap.push(BodySnapshot3D { entity: 999, pos: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0], linvel: [0.0; 3], angvel: [0.0; 3] });
    w.restore_bodies(&snap);
    assert_eq!(w.snapshot_bodies().len(), 4);
    // Pod round-trip
    let bytes: &[u8] = bytemuck::cast_slice(&buf);
    assert_eq!(bytes.len(), buf.len() * std::mem::size_of::<BodySnapshot3D>());
}

fn pose(t: f64, x: f32) -> (f64, Vec3) {
    (t, Vec3::new(x, 0.0, 0.0))
}

#[test]
fn history_cow_borrows_on_clamp_and_owns_on_interpolation() {
    use std::borrow::Cow;
    let mut c = SkeletalLagCompensator::new(8);
    assert!(c.tracked_count() == 0);
    for (t, p) in [pose(1.0, 0.0), pose(2.0, 10.0)] {
        c.record_pose(1, t as u64, t, p, Quat::IDENTITY, vec![]);
    }
    let mut h = BoneHistoryBuffer::new(8);
    assert!(h.sample_rewound_cow(1.0).is_none());
    for (t, p) in [pose(1.0, 0.0), pose(2.0, 10.0), pose(2.0, 10.0)] {
        h.record(SkeletonPose { entity_id: 1, tick: 0, time_secs: t, root_pos: p, root_rot: Quat::IDENTITY, bones: vec![] });
    }
    assert!(matches!(h.sample_rewound_cow(0.0), Some(Cow::Borrowed(_))));
    assert!(matches!(h.sample_rewound_cow(9.0), Some(Cow::Borrowed(_))));
    let mid = h.sample_rewound_cow(1.5).unwrap();
    assert!(matches!(mid, Cow::Owned(_)));
    assert!((mid.root_pos.x - 5.0).abs() < 1e-4);
    // Duplicate timestamps never produce NaN.
    assert!(h.sample_rewound(2.0).unwrap().root_pos.is_finite());
    assert!(h.sample_rewound(f64::NAN).map_or(true, |p| p.root_pos.is_finite()));
}

#[test]
fn prune_older_than_drops_only_stale_entities() {
    let mut c = SkeletalLagCompensator::humanoid(8);
    c.record_pose(1, 1, 1.0, Vec3::ZERO, Quat::IDENTITY, vec![]);
    c.record_pose(2, 1, 10.0, Vec3::ZERO, Quat::IDENTITY, vec![]);
    c.prune_older_than(5.0);
    assert_eq!(c.tracked_count(), 1);
    c.prune_older_than(0.0);
    assert_eq!(c.tracked_count(), 1);
    c.prune_older_than(f64::INFINITY);
    assert_eq!(c.tracked_count(), 0);
}

#[test]
fn rewound_raycast_non_finite_and_empty_pose_are_safe() {
    let mut c = SkeletalLagCompensator::humanoid(8);
    c.record_pose(1, 1, 1.0, Vec3::new(0.0, 0.0, 5.0), Quat::IDENTITY, vec![]);
    let o = Vec3::ZERO;
    assert!(c.raycast_rewound(o, Vec3::Z, 20.0, f64::NAN, None).is_none());
    assert!(c.raycast_rewound(o, Vec3::Z, f32::NAN, 1.0, None).is_none());
    assert!(c.raycast_rewound(o, Vec3::Z, 0.0, 1.0, None).is_none());
    assert!(c.raycast_all_rewound(o, Vec3::NAN, 20.0, 1.0, None).is_empty());
    // With zero bones every hitbox falls back to the root; the nearest hit is deterministic.
    let h = c.raycast_rewound(o, Vec3::Z, 20.0, 1.0, None).unwrap();
    let all = c.raycast_all_rewound(o, Vec3::Z, 20.0, 1.0, None);
    assert_eq!(all.first().map(|a| a.toi), Some(h.toi));
    assert!(c.raycast_rewound(o, Vec3::Z, 20.0, 1.0, Some(1)).is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn prop_raycast_2d_hits_ball_at_expected_distance(
        cx in 2.0f32..50.0, r in 0.1f32..1.5, angle in -0.3f32..0.3,
    ) {
        let mut w = PhysicsWorld2D::new(Vec2::ZERO, 1.0 / 60.0);
        ball2(&mut w, 1, BodyKind::Fixed, Vec2::new(cx, 0.0), r);
        w.step();
        let dir = Vec2::new(angle.cos(), angle.sin());
        if let Some(h) = w.raycast(Vec2::ZERO, dir * 7.0, 1000.0, true) {
            prop_assert!(h.toi >= 0.0 && h.toi <= cx + r + 1e-3);
            prop_assert!(h.point.is_finite() && h.normal.is_finite());
            prop_assert!(((h.point - Vec2::new(cx, 0.0)).length() - r).abs() < 1e-2);
        } else {
            // A miss is only legal when the ray passes outside the circle.
            let perp = (Vec2::new(cx, 0.0)).perp_dot(dir).abs();
            prop_assert!(perp >= r - 1e-3);
        }
    }

    #[test]
    fn prop_arbitrary_floats_never_panic_raycast_and_step_fixed(
        o in prop::array::uniform3(prop::num::f32::ANY),
        d in prop::array::uniform3(prop::num::f32::ANY),
        m in prop::num::f32::ANY,
        e in prop::num::f32::ANY,
    ) {
        let mut w = PhysicsWorld3D::default();
        w.spawn_body(1, BodyKind::Fixed, Vec3::new(0.0, 0.0, 3.0), ColliderShape3D::Ball { radius: 1.0 }, false);
        w.step();
        if let Some(h) = w.raycast(Vec3::from_array(o), Vec3::from_array(d), m, true) {
            prop_assert!(h.point.is_finite() || !m.is_finite());
            prop_assert!(!h.toi.is_nan());
        }
        let mut acc = 0.0;
        let n = w.step_fixed(&mut acc, e);
        prop_assert!(n <= 8 && acc.is_finite());
    }

    #[test]
    fn prop_snapshot_restore_roundtrip_2d(
        px in -100.0f32..100.0, py in -100.0f32..100.0,
        vx in -50.0f32..50.0, vy in -50.0f32..50.0,
    ) {
        let mut w = PhysicsWorld2D::default();
        ball2(&mut w, 1, BodyKind::Dynamic, Vec2::new(px, py), 0.5);
        w.set_velocity(1, Vec2::new(vx, vy));
        let snap = w.snapshot_bodies();
        for _ in 0..5 { w.step(); }
        w.restore_bodies(&snap);
        prop_assert_eq!(w.snapshot_bodies(), snap);
    }

    #[test]
    fn prop_history_sample_within_bounds(
        times in prop::collection::vec(0.0f64..100.0, 1..40),
        q in -10.0f64..110.0,
        cap in 1usize..20,
    ) {
        let mut ts = times; ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut h = BoneHistoryBuffer::new(cap);
        for t in &ts {
            h.record(SkeletonPose { entity_id: 1, tick: 0, time_secs: *t, root_pos: Vec3::splat(*t as f32), root_rot: Quat::IDENTITY, bones: vec![] });
        }
        let s = h.sample_rewound(q).unwrap();
        let (lo, hi) = (h.oldest().unwrap().root_pos.x, h.latest().unwrap().root_pos.x);
        prop_assert!(s.root_pos.x >= lo - 1e-3 && s.root_pos.x <= hi + 1e-3);
    }
}
