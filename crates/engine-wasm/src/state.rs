//! Per-room WASM host state (`HostState`) and `StoreLimits` memory guard.

use std::collections::BTreeMap;

use engine_config::FeaturesConfig;
use engine_core::{RewindManager, RoomRng};
use engine_nav::NavGrid2D;
use engine_physics::{PhysicsWorld2D, PhysicsWorld3D};
use engine_spatial::{SpatialIndex2D, SpatialIndex3D};
use glam::{Vec2, Vec3};
use rustc_hash::FxHashMap;
use wasmtime::{StoreLimits, StoreLimitsBuilder};

#[derive(Debug, Clone, PartialEq)]
pub enum EntityVal {
    I32(i32),
    F32(f32),
    Bool(bool),
    Str(String),
}

#[derive(Debug, Clone)]
pub struct TrackedField {
    pub reliable: bool,
    pub current: EntityVal,
    pub prev: Option<EntityVal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundDelta {
    pub target_player: Option<i32>,
    pub reliable: bool,
    pub data: Vec<u8>,
}

pub struct HostState {
    pub room_id: String,
    pub tick: i32,
    pub clock_ms: f64,
    pub rng: RoomRng,
    pub rewind: Option<RewindManager>,
    pub peer_rtt_ms: FxHashMap<i32, f32>,
    pub peer_jitter_ms: FxHashMap<i32, f32>,
    pub schema_descriptor: Option<Vec<u8>>,
    pub spatial2d: Option<SpatialIndex2D>,
    pub spatial3d: Option<SpatialIndex3D>,
    pub physics2d: Option<PhysicsWorld2D>,
    pub physics3d: Option<PhysicsWorld3D>,
    pub nav_2d_enabled: bool,
    pub nav_grid2d: Option<NavGrid2D>,
    pub outbound_deltas: Vec<OutboundDelta>,
    pub entity_fields: BTreeMap<(i32, u8), TrackedField>,
    pub kicked_players: Vec<i32>,
    pub match_winner: Option<i32>,
    pub reconnect_windows: FxHashMap<i32, u32>,
    pub lock_change: Option<bool>,
    pub max_clients_change: Option<u32>,
    pub voice_enabled: bool,
    pub voice_positions: Vec<(i32, [f32; 3])>,
    pub voice_mutes: Vec<(i32, bool)>,
    pub voice_deafens: Vec<(i32, bool)>,
    pub voice_peer_mutes: Vec<(i32, i32, bool)>,
    pub limits: StoreLimits,
}

impl HostState {
    pub fn new(room_id: impl Into<String>, seed: u64) -> Self {
        Self::with_memory_limit(room_id, seed, 64 * 1024 * 1024)
    }

    pub fn with_memory_limit(
        room_id: impl Into<String>,
        seed: u64,
        max_memory_bytes: usize,
    ) -> Self {
        Self::with_features(
            room_id,
            seed,
            max_memory_bytes,
            FeaturesConfig::default(),
            16,
        )
    }

    pub fn with_features(
        room_id: impl Into<String>,
        seed: u64,
        max_memory_bytes: usize,
        features: FeaturesConfig,
        rewind_history_ticks: usize,
    ) -> Self {
        let limits = StoreLimitsBuilder::new()
            .memory_size(max_memory_bytes.max(64 * 1024))
            .build();
        Self {
            room_id: room_id.into(),
            tick: 0,
            clock_ms: 0.0,
            rng: RoomRng::from_u64(seed),
            rewind: features
                .rewind
                .then(|| RewindManager::new(rewind_history_ticks)),
            peer_rtt_ms: FxHashMap::default(),
            peer_jitter_ms: FxHashMap::default(),
            schema_descriptor: None,
            spatial2d: features.spatial_2d.then(SpatialIndex2D::new),
            spatial3d: features.spatial_3d.then(SpatialIndex3D::new),
            physics2d: features
                .physics_2d
                .then(|| PhysicsWorld2D::new(Vec2::ZERO, 1.0 / 60.0)),
            physics3d: features
                .physics_3d
                .then(|| PhysicsWorld3D::new(Vec3::ZERO, 1.0 / 60.0)),
            nav_2d_enabled: features.nav_2d,
            nav_grid2d: None,
            outbound_deltas: Vec::new(),
            entity_fields: BTreeMap::new(),
            kicked_players: Vec::new(),
            match_winner: None,
            reconnect_windows: FxHashMap::default(),
            lock_change: None,
            max_clients_change: None,
            voice_enabled: features.voice,
            voice_positions: Vec::new(),
            voice_mutes: Vec::new(),
            voice_deafens: Vec::new(),
            voice_peer_mutes: Vec::new(),
            limits,
        }
    }
}
