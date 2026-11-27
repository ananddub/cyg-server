//! Skeletal bone definitions, hitbox damage multipliers, and physics constants.

/// Default physics fixed simulation timestep (60 Hz = ~16.666 ms).
pub const DEFAULT_FIXED_TIMESTEP_SECS: f32 = 1.0 / 60.0;

/// Authoritative 128-tick rate timestep (~7.8125 ms).
pub const COMPETITIVE_TIMESTEP_SECS: f32 = 1.0 / 128.0;

/// Standard earth gravity vector component in m/s^2.
pub const DEFAULT_GRAVITY_Y: f32 = -9.81;

/// Maximum duration of skeletal history preserved per entity in seconds.
pub const DEFAULT_HISTORY_SECONDS: f64 = 1.5;

/// Default capacity for the per-entity skeletal pose ring buffer (128 ticks ~ 2.1 seconds at 60Hz).
pub const DEFAULT_SKELETON_HISTORY_CAPACITY: usize = 128;

pub use crate::core::{MAX_HITBOXES, MAX_REWIND_ENTITIES, MAX_WALLS};

// ─── Valve Standard Bone IDs ─────────────────────────────────────────────────

pub const BONE_ROOT: u8 = 0;
pub const BONE_PELVIS: u8 = 1;
pub const BONE_SPINE: u8 = 2;
pub const BONE_CHEST: u8 = 3;
pub const BONE_NECK: u8 = 4;
pub const BONE_HEAD: u8 = 5;
pub const BONE_LEFT_UPPER_ARM: u8 = 6;
pub const BONE_LEFT_FOREARM: u8 = 7;
pub const BONE_RIGHT_UPPER_ARM: u8 = 8;
pub const BONE_RIGHT_FOREARM: u8 = 9;
pub const BONE_LEFT_THIGH: u8 = 10;
pub const BONE_LEFT_CALF: u8 = 11;
pub const BONE_RIGHT_THIGH: u8 = 12;
pub const BONE_RIGHT_CALF: u8 = 13;

// ─── Valve Standard Damage Multipliers ───────────────────────────────────────

/// Valve headshot damage multiplier (2.5x critical hit).
pub const HEADSHOT_DAMAGE_MULTIPLIER: f32 = 2.5;

/// Chest and torso base damage multiplier (1.0x).
pub const CHEST_DAMAGE_MULTIPLIER: f32 = 1.0;

/// Limb (arms & legs) reduced damage multiplier (0.75x).
pub const LIMB_DAMAGE_MULTIPLIER: f32 = 0.75;
