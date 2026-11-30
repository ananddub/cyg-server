//! Authoritative 3D Rapier physics world with `FxHashMap` handle lookups and `glam` API.

use bevy_ecs::prelude::*;
use engine_core::{EntityId, Position3D};
use glam::Vec3;
use rapier3d::prelude as r3d;
use rustc_hash::FxHashMap;
use std::sync::Mutex;

use crate::types::{BodyKind, ColliderShape3D, CollisionPair, RayHit3D};

/// Allocation-free collision event sink writing straight into the world's reusable buffer.
struct CollisionCollector<'a> {
    entities: &'a FxHashMap<r3d::ColliderHandle, u32>,
    out: Mutex<&'a mut Vec<CollisionPair>>,
}

impl r3d::EventHandler for CollisionCollector<'_> {
    fn handle_collision_event(
        &self,
        _bodies: &r3d::RigidBodySet,
        _colliders: &r3d::ColliderSet,
        event: r3d::CollisionEvent,
        _contact_pair: Option<&r3d::ContactPair>,
    ) {
        let (c1, c2, started) = match event {
            r3d::CollisionEvent::Started(c1, c2, _) => (c1, c2, true),
            r3d::CollisionEvent::Stopped(c1, c2, _) => (c1, c2, false),
        };
        if let (Some(&a), Some(&b)) = (self.entities.get(&c1), self.entities.get(&c2)) {
            self.out
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(CollisionPair { entity_a: a, entity_b: b, started });
        }
    }

    fn handle_contact_force_event(
        &self,
        _dt: r3d::Real,
        _bodies: &r3d::RigidBodySet,
        _colliders: &r3d::ColliderSet,
        _contact_pair: &r3d::ContactPair,
        _total_force_magnitude: r3d::Real,
    ) {
    }

    fn handle_soft_body_tear_event(
        &self,
        _soft_bodies: &r3d::SoftBodySet,
        _event: &r3d::SoftBodyTearEvent,
    ) {
    }
}

const MAX_SUBSTEPS: u32 = 8;

#[derive(Resource)]
pub struct PhysicsWorld3D {
    pub gravity: r3d::Vector,
    pub integration_parameters: r3d::IntegrationParameters,
    pub physics_pipeline: r3d::PhysicsPipeline,
    pub island_manager: r3d::IslandManager,
    pub broad_phase: r3d::BroadPhaseBvh,
    pub narrow_phase: r3d::NarrowPhase,
    pub rigid_body_set: r3d::RigidBodySet,
    pub collider_set: r3d::ColliderSet,
    pub impulse_joint_set: r3d::ImpulseJointSet,
    pub multibody_joint_set: r3d::MultibodyJointSet,
    pub soft_body_set: r3d::SoftBodySet,
    pub ccd_solver: r3d::CCDSolver,

    entity_bodies: FxHashMap<u32, r3d::RigidBodyHandle>,
    collider_entities: FxHashMap<r3d::ColliderHandle, u32>,

    pub collisions: Vec<CollisionPair>,
}

impl Default for PhysicsWorld3D {
    fn default() -> Self {
        Self::new(Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0)
    }
}

impl PhysicsWorld3D {
    pub fn new(gravity: Vec3, dt: f32) -> Self {
        let mut integration_parameters = r3d::IntegrationParameters::default();
        integration_parameters.dt = dt.max(1e-4);

        Self {
            gravity: r3d::Vector::new(gravity.x, gravity.y, gravity.z),
            integration_parameters,
            physics_pipeline: r3d::PhysicsPipeline::new(),
            island_manager: r3d::IslandManager::new(),
            broad_phase: r3d::BroadPhaseBvh::new(),
            narrow_phase: r3d::NarrowPhase::new(),
            rigid_body_set: r3d::RigidBodySet::new(),
            collider_set: r3d::ColliderSet::new(),
            impulse_joint_set: r3d::ImpulseJointSet::new(),
            multibody_joint_set: r3d::MultibodyJointSet::new(),
            soft_body_set: r3d::SoftBodySet::new(),
            ccd_solver: r3d::CCDSolver::new(),
            entity_bodies: FxHashMap::default(),
            collider_entities: FxHashMap::default(),
            collisions: Vec::new(),
        }
    }

