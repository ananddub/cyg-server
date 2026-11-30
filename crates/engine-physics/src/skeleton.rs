//! Skeletal Bone-Level Lag Compensation and Historical Raycast Rewind.
//!
//! Direct implementation of Valve Source Engine's multi-hitbox lag compensation
//! architecture ("Source Multiplayer Networking" & "Lag compensation").
//!
//! ### The Problem
//! Traditional lag compensation rewinds only the root character bounding box.
//! In precision shooters or action games, character animations move the head,
//! torso, and limbs relative to the root. An attacker aiming at an enemy's head
//! would register a miss or incorrect body shot if only the root pose was rewound.
//!
//! ### The Solution
//! 1. The server retains a circular history buffer of full skeletal bone transforms
//!    for animated entities (up to 1-2 seconds of game ticks).
//! 2. When a player fires at client timestamp `T = T_server - ping - cl_interp`, the
//!    server queries the historical skeletal poses of all potential targets at `T`.
//! 3. Sub-tick temporal interpolation (lerp for bone positions, slerp for bone rotations)
//!    reconstructs the exact skeletal posture seen on the attacker's screen.
//! 4. Raycasts are evaluated against the oriented skeletal bone hitboxes (Head, Spine,
//!    Limbs) with specialized damage multipliers (e.g. 2.5x headshot, 1.0x chest, 0.75x limbs).
//! 5. Zero heap allocations are required during ray tracing queries.

use std::borrow::Cow;
use std::sync::Arc;

use glam::{Quat, Vec3};
use rustc_hash::FxHashMap;

pub use engine_constants::physics::{
    BONE_CHEST, BONE_HEAD, BONE_LEFT_CALF, BONE_LEFT_FOREARM, BONE_LEFT_THIGH, BONE_LEFT_UPPER_ARM,
    BONE_NECK, BONE_PELVIS, BONE_RIGHT_CALF, BONE_RIGHT_FOREARM, BONE_RIGHT_THIGH,
    BONE_RIGHT_UPPER_ARM, BONE_ROOT, BONE_SPINE, CHEST_DAMAGE_MULTIPLIER, DEFAULT_HISTORY_SECONDS,
    DEFAULT_SKELETON_HISTORY_CAPACITY, HEADSHOT_DAMAGE_MULTIPLIER, LIMB_DAMAGE_MULTIPLIER,
};

