//! Authoritative 2D Rapier physics world with `FxHashMap` handle lookups and `glam` API.

use bevy_ecs::prelude::*;
use engine_core::{EntityId, Position2D};
use glam::Vec2;
use rapier2d::prelude as r2d;
use rustc_hash::FxHashMap;
use std::sync::mpsc;

use crate::types::{BodyKind, ColliderShape2D, CollisionPair, RayHit2D};

#[derive(Resource)]
pub struct PhysicsWorld2D {
    pub gravity: r2d::Vector,
    pub integration_parameters: r2d::IntegrationParameters,
    pub physics_pipeline: r2d::PhysicsPipeline,
    pub island_manager: r2d::IslandManager,
    pub broad_phase: r2d::BroadPhaseBvh,
    pub narrow_phase: r2d::NarrowPhase,
    pub rigid_body_set: r2d::RigidBodySet,
    pub collider_set: r2d::ColliderSet,
    pub impulse_joint_set: r2d::ImpulseJointSet,
    pub multibody_joint_set: r2d::MultibodyJointSet,
    pub soft_body_set: r2d::SoftBodySet,
    pub ccd_solver: r2d::CCDSolver,

    entity_bodies: FxHashMap<u32, r2d::RigidBodyHandle>,
    collider_entities: FxHashMap<r2d::ColliderHandle, u32>,

    pub collisions: Vec<CollisionPair>,
}

impl Default for PhysicsWorld2D {
    fn default() -> Self {
        Self::new(Vec2::new(0.0, -9.81), 1.0 / 60.0)
    }
}

impl PhysicsWorld2D {
    pub fn new(gravity: Vec2, dt: f32) -> Self {
        let mut integration_parameters = r2d::IntegrationParameters::default();
        integration_parameters.dt = dt.max(1e-4);

        Self {
            gravity: r2d::Vector::new(gravity.x, gravity.y),
            integration_parameters,
            physics_pipeline: r2d::PhysicsPipeline::new(),
            island_manager: r2d::IslandManager::new(),
            broad_phase: r2d::BroadPhaseBvh::new(),
            narrow_phase: r2d::NarrowPhase::new(),
            rigid_body_set: r2d::RigidBodySet::new(),
            collider_set: r2d::ColliderSet::new(),
            impulse_joint_set: r2d::ImpulseJointSet::new(),
            multibody_joint_set: r2d::MultibodyJointSet::new(),
            soft_body_set: r2d::SoftBodySet::new(),
            ccd_solver: r2d::CCDSolver::new(),
            entity_bodies: FxHashMap::default(),
            collider_entities: FxHashMap::default(),
            collisions: Vec::new(),
        }
    }

