//! Hit shapes fixed to an entity or standing in the world, where a ray or a moving
//! ball meets them, and how near they are to a point. Shapes are given in their
//! owner's own space; rays and points are brought into that space.

use glam::Vec3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Sphere { center: Vec3, radius: f32 },
    /// Aligned with the entity's axes, so it turns with the entity.
    Cuboid { center: Vec3, half: Vec3 },
    /// Everything within `radius` of the segment from `a` to `b`.
    Capsule { a: Vec3, b: Vec3, radius: f32 },
}

/// A shape with the room's name for it, for instance the head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hitbox {
    pub part: i32,
    pub shape: Shape,
}

impl Shape {
    /// Whether the numbers describe a shape.
    pub fn is_valid(&self) -> bool {
        match *self {
            Self::Sphere { center, radius } => center.is_finite() && positive(radius),
            Self::Cuboid { center, half } => {
                center.is_finite() && half.is_finite() && half.min_element() > 0.0
            }
            Self::Capsule { a, b, radius } => a.is_finite() && b.is_finite() && positive(radius),
        }
    }

    /// The radius of a ball around the entity's origin that holds the shape.
    pub fn reach(&self) -> f32 {
        match *self {
            Self::Sphere { center, radius } => center.length() + radius,
            Self::Cuboid { center, half } => center.length() + half.length(),
            Self::Capsule { a, b, radius } => a.length().max(b.length()) + radius,
        }
    }

    /// How far along the ray the shape begins: `0` if it starts inside. The
    /// direction must have length one.
    pub fn ray(&self, origin: Vec3, direction: Vec3) -> Option<f32> {
        self.sweep(origin, direction, 0.0)
    }

    /// [`Self::ray`] for a ball of radius `ball` travelling along it: how far its
    /// centre gets before it touches the shape.
    pub fn sweep(&self, origin: Vec3, direction: Vec3, ball: f32) -> Option<f32> {
        match *self {
            Self::Sphere { center, radius } => {
                ray_sphere(origin - center, direction, radius + ball)
            }
            Self::Cuboid { center, half } if ball > 0.0 => {
                ray_rounded_cuboid(origin - center, direction, half, ball)
            }
            Self::Cuboid { center, half } => ray_cuboid(origin - center, direction, half),
            Self::Capsule { a, b, radius } => {
                ray_capsule(origin, direction, a, b, radius + ball)
            }
        }
    }

    /// The point of the shape nearest to `point`: `point` itself if it is inside.
    pub fn nearest(&self, point: Vec3) -> Vec3 {
        // Towards `point` from a centre, no further than the surface.
        let within = |center: Vec3, radius: f32| {
            center + (point - center).clamp_length_max(radius)
        };
        match *self {
            Self::Sphere { center, radius } => within(center, radius),
            Self::Cuboid { center, half } => point.clamp(center - half, center + half),
            Self::Capsule { a, b, radius } => {
                let axis = b - a;
                let along = (point - a).dot(axis) / axis.length_squared().max(1e-12);
                within(a + axis * along.clamp(0.0, 1.0), radius)
            }
        }
    }
}

fn positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

/// A sphere at the origin.
pub(crate) fn ray_sphere(origin: Vec3, direction: Vec3, radius: f32) -> Option<f32> {
    let along = origin.dot(direction);
    // Squared distance from the centre to the line, which stays accurate far away.
    let miss = (origin - direction * along).length_squared();
    let half = radius * radius - miss;
    if half < 0.0 {
        return None;
    }
    let half = half.sqrt();
    if -along + half < 0.0 {
        return None;
    }
    Some((-along - half).max(0.0))
}

/// A box at the origin, by the slab method.
fn ray_cuboid(origin: Vec3, direction: Vec3, half: Vec3) -> Option<f32> {
    let mut enter = 0.0f32;
    let mut leave = f32::INFINITY;
    for axis in 0..3 {
        let (o, d, h) = (origin[axis], direction[axis], half[axis]);
        if d.abs() < 1e-9 {
            if o.abs() > h {
                return None;
            }
            continue;
        }
        let (near, far) = ((-h - o) / d, (h - o) / d);
        enter = enter.max(near.min(far));
        leave = leave.min(near.max(far));
    }
    (enter <= leave).then_some(enter)
}

/// A box at the origin grown by `ball` on all sides with rounded edges: three
/// boxes, each grown along one axis, and a capsule along each of the twelve edges.
fn ray_rounded_cuboid(origin: Vec3, direction: Vec3, half: Vec3, ball: f32) -> Option<f32> {
    let slabs = [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .filter_map(|axis| ray_cuboid(origin, direction, half + axis * ball));
    let edges = (0..3).flat_map(|axis| {
        [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
            .into_iter()
            .filter_map(move |(first, second)| {
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut from = Vec3::ZERO;
                from[u] = half[u] * first;
                from[v] = half[v] * second;
                let mut to = from;
                from[axis] = -half[axis];
                to[axis] = half[axis];
                ray_capsule(origin, direction, from, to, ball)
            })
    });
    slabs.chain(edges).reduce(f32::min)
}

fn ray_capsule(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, radius: f32) -> Option<f32> {
    let axis = b - a;
    let length = axis.length();
    if length < 1e-6 {
        return ray_sphere(origin - a, direction, radius);
    }
    let axis = axis / length;
    let from_a = origin - a;
    // Inside already.
    let nearest = a + axis * from_a.dot(axis).clamp(0.0, length);
    if origin.distance_squared(nearest) <= radius * radius {
        return Some(0.0);
    }
    // The ends are balls; the side is where the parts across the axis meet.
    let ends = [a, b]
        .into_iter()
        .filter_map(|end| ray_sphere(origin - end, direction, radius));
    let across_origin = from_a - axis * from_a.dot(axis);
    let across = direction - axis * direction.dot(axis);
    let speed = across.length();
    let side = (speed > 1e-6)
        .then(|| ray_sphere(across_origin, across / speed, radius))
        .flatten()
        .map(|t| t / speed)
        .filter(|&t| {
            let height = (from_a + direction * t).dot(axis);
            (0.0..=length).contains(&height)
        });
    ends.chain(side).reduce(f32::min)
}
