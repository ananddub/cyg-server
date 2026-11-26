//! JSON-driven 2D & 3D level/map collider loader for Rapier worlds.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{BodyKind, ColliderShape2D, ColliderShape3D};
use crate::world2d::PhysicsWorld2D;
use crate::world3d::PhysicsWorld3D;

#[derive(Debug, Error)]
pub enum PhysicsError {
    #[error("failed to parse physics map JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapBody2D {
    pub id: u32,
    #[serde(default = "default_fixed")]
    pub kind: BodyKind,
    pub pos: [f32; 2],
    pub shape: ColliderShape2D,
    #[serde(default)]
    pub sensor: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileGrid2D {
    pub tile_size: f32,
    pub width: usize,
    pub height: usize,
    /// Row-major `width * height` cells: `0` = empty, non-zero = solid wall collider.
    pub solid: Vec<u8>,
    #[serde(default = "default_tile_id_offset")]
    pub id_offset: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapLevel2D {
    #[serde(default = "default_gravity_2d")]
    pub gravity: [f32; 2],
    #[serde(default)]
    pub bodies: Vec<MapBody2D>,
    #[serde(default)]
    pub grid: Option<TileGrid2D>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapBody3D {
    pub id: u32,
    #[serde(default = "default_fixed")]
    pub kind: BodyKind,
    pub pos: [f32; 3],
    pub shape: ColliderShape3D,
    #[serde(default)]
    pub sensor: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapLevel3D {
    #[serde(default = "default_gravity_3d")]
    pub gravity: [f32; 3],
    #[serde(default)]
    pub bodies: Vec<MapBody3D>,
}

fn default_fixed() -> BodyKind {
    BodyKind::Fixed
}

fn default_tile_id_offset() -> u32 {
    100_000
}

fn default_gravity_2d() -> [f32; 2] {
    [0.0, -9.81]
}

fn default_gravity_3d() -> [f32; 3] {
    [0.0, -9.81, 0.0]
}

impl PhysicsWorld2D {
    /// Build a [`PhysicsWorld2D`] directly from a JSON map string.
    pub fn from_json(json: &str, dt: f32) -> Result<Self, PhysicsError> {
        let level: MapLevel2D = serde_json::from_str(json)?;
        let mut world = Self::new(Vec2::from_array(level.gravity), dt);
        world.spawn_level(&level);
        Ok(world)
    }

    /// Parse and spawn all bodies + tile grid colliders from a JSON map string.
    pub fn load_map_json(&mut self, json: &str) -> Result<(), PhysicsError> {
        let level: MapLevel2D = serde_json::from_str(json)?;
        self.spawn_level(&level);
        Ok(())
    }

    pub fn spawn_level(&mut self, level: &MapLevel2D) {
        for b in &level.bodies {
            self.spawn_body(b.id, b.kind, Vec2::from_array(b.pos), b.shape, b.sensor);
        }
        if let Some(grid) = &level.grid {
            let half = grid.tile_size.max(0.1) * 0.5;
            for (idx, &cell) in grid.solid.iter().enumerate() {
                if cell == 0 || grid.width == 0 {
                    continue;
                }
                let x = (idx % grid.width) as f32 * grid.tile_size + half;
                let y = (idx / grid.width) as f32 * grid.tile_size + half;
                self.spawn_body(
                    grid.id_offset.saturating_add(idx as u32),
                    BodyKind::Fixed,
                    Vec2::new(x, y),
                    ColliderShape2D::Cuboid { hx: half, hy: half },
                    false,
                );
            }
        }
    }
}

impl PhysicsWorld3D {
    /// Build a [`PhysicsWorld3D`] directly from a JSON map string.
    pub fn from_json(json: &str, dt: f32) -> Result<Self, PhysicsError> {
        let level: MapLevel3D = serde_json::from_str(json)?;
        let mut world = Self::new(Vec3::from_array(level.gravity), dt);
        world.spawn_level(&level);
        Ok(world)
    }

    /// Parse and spawn all bodies from a JSON map string.
    pub fn load_map_json(&mut self, json: &str) -> Result<(), PhysicsError> {
        let level: MapLevel3D = serde_json::from_str(json)?;
        self.spawn_level(&level);
        Ok(())
    }

    pub fn spawn_level(&mut self, level: &MapLevel3D) {
        for b in &level.bodies {
            self.spawn_body(b.id, b.kind, Vec3::from_array(b.pos), b.shape, b.sensor);
        }
    }
}