    pub fn spawn_body(
        &mut self,
        entity_id: u32,
        kind: BodyKind,
        pos: Vec2,
        shape: ColliderShape2D,
        is_sensor: bool,
    ) -> r2d::RigidBodyHandle {
        self.remove_entity(entity_id);

        let rb_builder = match kind {
            BodyKind::Dynamic => r2d::RigidBodyBuilder::dynamic(),
            BodyKind::Fixed => r2d::RigidBodyBuilder::fixed(),
            BodyKind::KinematicVelocity => r2d::RigidBodyBuilder::kinematic_velocity_based(),
            BodyKind::KinematicPosition => r2d::RigidBodyBuilder::kinematic_position_based(),
        }
        .translation(r2d::Vector::new(pos.x, pos.y));

        let rb_handle = self.rigid_body_set.insert(rb_builder.build());

        let col_builder = match shape {
            ColliderShape2D::Ball { radius } => r2d::ColliderBuilder::ball(radius),
            ColliderShape2D::Cuboid { hx, hy } => r2d::ColliderBuilder::cuboid(hx, hy),
            ColliderShape2D::CapsuleY { half_height, radius } => {
                r2d::ColliderBuilder::capsule_y(half_height, radius)
            }
        }
        .sensor(is_sensor)
        .active_events(r2d::ActiveEvents::COLLISION_EVENTS);

        let col_handle =
            self.collider_set
                .insert_with_parent(col_builder.build(), rb_handle, &mut self.rigid_body_set);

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

    pub fn set_velocity(&mut self, entity_id: u32, vel: Vec2) {
        if let Some(&h) = self.entity_bodies.get(&entity_id)
            && let Some(body) = self.rigid_body_set.get_mut(h)
        {
            body.set_linvel(r2d::Vector::new(vel.x, vel.y), true);
        }
    }

    pub fn position(&self, entity_id: u32) -> Option<Vec2> {
        let h = self.entity_bodies.get(&entity_id)?;
        let t = self.rigid_body_set.get(*h)?.translation();
        Some(Vec2::new(t.x, t.y))
    }

    pub fn velocity(&self, entity_id: u32) -> Option<Vec2> {
        let h = self.entity_bodies.get(&entity_id)?;
        let v = self.rigid_body_set.get(*h)?.linvel();
        Some(Vec2::new(v.x, v.y))
    }

    pub fn step(&mut self) {
        let physics_hooks = ();
        let (event_tx, event_rx) = mpsc::channel();
        let collector =
            r2d::ChannelEventCollector::new(event_tx, mpsc::channel().0, mpsc::channel().0);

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

        self.collisions.clear();
        while let Ok(ev) = event_rx.try_recv() {
            match ev {
                r2d::CollisionEvent::Started(c1, c2, _) => {
                    if let (Some(&a), Some(&b)) =
                        (self.collider_entities.get(&c1), self.collider_entities.get(&c2))
                    {
                        self.collisions.push(CollisionPair {
                            entity_a: a,
                            entity_b: b,
                            started: true,
                        });
                    }
                }
                r2d::CollisionEvent::Stopped(c1, c2, _) => {
                    if let (Some(&a), Some(&b)) =
                        (self.collider_entities.get(&c1), self.collider_entities.get(&c2))
                    {
                        self.collisions.push(CollisionPair {
                            entity_a: a,
                            entity_b: b,
                            started: false,
                        });
                    }
                }
            }
        }
    }

    /// Fixed-timestep accumulator: steps physics `dt` chunks and returns number of sub-steps run.
    pub fn step_fixed(&mut self, accumulator: &mut f32, elapsed_secs: f32) -> u32 {
        let dt = self.integration_parameters.dt;
        *accumulator += elapsed_secs.max(0.0);
        let mut steps = 0;
        while *accumulator >= dt && steps < 8 {
            self.step();
            *accumulator -= dt;
            steps += 1;
        }
        steps
    }

    pub fn raycast(&self, origin: Vec2, dir: Vec2, max_toi: f32, solid: bool) -> Option<RayHit2D> {
        let d = dir.normalize_or_zero();
        if d == Vec2::ZERO {
            return None;
        }
        let ray = r2d::Ray::new(r2d::Vector::new(origin.x, origin.y), r2d::Vector::new(d.x, d.y));
        let query_pipeline = self.broad_phase.as_query_pipeline(
            self.narrow_phase.query_dispatcher(),
            &self.rigid_body_set,
            &self.collider_set,
            r2d::QueryFilter::default(),
        );
        let (col_handle, intersection) = query_pipeline.cast_ray_and_get_normal(&ray, max_toi, solid)?;
        let pt = ray.point_at(intersection.time_of_impact);
        Some(RayHit2D {
            entity_id: self.collider_entities.get(&col_handle).copied(),
            toi: intersection.time_of_impact,
            point: Vec2::new(pt.x, pt.y),
            normal: Vec2::new(intersection.normal.x, intersection.normal.y),
        })
    }

    pub fn sync_to_ecs(&self, query: &mut Query<(&EntityId, &mut Position2D)>) {
        for (eid, mut pos) in query.iter_mut() {
            if let Some(p) = self.position(eid.0) {
                pos.0 = p;
            }
        }
    }

    /// Snapshot all tracked 2D rigid-body poses & velocities into a reusable buffer (0 allocations).
    pub fn snapshot_bodies_into(&self, out: &mut Vec<BodySnapshot2D>) {
        out.clear();
        out.extend(self.entity_bodies.iter().filter_map(|(&entity, &handle)| {
            let body = self.rigid_body_set.get(handle)?;
            let t = body.translation();
            let v = body.linvel();
            Some(BodySnapshot2D {
                entity,
                pos: [t.x, t.y],
                rot: body.rotation().angle(),
                linvel: [v.x, v.y],
                angvel: body.angvel(),
            })
        }));
    }

    /// Snapshot all tracked 2D rigid-body poses & velocities for rollback/reconciliation.
    pub fn snapshot_bodies(&self) -> Vec<BodySnapshot2D> {
        let mut out = Vec::with_capacity(self.entity_bodies.len());
        self.snapshot_bodies_into(&mut out);
        out
    }

    /// Restore 2D rigid-body poses & velocities from a snapshot and wake affected bodies.
    pub fn restore_bodies(&mut self, snapshot: &[BodySnapshot2D]) {
        for s in snapshot {
            if let Some(&handle) = self.entity_bodies.get(&s.entity)
                && let Some(body) = self.rigid_body_set.get_mut(handle)
            {
                body.set_translation(r2d::Vector::new(s.pos[0], s.pos[1]), true);
                body.set_rotation(r2d::Rotation::new(s.rot), true);
                body.set_linvel(r2d::Vector::new(s.linvel[0], s.linvel[1]), true);
                body.set_angvel(s.angvel, true);
            }
        }
    }
}

/// Lightweight zero-copy snapshot of a 2D rigid body for `SimReconciler` rollback.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BodySnapshot2D {
    pub entity: u32,
    pub pos: [f32; 2],
    pub rot: f32,
    pub linvel: [f32; 2],
    pub angvel: f32,
}
