use glam::{Quat, Vec3};

use crate::{EntityId, Hitbox, RewindManager, Shape, TransformSnapshot};

/// Distance from `p` to the shape's surface or inside it (`<= 0`).
fn distance(shape: &Shape, p: Vec3) -> f32 {
    match *shape {
        Shape::Sphere { center, radius } => p.distance(center) - radius,
        Shape::Cuboid { center, half } => {
            let q = (p - center).abs() - half;
            q.max(Vec3::ZERO).length() + q.max_element().min(0.0)
        }
        Shape::Capsule { a, b, radius } => {
            let axis = b - a;
            let t = ((p - a).dot(axis) / axis.length_squared().max(1e-12)).clamp(0.0, 1.0);
            p.distance(a + axis * t) - radius
        }
    }
}

/// The ray's entry found by walking along it: slow, but obviously right.
fn march(shape: &Shape, origin: Vec3, direction: Vec3) -> Option<f32> {
    let mut t = 0.0;
    for _ in 0..4_000 {
        let d = distance(shape, origin + direction * t);
        if d < 1e-4 {
            return Some(t);
        }
        t += d.max(1e-4);
        if t > 100.0 {
            break;
        }
    }
    None
}

/// A repeatable stream of numbers in `-1..1`.
struct Numbers(u32);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn point(&mut self, scale: f32) -> Vec3 {
        Vec3::new(self.next(), self.next(), self.next()) * scale
    }
}

#[test]
fn rays_enter_shapes_where_walking_along_them_does() {
    let mut random = Numbers(0x9E37_79B9);
    let (mut hits, mut misses) = (0, 0);
    for round in 0..30_000 {
        let size = random.next().abs() * 1.5 + 0.2;
        let shape = match round % 3 {
            0 => Shape::Sphere {
                center: random.point(1.0),
                radius: size,
            },
            1 => Shape::Cuboid {
                center: random.point(1.0),
                half: random.point(1.0).abs() + Vec3::splat(0.2),
            },
            _ => Shape::Capsule {
                a: random.point(1.5),
                b: random.point(1.5),
                radius: size * 0.6,
            },
        };
        let origin = random.point(5.0);
        // Aimed near the middle, so that many rays hit.
        let Some(direction) = (random.point(1.5) - origin).try_normalize() else {
            continue;
        };
        let found = shape.ray(origin, direction);
        let walked = march(&shape, origin, direction);
        match (found, walked) {
            (Some(a), Some(b)) => {
                hits += 1;
                assert!((a - b).abs() < 0.02, "{shape:?} from {origin}: {a} vs {b}");
            }
            (None, None) => misses += 1,
            // Walking stops just short of a surface the ray only grazes.
            (Some(a), None) | (None, Some(a)) => {
                let closest = (0..2_000)
                    .map(|i| distance(&shape, origin + direction * (i as f32 * 0.01)))
                    .fold(f32::MAX, f32::min);
                assert!(
                    closest.abs() < 0.01,
                    "{shape:?} from {origin} along {direction}: {a}, closest {closest}"
                );
            }
        }
    }
    assert!(hits > 5_000 && misses > 500, "{hits} hits, {misses} misses");
}

#[test]
fn a_ray_starting_inside_hits_at_once_and_one_pointing_away_misses() {
    let shapes = [
        Shape::Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
        },
        Shape::Cuboid {
            center: Vec3::ZERO,
            half: Vec3::ONE,
        },
        Shape::Capsule {
            a: Vec3::ZERO,
            b: Vec3::Y,
            radius: 1.0,
        },
    ];
    for shape in shapes {
        assert_eq!(shape.ray(Vec3::ZERO, Vec3::X), Some(0.0), "{shape:?}");
        assert_eq!(shape.ray(Vec3::new(5.0, 0.0, 0.0), Vec3::X), None);
        assert_eq!(shape.ray(Vec3::new(5.0, 0.0, 0.0), -Vec3::X), Some(4.0));
    }
}

fn at(tick: u64, x: f32, rot: Quat) -> TransformSnapshot {
    TransformSnapshot::new(tick, Vec3::new(x, 0.0, 0.0), rot)
}

/// A ray fired at `x` from below, along +Y.
fn shot(rewind: &RewindManager, tick: f32, x: f32) -> Option<(u32, i32)> {
    rewind
        .raycast(tick, Vec3::new(x, -10.0, 0.0), Vec3::Y, 100.0, None)
        .map(|hit| (hit.entity.0, hit.part))
}

const BODY: Hitbox = Hitbox {
    part: 1,
    shape: Shape::Sphere {
        center: Vec3::ZERO,
        radius: 0.5,
    },
};

#[test]
fn a_ray_meets_entities_where_they_were() {
    let mut rewind = RewindManager::new(64);
    rewind.add_hitbox(EntityId(7), BODY);
    for tick in 0..40 {
        rewind.record(EntityId(7), at(tick, tick as f32, Quat::IDENTITY));
    }
    assert_eq!(shot(&rewind, 10.0, 10.0), Some((7, 1)));
    assert_eq!(shot(&rewind, 10.0, 39.0), None, "it was not there yet");
    // Between two ticks it is between two places.
    assert_eq!(shot(&rewind, 10.5, 10.5), Some((7, 1)));
    assert_eq!(shot(&rewind, 39.0, 39.0), Some((7, 1)));
}