    pub fn spawn_body(
        &mut self,
        entity_id: u32,
        kind: BodyKind,
        pos: Vec3,
        shape: ColliderShape3D,
        is_sensor: bool,
    ) -> r3d::RigidBodyHandle {
        self.remove_entity(entity_id);

        let rb_builder = match kind {
            BodyKind::Dynamic => r3d::RigidBodyBuilder::dynamic(),
            BodyKind::Fixed => r3d::RigidBodyBuilder::fixed(),
            BodyKind::KinematicVelocity => r3d::RigidBodyBuilder::kinematic_velocity_based(),
            BodyKind::KinematicPosition => r3d::RigidBodyBuilder::kinematic_position_based(),
        }
        .translation(r3d::Vector::new(pos.x, pos.y, pos.z));

        let rb_handle = self.rigid_body_set.insert(rb_builder.build());

        let col_builder = match shape {
            ColliderShape3D::Ball { radius } => r3d::ColliderBuilder::ball(radius),
            ColliderShape3D::Cuboid { hx, hy, hz } => r3d::ColliderBuilder::cuboid(hx, hy, hz),
            ColliderShape3D::CapsuleY {
                half_height,
                radius,
            } => r3d::ColliderBuilder::capsule_y(half_height, radius),
        }
        .sensor(is_sensor)
        .active_events(r3d::ActiveEvents::COLLISION_EVENTS);

        let col_handle = self.collider_set.insert_with_parent(
            col_builder.build(),
            rb_handle,
            &mut self.rigid_body_set,
        );

        self.entity_bodies.insert(entity_id, rb_handle);
        self.collider_entities.insert(col_handle, entity_id);
        rb_handle
    }

    pub fn remove_entity(&mut self, entity_id: u32) -> bool {
        let Some(rb_handle) = self.entity_bodies.remove(&entity_id) else {
            return false;
        };
        if let Some(rb) = self.rigid_body_set.get(rb_handle) {
            for &col in rb.colliders() {
                self.collider_entities.remove(&col);
            }
        }
        self.rigid_body_set.remove(
            rb_handle,
            &mut self.island_manager,
            &mut self.collider_set,
            &mut self.impulse_joint_set,
            &mut self.multibody_joint_set,
            &mut self.soft_body_set,
            true,
        );
        true
    }

    pub fn set_velocity(&mut self, entity_id: u32, vel: Vec3) {
        if let Some(&h) = self.entity_bodies.get(&entity_id)
            && let Some(body) = self.rigid_body_set.get_mut(h)
        {
            body.set_linvel(r3d::Vector::new(vel.x, vel.y, vel.z), true);
        }
    }

    pub fn position(&self, entity_id: u32) -> Option<Vec3> {
        let h = self.entity_bodies.get(&entity_id)?;
        let t = self.rigid_body_set.get(*h)?.translation();
        Some(Vec3::new(t.x, t.y, t.z))
    }

    pub fn velocity(&self, entity_id: u32) -> Option<Vec3> {
        let h = self.entity_bodies.get(&entity_id)?;
        let v = self.rigid_body_set.get(*h)?.linvel();
        Some(Vec3::new(v.x, v.y, v.z))
    }

    pub fn step(&mut self) {
        let physics_hooks = ();
        self.collisions.clear();
        let collector = CollisionCollector {
            entities: &self.collider_entities,
            out: Mutex::new(&mut self.collisions),
        };

        self.physics_pipeline.step(
            self.gravity,
            &self.integration_parameters,
            &mut self.island_manager,
            &mut self.broad_phase,
            &mut self.narrow_phase,
            &mut self.rigid_body_set,
            &mut self.collider_set,
            &mut self.impulse_joint_set,
            &mut self.multibody_joint_set,
            &mut self.soft_body_set,
            &mut self.ccd_solver,
            &physics_hooks,
            &collector,
        );
    }