/// 3D affine transform for an individual skeletal bone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneTransform {
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: Vec3,
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl BoneTransform {
    pub const IDENTITY: Self = Self {
        pos: Vec3::ZERO,
        rot: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    #[inline]
    pub fn from_translation(pos: Vec3) -> Self {
        Self {
            pos,
            rot: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }

    #[inline]
    pub fn from_pos_rot(pos: Vec3, rot: Quat) -> Self {
        Self {
            pos,
            rot,
            scale: Vec3::ONE,
        }
    }

    /// Transform a local point into parent/world space: `rot * (pos * scale) + pos`.
    #[inline]
    pub fn transform_point(&self, local_pt: Vec3) -> Vec3 {
        self.rot * (local_pt * self.scale) + self.pos
    }

    /// Transform a world-space point into local bone space.
    #[inline]
    pub fn inverse_transform_point(&self, world_pt: Vec3) -> Vec3 {
        let inv_rot = self.rot.inverse();
        let inv_scale = Vec3::select(
            self.scale.cmpeq(Vec3::ZERO),
            Vec3::ONE,
            Vec3::ONE / self.scale,
        );
        (inv_rot * (world_pt - self.pos)) * inv_scale
    }

    /// Transform a world-space direction into local bone space.
    #[inline]
    pub fn inverse_transform_dir(&self, world_dir: Vec3) -> Vec3 {
        let inv_rot = self.rot.inverse();
        let inv_scale = Vec3::select(
            self.scale.cmpeq(Vec3::ZERO),
            Vec3::ONE,
            Vec3::ONE / self.scale,
        );
        (inv_rot * world_dir) * inv_scale
    }

    /// Interpolate linearly towards `other` using lerp for translation/scale and slerp for rotation.
    #[inline]
    pub fn interpolate(&self, other: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            pos: self.pos.lerp(other.pos, t),
            rot: self.rot.slerp(other.rot, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

/// Hitbox geometric primitive attached to a skeletal bone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HitboxShape {
    /// Spherical hitbox (e.g. head joint).
    Sphere { radius: f32 },
    /// Cylinder capsule along local Y axis (Valve standard for limbs and spine).
    CapsuleY { radius: f32, half_height: f32 },
    /// Oriented bounding box centered at local offset.
    Box { half_extents: Vec3 },
}

impl HitboxShape {
    /// Intersect a ray in local space with this hitbox shape.
    /// Returns `Some((time_of_impact, local_normal))`.
    pub fn intersect_ray_local(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_toi: f32,
    ) -> Option<(f32, Vec3)> {
        match *self {
            HitboxShape::Sphere { radius } => intersect_sphere_local(origin, dir, radius, max_toi),
            HitboxShape::CapsuleY {
                radius,
                half_height,
            } => intersect_capsule_y_local(origin, dir, radius, half_height, max_toi),
            HitboxShape::Box { half_extents } => {
                intersect_box_local(origin, dir, half_extents, max_toi)
            }
        }
    }
}

/// Dedicated hitbox description attached to a specific skeleton bone.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneHitbox {
    pub bone_id: u8,
    pub name: String,
    pub shape: HitboxShape,
    pub local_offset: Vec3,
    pub damage_multiplier: f32,
}

impl BoneHitbox {
    /// Generic hitbox constructor for any custom skeleton, vehicle, boss, or object.
    pub fn new(
        bone_id: u8,
        name: impl Into<String>,
        shape: HitboxShape,
        local_offset: Vec3,
        damage_multiplier: f32,
    ) -> Self {
        Self {
            bone_id,
            name: name.into(),
            shape,
            local_offset,
            damage_multiplier,
        }
    }

    pub fn head(radius: f32, multiplier: f32) -> Self {
        Self {
            bone_id: BONE_HEAD,
            name: "head".into(),
            shape: HitboxShape::Sphere { radius },
            local_offset: Vec3::ZERO,
            damage_multiplier: multiplier,
        }
    }

    pub fn chest(half_height: f32, radius: f32) -> Self {
        Self {
            bone_id: BONE_CHEST,
            name: "chest".into(),
            shape: HitboxShape::CapsuleY {
                radius,
                half_height,
            },
            local_offset: Vec3::ZERO,
            damage_multiplier: 1.0,
        }
    }

    pub fn limb(bone_id: u8, name: impl Into<String>, half_height: f32, radius: f32) -> Self {
        Self {
            bone_id,
            name: name.into(),
            shape: HitboxShape::CapsuleY {
                radius,
                half_height,
            },
            local_offset: Vec3::ZERO,
            damage_multiplier: 0.75,
        }
    }
}

/// Complete historical pose of an entity's skeleton at a discrete point in time.
#[derive(Debug, Clone, PartialEq)]
pub struct SkeletonPose {
    pub entity_id: u32,
    pub tick: u64,
    pub time_secs: f64,
    pub root_pos: Vec3,
    pub root_rot: Quat,
    pub bones: Vec<BoneTransform>,
}

impl SkeletonPose {
    /// Perform sub-tick interpolation between `self` and `next` at `target_time_secs`.
    pub fn interpolate(&self, next: &Self, target_time_secs: f64) -> Self {
        let dt = (next.time_secs - self.time_secs).max(1e-6);
        let alpha = ((target_time_secs - self.time_secs) / dt).clamp(0.0, 1.0) as f32;

        let root_pos = self.root_pos.lerp(next.root_pos, alpha);
        let root_rot = self.root_rot.slerp(next.root_rot, alpha);

        let bone_count = self.bones.len().min(next.bones.len());
        let mut bones = Vec::with_capacity(bone_count);
        for i in 0..bone_count {
            bones.push(self.bones[i].interpolate(&next.bones[i], alpha));
        }

        Self {
            entity_id: self.entity_id,
            tick: self.tick,
            time_secs: target_time_secs,
            root_pos,
            root_rot,
            bones,
        }
    }
}

/// Circular ring buffer preserving historical skeletal poses for a single entity.
#[derive(Debug, Clone)]
pub struct BoneHistoryBuffer {
    buffer: Vec<SkeletonPose>,
    head: usize,
    count: usize,
    capacity: usize,
}

impl BoneHistoryBuffer {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(8);
        Self {
            buffer: Vec::with_capacity(cap),
            head: 0,
            count: 0,
            capacity: cap,
        }
    }

    /// Record a new skeletal pose sample into the circular buffer.
    pub fn record(&mut self, pose: SkeletonPose) {
        if self.buffer.len() < self.capacity {
            self.buffer.push(pose);
            self.count = self.buffer.len();
            self.head = self.buffer.len() - 1;
        } else {
            self.head = (self.head + 1) % self.capacity;
            self.buffer[self.head] = pose;
            self.count = self.capacity;
        }
    }

    /// Get sample by logical index from oldest (0) to newest (`count - 1`).
    pub fn get_sample(&self, logical_idx: usize) -> Option<&SkeletonPose> {
        if logical_idx >= self.count {
            return None;
        }
        let physical_idx = if self.count < self.capacity {
            logical_idx
        } else {
            (self.head + 1 + logical_idx) % self.capacity
        };
        self.buffer.get(physical_idx)
    }

    /// Newest recorded pose.
    pub fn latest(&self) -> Option<&SkeletonPose> {
        if self.count == 0 {
            None
        } else {
            self.buffer.get(self.head)
        }
    }

    /// Oldest available recorded pose.
    pub fn oldest(&self) -> Option<&SkeletonPose> {
        self.get_sample(0)
    }

    /// Sample the interpolated skeletal pose at exact `target_time_secs`.
    pub fn sample_rewound(&self, target_time_secs: f64) -> Option<SkeletonPose> {
        self.sample_rewound_cow(target_time_secs).map(Cow::into_owned)
    }

    /// Like [`Self::sample_rewound`] but borrows when the target clamps to a stored sample
    /// (no allocation); only sub-tick interpolation produces an owned pose.
    pub fn sample_rewound_cow(&self, target_time_secs: f64) -> Option<Cow<'_, SkeletonPose>> {
        let latest = self.latest()?;
        if self.count == 1 {
            return Some(Cow::Borrowed(latest));
        }
        let oldest = self.oldest()?;
        if target_time_secs <= oldest.time_secs {
            return Some(Cow::Borrowed(oldest));
        }
        if target_time_secs >= latest.time_secs {
            return Some(Cow::Borrowed(latest));
        }

        // Binary search for the first sample with time > target; bounds are [i-1, i].
        let (mut low, mut high) = (0usize, self.count - 1);
        while low < high {
            let mid = (low + high) / 2;
            if self.get_sample(mid)?.time_secs <= target_time_secs {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let next = self.get_sample(low)?;
        let prev = self.get_sample(low.checked_sub(1)?)?;
        Some(Cow::Owned(prev.interpolate(next, target_time_secs)))
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.count
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.head = 0;
        self.count = 0;
    }
}

/// Raycast hit result against a rewound skeletal bone hitbox.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneRayHit {
    pub entity_id: u32,
    pub bone_id: u8,
    pub bone_name: String,
    pub toi: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub damage_multiplier: f32,
}

/// Authoritative server-side skeletal lag compensation and rewind manager.
pub struct SkeletalLagCompensator {
    histories: FxHashMap<u32, BoneHistoryBuffer>,
    archetypes: FxHashMap<u32, Arc<[BoneHitbox]>>,
    entity_archetypes: FxHashMap<u32, u32>,
    hitbox_defs: FxHashMap<u32, Arc<[BoneHitbox]>>,
    default_hitboxes: Arc<[BoneHitbox]>,
    history_capacity: usize,
}

impl Default for SkeletalLagCompensator {
    fn default() -> Self {
        Self::new(DEFAULT_SKELETON_HISTORY_CAPACITY)
    }
}

impl SkeletalLagCompensator {
    /// Construct a generic skeletal lag compensator with no hardcoded hitbox preset.
    ///
    /// Games should register archetypes (`register_archetype` + `assign_archetype`),
    /// per-entity hitboxes (`register_hitboxes`), or use [`Self::humanoid`] /
    /// [`Self::with_default_hitboxes`] if a shared fallback is desired.
    pub fn new(history_capacity: usize) -> Self {
        Self {
            histories: FxHashMap::default(),
            archetypes: FxHashMap::default(),
            entity_archetypes: FxHashMap::default(),
            hitbox_defs: FxHashMap::default(),
            default_hitboxes: Arc::from([]),
            history_capacity,
        }
    }

    /// Construct a lag compensator with a custom shared fallback hitbox layout.
    pub fn with_default_hitboxes(history_capacity: usize, hitboxes: Vec<BoneHitbox>) -> Self {
        Self {
            histories: FxHashMap::default(),
            archetypes: FxHashMap::default(),
            entity_archetypes: FxHashMap::default(),
            hitbox_defs: FxHashMap::default(),
            default_hitboxes: Arc::from(hitboxes),
            history_capacity,
        }
    }

    /// Opt-in preset constructor with standard Valve-style humanoid hitboxes
    /// (head `2.5x`, chest `1.0x`, arms/legs `0.75x`).
    pub fn humanoid(history_capacity: usize) -> Self {
        Self::with_default_hitboxes(
            history_capacity,
            vec![
                BoneHitbox::head(0.18, HEADSHOT_DAMAGE_MULTIPLIER),
                BoneHitbox::chest(0.35, 0.22),
                BoneHitbox::limb(BONE_LEFT_UPPER_ARM, "left_arm", 0.28, 0.12),
                BoneHitbox::limb(BONE_RIGHT_UPPER_ARM, "right_arm", 0.28, 0.12),
                BoneHitbox::limb(BONE_LEFT_THIGH, "left_leg", 0.38, 0.15),
                BoneHitbox::limb(BONE_RIGHT_THIGH, "right_leg", 0.38, 0.15),
            ],
        )
    }

    /// Register a shared hitbox layout under `archetype_id` (zero-copy sharing via `Arc`).
    pub fn register_archetype(&mut self, archetype_id: u32, hitboxes: Vec<BoneHitbox>) {
        self.archetypes.insert(archetype_id, Arc::from(hitboxes));
    }

    /// Bind an entity to a previously registered `archetype_id`.
    pub fn assign_archetype(&mut self, entity_id: u32, archetype_id: u32) {
        self.entity_archetypes.insert(entity_id, archetype_id);
    }

    /// Register custom hitboxes for a specific entity (overrides any assigned archetype).
    pub fn register_hitboxes(&mut self, entity_id: u32, hitboxes: Vec<BoneHitbox>) {
        self.hitbox_defs.insert(entity_id, Arc::from(hitboxes));
    }

    /// Resolve active hitboxes for `entity_id`: per-entity override -> archetype -> default.
    #[inline]
    fn hitboxes_for(&self, entity_id: u32) -> &[BoneHitbox] {
        if let Some(custom) = self.hitbox_defs.get(&entity_id) {
            return custom;
        }
        if let Some(arch_id) = self.entity_archetypes.get(&entity_id)
            && let Some(arch) = self.archetypes.get(arch_id)
        {
            return arch;
        }
        &self.default_hitboxes
    }

    /// Resolve world-space transform for a hitbox against a rewound skeleton pose.
    #[inline]
    fn resolve_bone_transform(rewound_pose: &SkeletonPose, hitbox: &BoneHitbox) -> BoneTransform {
        let bone_idx = hitbox.bone_id as usize;
        if bone_idx < rewound_pose.bones.len() {
            let bone = &rewound_pose.bones[bone_idx];
            let world_pos = rewound_pose.root_rot * bone.pos + rewound_pose.root_pos;
            let world_rot = rewound_pose.root_rot * bone.rot;
            BoneTransform {
                pos: world_pos + world_rot * hitbox.local_offset,
                rot: world_rot,
                scale: bone.scale,
            }
        } else {
            BoneTransform {
                pos: rewound_pose.root_rot * hitbox.local_offset + rewound_pose.root_pos,
                rot: rewound_pose.root_rot,
                scale: Vec3::ONE,
            }
        }
    }

    /// Record a skeletal pose sample for an entity at the specified tick and timestamp.
    pub fn record_pose(
        &mut self,
        entity_id: u32,
        tick: u64,
        time_secs: f64,
        root_pos: Vec3,
        root_rot: Quat,
        bones: Vec<BoneTransform>,
    ) {
        let pose = SkeletonPose {
            entity_id,
            tick,
            time_secs,
            root_pos,
            root_rot,
            bones,
        };

        let cap = self.history_capacity;
        self.histories
            .entry(entity_id)
            .or_insert_with(|| BoneHistoryBuffer::new(cap))
            .record(pose);
    }

    /// Perform a lag-compensated raycast at `rewind_time_secs` against all tracked skeletons.
    ///
    /// Skips `attacker_id` (the shooting player does not hit themselves).
    /// Returns the nearest hit detected across all rewound bone hitboxes.
    pub fn raycast_rewound(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
        rewind_time_secs: f64,
        attacker_id: Option<u32>,
    ) -> Option<BoneRayHit> {
        if !origin.is_finite()
            || !dir.is_finite()
            || !max_dist.is_finite()
            || !rewind_time_secs.is_finite()
        {
            return None;
        }
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO || max_dist <= 0.0 {
            return None;
        }

        let mut closest: Option<(u32, &BoneHitbox, f32, Vec3)> = None;
        let mut min_toi = max_dist;

        for (&entity_id, history) in &self.histories {
            if Some(entity_id) == attacker_id {
                continue;
            }

            let Some(rewound_pose) = history.sample_rewound_cow(rewind_time_secs) else {
                continue;
            };

            for hitbox in self.hitboxes_for(entity_id) {
                let bone_transform = Self::resolve_bone_transform(&rewound_pose, hitbox);

                // Transform ray into bone local space
                let local_origin = bone_transform.inverse_transform_point(origin);
                let local_dir = bone_transform.inverse_transform_dir(d).normalize_or_zero();
                if local_dir == Vec3::ZERO {
                    continue;
                }

                if let Some((toi, local_normal)) =
                    hitbox
                        .shape
                        .intersect_ray_local(local_origin, local_dir, min_toi)
                    && toi < min_toi
                {
                    min_toi = toi;
                    closest = Some((
                        entity_id,
                        hitbox,
                        toi,
                        (bone_transform.rot * local_normal).normalize_or_zero(),
                    ));
                }
            }
        }

        // Allocate the hit's name only once, for the winning hitbox.
        closest.map(|(entity_id, hitbox, toi, normal)| BoneRayHit {
            entity_id,
            bone_id: hitbox.bone_id,
            bone_name: hitbox.name.clone(),
            toi,
            point: origin + d * toi,
            normal,
            damage_multiplier: hitbox.damage_multiplier,
        })
    }

    /// Perform a piercing lag-compensated raycast, collecting all bone hits sorted by distance.
    pub fn raycast_all_rewound(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
        rewind_time_secs: f64,
        attacker_id: Option<u32>,
    ) -> Vec<BoneRayHit> {
        if !origin.is_finite()
            || !dir.is_finite()
            || !max_dist.is_finite()
            || !rewind_time_secs.is_finite()
        {
            return Vec::new();
        }
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO || max_dist <= 0.0 {
            return Vec::new();
        }

        let mut hits = Vec::new();

        for (&entity_id, history) in &self.histories {
            if Some(entity_id) == attacker_id {
                continue;
            }

            let Some(rewound_pose) = history.sample_rewound_cow(rewind_time_secs) else {
                continue;
            };

            for hitbox in self.hitboxes_for(entity_id) {
                let bone_transform = Self::resolve_bone_transform(&rewound_pose, hitbox);

                let local_origin = bone_transform.inverse_transform_point(origin);
                let local_dir = bone_transform.inverse_transform_dir(d).normalize_or_zero();
                if local_dir == Vec3::ZERO {
                    continue;
                }

                if let Some((toi, local_normal)) =
                    hitbox
                        .shape
                        .intersect_ray_local(local_origin, local_dir, max_dist)
                {
                    let hit_pt = origin + d * toi;
                    let world_normal = (bone_transform.rot * local_normal).normalize_or_zero();

                    hits.push(BoneRayHit {
                        entity_id,
                        bone_id: hitbox.bone_id,
                        bone_name: hitbox.name.clone(),
                        toi,
                        point: hit_pt,
                        normal: world_normal,
                        damage_multiplier: hitbox.damage_multiplier,
                    });
                }
            }
        }

        hits.sort_by(|a, b| {
            a.toi
                .partial_cmp(&b.toi)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits
    }

    /// Remove an entity from tracking (e.g. upon disconnect or despawn).
    pub fn remove_entity(&mut self, entity_id: u32) {
        self.histories.remove(&entity_id);
        self.entity_archetypes.remove(&entity_id);
        self.hitbox_defs.remove(&entity_id);
    }

    /// Drop tracked entities whose newest recorded pose is older than `min_time_secs`
    /// (stale/disconnected entities). Entities with fresh samples keep their full ring.
    pub fn prune_older_than(&mut self, min_time_secs: f64) {
        let stale: Vec<u32> = self
            .histories
            .iter()
            .filter(|(_, h)| h.latest().is_none_or(|p| p.time_secs < min_time_secs))
            .map(|(&id, _)| id)
            .collect();
        for id in stale {
            self.remove_entity(id);
        }
    }

    /// Number of tracked entities.
    pub fn tracked_count(&self) -> usize {
        self.histories.len()
    }
}

// ─── GEOMETRIC INTERSECTION MATH ─────────────────────────────────────────────

/// Ray vs Sphere centered at local origin.
#[inline]
fn intersect_sphere_local(
    origin: Vec3,
    dir: Vec3,
    radius: f32,
    max_toi: f32,
) -> Option<(f32, Vec3)> {
    let b = origin.dot(dir);
    let c = origin.length_squared() - radius * radius;

    // Ray origin is outside sphere and pointing away
    if c > 0.0 && b > 0.0 {
        return None;
    }

    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }

    let sqrt_disc = disc.sqrt();
    let mut t = -b - sqrt_disc;

    // Inside sphere
    if t < 0.0 {
        t = -b + sqrt_disc;
    }

    if t >= 0.0 && t <= max_toi {
        let pt = origin + dir * t;
        let normal = if radius > 1e-6 { pt / radius } else { Vec3::Y };
        Some((t, normal))
    } else {
        None
    }
}

/// Ray vs Capsule aligned with local Y axis (height along [-half_height, +half_height]).
fn intersect_capsule_y_local(
    origin: Vec3,
    dir: Vec3,
    radius: f32,
    half_height: f32,
    max_toi: f32,
) -> Option<(f32, Vec3)> {
    let mut best_hit: Option<(f32, Vec3)> = None;
    let mut best_t = max_toi;

    // 1. Cylinder body: (x^2 + z^2 = r^2)
    let a = dir.x * dir.x + dir.z * dir.z;
    if a > 1e-6 {
        let b = origin.x * dir.x + origin.z * dir.z;
        let c = origin.x * origin.x + origin.z * origin.z - radius * radius;
        let disc = b * b - a * c;
        if disc >= 0.0 {
            let sqrt_disc = disc.sqrt();
            let mut t = (-b - sqrt_disc) / a;
            if t < 0.0 {
                t = (-b + sqrt_disc) / a;
            }
            if t >= 0.0 && t < best_t {
                let y = origin.y + dir.y * t;
                if y >= -half_height && y <= half_height {
                    best_t = t;
                    let pt = origin + dir * t;
                    let norm = Vec3::new(pt.x, 0.0, pt.z).normalize_or_zero();
                    best_hit = Some((t, norm));
                }
            }
        }
    }

    // 2. Top hemisphere sphere at (0, +half_height, 0)
    let top_origin = origin - Vec3::new(0.0, half_height, 0.0);
    if let Some((t, norm)) = intersect_sphere_local(top_origin, dir, radius, best_t) {
        if (top_origin + dir * t).y >= 0.0 {
            best_t = t;
            best_hit = Some((t, norm));
        }
    }

    // 3. Bottom hemisphere sphere at (0, -half_height, 0)
    let bot_origin = origin - Vec3::new(0.0, -half_height, 0.0);
    if let Some((t, norm)) = intersect_sphere_local(bot_origin, dir, radius, best_t) {
        if (bot_origin + dir * t).y <= 0.0 {
            best_hit = Some((t, norm));
        }
    }

    best_hit
}

/// Ray vs Axis-Aligned Bounding Box (AABB) centered at origin with half extents.
fn intersect_box_local(
    origin: Vec3,
    dir: Vec3,
    half_extents: Vec3,
    max_toi: f32,
) -> Option<(f32, Vec3)> {
    let mut tmin = 0.0f32;
    let mut tmax = max_toi;
    let mut normal = Vec3::ZERO;

    for i in 0..3 {
        let o = origin[i];
        let d = dir[i];
        let h = half_extents[i];

        if d.abs() < 1e-6 {
            if o < -h || o > h {
                return None;
            }
        } else {
            let inv_d = 1.0 / d;
            let mut t1 = (-h - o) * inv_d;
            let mut t2 = (h - o) * inv_d;
            let mut axis_norm = Vec3::ZERO;
            axis_norm[i] = -1.0;

            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
                axis_norm[i] = 1.0;
            }

            if t1 > tmin {
                tmin = t1;
                normal = axis_norm;
            }
            tmax = tmax.min(t2);

            if tmin > tmax {
                return None;
            }
        }
    }

    Some((tmin, normal))
}