#[test]
fn hitboxes_turn_with_their_entity_and_the_nearest_wins() {
    let mut rewind = RewindManager::new(8);
    // A head one unit along the entity's +X.
    let head = Hitbox {
        part: 2,
        shape: Shape::Cuboid {
            center: Vec3::new(2.0, 0.0, 0.0),
            half: Vec3::splat(0.4),
        },
    };
    rewind.add_hitbox(EntityId(1), BODY);
    rewind.add_hitbox(EntityId(1), head);
    rewind.record(EntityId(1), at(0, 0.0, Quat::IDENTITY));
    assert_eq!(shot(&rewind, 0.0, 2.0), Some((1, 2)));

    // Turned a quarter: the head is now along +Y, in the line of the body shot.
    let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    rewind.record(EntityId(1), at(1, 0.0, quarter));
    assert_eq!(shot(&rewind, 1.0, 2.0), None);
    assert_eq!(shot(&rewind, 1.0, 0.0), Some((1, 1)), "the body is nearer");
    let from_above = rewind
        .raycast(1.0, Vec3::new(0.0, 10.0, 0.0), -Vec3::Y, 100.0, None)
        .unwrap();
    assert_eq!(from_above.part, 2);
    assert!((from_above.distance - 7.6).abs() < 1e-4);
    assert!((from_above.point.y - 2.4).abs() < 1e-4);
}

#[test]
fn the_shooter_short_rays_and_absent_entities_are_not_hit() {
    let mut rewind = RewindManager::new(16);
    for id in [1, 2] {
        rewind.add_hitbox(EntityId(id), BODY);
    }
    for tick in 10..14 {
        rewind.record(EntityId(1), at(tick, 0.0, Quat::IDENTITY));
        rewind.record(EntityId(2), at(tick, 0.0, Quat::IDENTITY));
    }
    let origin = Vec3::new(0.0, -10.0, 0.0);
    let hit = |ignore, max| rewind.raycast(12.0, origin, Vec3::Y, max, ignore);
    assert_eq!(hit(None, 100.0).unwrap().entity, EntityId(1), "a tie");
    assert_eq!(hit(Some(EntityId(1)), 100.0).unwrap().entity, EntityId(2));
    assert_eq!(hit(None, 9.0), None, "too far");
    assert_eq!(rewind.raycast(12.0, origin, Vec3::ZERO, 100.0, None), None);

    // Not yet there, and no longer there.
    assert_eq!(shot(&rewind, 3.0, 0.0), None);
    assert_eq!(shot(&rewind, 30.0, 0.0), None);
    // One tick without a record is no absence.
    assert!(shot(&rewind, 14.0, 0.0).is_some());

    rewind.remove(EntityId(1));
    rewind.clear_hitboxes(EntityId(2));
    assert_eq!(shot(&rewind, 12.0, 0.0), None);
}

#[test]
fn a_rewind_beyond_the_history_uses_its_oldest_record() {
    let mut rewind = RewindManager::new(8);
    rewind.add_hitbox(EntityId(1), BODY);
    for tick in 0..100 {
        rewind.record(EntityId(1), at(tick, tick as f32, Quat::IDENTITY));
    }
    assert_eq!(shot(&rewind, 5.0, 92.0), Some((1, 1)));
}

#[test]
fn nonsense_is_refused() {
    let mut rewind = RewindManager::new(8);
    for shape in [
        Shape::Sphere {
            center: Vec3::ZERO,
            radius: -1.0,
        },
        Shape::Sphere {
            center: Vec3::NAN,
            radius: 1.0,
        },
        Shape::Cuboid {
            center: Vec3::ZERO,
            half: Vec3::new(1.0, 0.0, 1.0),
        },
    ] {
        rewind.add_hitbox(EntityId(1), Hitbox { part: 0, shape });
    }
    rewind.record(EntityId(1), at(0, f32::NAN, Quat::IDENTITY));
    rewind.record(EntityId(1), at(0, 0.0, Quat::IDENTITY));
    assert_eq!(shot(&rewind, 0.0, 0.0), None);
    for _ in 0..100 {
        rewind.add_hitbox(EntityId(1), BODY);
    }
    assert!(shot(&rewind, 0.0, 0.0).is_some());
}

#[test]
fn recording_a_tick_twice_does_not_shorten_the_history() {
    let mut rewind = RewindManager::new(8);
    rewind.add_hitbox(EntityId(1), BODY);
    for tick in 0..8 {
        rewind.record(EntityId(1), at(tick, 100.0, Quat::IDENTITY));
        rewind.record(EntityId(1), at(tick, tick as f32, Quat::IDENTITY));
    }
    assert_eq!(shot(&rewind, 1.0, 1.0), Some((1, 1)), "the later record");
}