    /// Fixed-timestep accumulator: steps physics `dt` chunks and returns number of sub-steps run.
    pub fn step_fixed(&mut self, accumulator: &mut f32, elapsed_secs: f32) -> u32 {
        let dt = self.integration_parameters.dt;
        if elapsed_secs.is_finite() {
            *accumulator += elapsed_secs.max(0.0);
        }
        if !accumulator.is_finite() {
            *accumulator = 0.0;
        }
        let mut steps = 0;
        while *accumulator >= dt && steps < MAX_SUBSTEPS {
            self.step();
            *accumulator -= dt;
            steps += 1;
        }
        // Drop backlog beyond the sub-step cap so a stall cannot cause a spiral of death.
        if *accumulator >= dt {
            *accumulator = 0.0;
        }
        steps
    }

    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_toi: f32, solid: bool) -> Option<RayHit3D> {
        if !origin.is_finite() || !dir.is_finite() || !(max_toi > 0.0) {
            return None;
        }
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO {
            return None;
        }
        let ray = r3d::Ray::new(
            r3d::Vector::new(origin.x, origin.y, origin.z),
            r3d::Vector::new(d.x, d.y, d.z),
        );
        let query_pipeline = self.broad_phase.as_query_pipeline(
            self.narrow_phase.query_dispatcher(),
            &self.rigid_body_set,
            &self.collider_set,
            r3d::QueryFilter::default(),
        );
        let (col_handle, intersection) =
            query_pipeline.cast_ray_and_get_normal(&ray, max_toi, solid)?;
        let pt = ray.point_at(intersection.time_of_impact);
        Some(RayHit3D {
            entity_id: self.collider_entities.get(&col_handle).copied(),
            toi: intersection.time_of_impact,
            point: Vec3::new(pt.x, pt.y, pt.z),
            normal: Vec3::new(
                intersection.normal.x,
                intersection.normal.y,
                intersection.normal.z,
            ),
        })
    }

    pub fn sync_to_ecs(&self, query: &mut Query<(&EntityId, &mut Position3D)>) {
        for (eid, mut pos) in query.iter_mut() {
            if let Some(p) = self.position(eid.0) {
                pos.0 = p;
            }
        }
    }

    /// Snapshot all tracked 3D rigid-body poses & velocities into a reusable buffer (0 allocations).
    pub fn snapshot_bodies_into(&self, out: &mut Vec<BodySnapshot3D>) {
        out.clear();
        out.extend(self.entity_bodies.iter().filter_map(|(&entity, &handle)| {
            let body = self.rigid_body_set.get(handle)?;
            let t = body.translation();
            let r = body.rotation();
            let v = body.linvel();
            let av = body.angvel();
            Some(BodySnapshot3D {
                entity,
                pos: [t.x, t.y, t.z],
                rot: [r.x, r.y, r.z, r.w],
                linvel: [v.x, v.y, v.z],
                angvel: [av.x, av.y, av.z],
            })
        }));
    }

    /// Snapshot all tracked 3D rigid-body poses & velocities for rollback/reconciliation.
    pub fn snapshot_bodies(&self) -> Vec<BodySnapshot3D> {
        let mut out = Vec::with_capacity(self.entity_bodies.len());
        self.snapshot_bodies_into(&mut out);
        out
    }

    /// Restore 3D rigid-body poses & velocities from a snapshot and wake affected bodies.
    pub fn restore_bodies(&mut self, snapshot: &[BodySnapshot3D]) {
        for s in snapshot {
            if let Some(&handle) = self.entity_bodies.get(&s.entity)
                && let Some(body) = self.rigid_body_set.get_mut(handle)
            {
                body.set_translation(r3d::Vector::new(s.pos[0], s.pos[1], s.pos[2]), true);
                let q = r3d::Rotation::from_xyzw(s.rot[0], s.rot[1], s.rot[2], s.rot[3]);
                body.set_rotation(q, true);
                body.set_linvel(r3d::Vector::new(s.linvel[0], s.linvel[1], s.linvel[2]), true);
                body.set_angvel(
                    r3d::Vector::new(s.angvel[0], s.angvel[1], s.angvel[2]),
                    true,
                );
            }
        }
    }
}

/// Lightweight zero-copy snapshot of a 3D rigid body for `SimReconciler` rollback.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BodySnapshot3D {
    pub entity: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub linvel: [f32; 3],
    pub angvel: [f32; 3],
}
