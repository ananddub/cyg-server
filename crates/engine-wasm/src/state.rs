//! Per-room WASM host state (`HostState`) and `StoreLimits` memory guard.

use engine_config::FeaturesConfig;
use engine_core::{RewindManager, RoomRng};
use engine_nav::NavGrid2D;
use engine_physics::{PhysicsWorld2D, PhysicsWorld3D};
use engine_spatial::{SpatialIndex2D, SpatialIndex3D};
use glam::{Vec2, Vec3};
use rustc_hash::FxHashMap;
use wasmtime::{StoreLimits, StoreLimitsBuilder};

use crate::sync::SyncState;

pub use engine_constants::wasm::{
    MAX_FIELD_STRING, MAX_GUEST_READ, MAX_OUTBOUND_BYTES, MAX_OUTBOUND_MESSAGES,
    MAX_PENDING_REQUESTS, MAX_PENDING_WEBHOOKS, MAX_RECONNECT_SECONDS, MAX_WEBHOOK_DATA,
    MAX_WEBHOOK_EVENT,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundDelta {
    pub target_player: Option<i32>,
    pub except_player: Option<i32>,
    pub reliable: bool,
    pub data: Vec<u8>,
}

impl OutboundDelta {
    #[inline]
    pub fn to_player(target_player: Option<i32>, reliable: bool, data: Vec<u8>) -> Self {
        Self {
            target_player,
            except_player: None,
            reliable,
            data,
        }
    }

    #[inline]
    pub fn except_player(except_player: i32, reliable: bool, data: Vec<u8>) -> Self {
        Self {
            target_player: None,
            except_player: Some(except_player),
            reliable,
            data,
        }
    }
}

/// How the room asked to appear in matchmaking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListingRequest {
    pub metadata: Option<String>,
    pub private: bool,
    pub unlisted: bool,
}

pub struct HostState {
    pub room_id: String,
    pub room_type: String,
    /// Creation options of the room (JSON object).
    pub room_options: serde_json::Value,
    /// Per player: `{"options": {...}, "auth": {...} | null}`.
    pub join_data: FxHashMap<i32, serde_json::Value>,
    /// Auth rejection `(code, message)` reported by `on_auth` for a `player_id`.
    pub auth_errors: FxHashMap<i32, (i32, String)>,
    pub listing: ListingRequest,
    pub listing_changed: bool,
    pub webhooks_enabled: bool,
    /// `(request id, event, data)` not yet handed to the dispatcher.
    pub webhook_requests: Vec<(i32, String, String)>,
    /// Requests still waiting for a reply.
    pub webhooks_pending: usize,
    pub backend_enabled: bool,
    pub backend_connected: bool,
    /// `(event, json_bytes)` not yet handed to the backend_ws dispatcher.
    pub backend_out: Vec<(String, Vec<u8>)>,
    pub tick: i32,
    /// Length of a tick in seconds, as last run.
    pub tick_seconds: f32,
    /// The server's monotonic clock at the current tick, for stamping state.
    pub server_ms: u32,
    /// Close every guest-produced `TAG_STATE` frame with `OP_TIME` (default on).
    pub stamp_state: bool,
    /// Room clock (`ctx.clock_ms()`), ms. Once the server has stamped a tick (`set_server_time`) it IS the
    /// server's monotonic clock (ms since server start, the clock clients estimate); before that it just
    /// counts the ticks' `dt`.
    pub clock_ms: f64,
    /// `clock_ms` follows the server clock (set by `set_server_time`) rather than accumulating `dt`.
    pub clock_server: bool,
    pub rng: RoomRng,
    pub rewind: Option<RewindManager>,
    /// How far behind the server a player draws others: the default, and what
    /// the room set per player.
    pub default_view_delay_ms: f32,
    pub view_delay_ms: FxHashMap<i32, f32>,
    /// What each player's client reported, and the most that is believed.
    pub reported_view_delay_ms: FxHashMap<i32, f32>,
    pub max_view_delay_ms: f32,
    /// While a command runs, how long it waited in the player's queue.
    pub command_wait_ms: f32,
    pub max_rewind_ms: f32,
    pub peer_rtt_ms: FxHashMap<i32, f32>,
    pub peer_jitter_ms: FxHashMap<i32, f32>,
    pub schema_descriptor: Option<Vec<u8>>,
    pub schema_dirty: bool,
    pub spatial2d: Option<SpatialIndex2D>,
    pub spatial3d: Option<SpatialIndex3D>,
    pub physics2d: Option<PhysicsWorld2D>,
    pub physics3d: Option<PhysicsWorld3D>,
    pub nav_2d_enabled: bool,
    pub nav_grid2d: Option<NavGrid2D>,
    pub outbound_deltas: Vec<OutboundDelta>,
    pub outbound_bytes: usize,
    /// Entities, collections and views replicated to clients.
    pub sync: SyncState,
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
    /// Queue an outbound message unless the room exceeded its per-tick budget.
    pub fn push_delta(&mut self, delta: OutboundDelta) {
        let bytes = self.outbound_bytes.saturating_add(delta.data.len());
        if self.outbound_deltas.len() >= MAX_OUTBOUND_MESSAGES || bytes > MAX_OUTBOUND_BYTES {
            return;
        }
        self.outbound_bytes = bytes;
        self.outbound_deltas.push(delta);
    }

    /// How many milliseconds to go back to see what `player_id` saw: their round
    /// trip and view delay, up to the limit.
    pub fn rewind_ms(&self, player_id: i32) -> f32 {
        let rtt = self.peer_rtt_ms.get(&player_id).copied().unwrap_or(0.0);
        // The room's figure, else the client's (within limits), else the default.
        let reported = self
            .reported_view_delay_ms
            .get(&player_id)
            .filter(|_| self.max_view_delay_ms > 0.0)
            .map(|delay| delay.min(self.max_view_delay_ms));
        let delay = self
            .view_delay_ms
            .get(&player_id)
            .copied()
            .or(reported)
            .unwrap_or(self.default_view_delay_ms);
        (rtt.max(0.0) + delay.max(0.0) + self.command_wait_ms).min(self.max_rewind_ms)
    }

    /// The tick `player_id` saw when they acted, as a point between ticks; the
    /// current one for `0`, nobody.
    pub fn seen_tick(&self, player_id: i32) -> f32 {
        let back_ms = if player_id == 0 {
            0.0
        } else {
            self.rewind_ms(player_id)
        };
        (self.tick as f32 - back_ms / 1_000.0 / self.tick_seconds).max(0.0)
    }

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
            64,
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
        let room_id = room_id.into();
        Self {
            room_type: room_id.clone(),
            room_options: serde_json::Value::Null,
            join_data: FxHashMap::default(),
            auth_errors: FxHashMap::default(),
            listing: ListingRequest::default(),
            listing_changed: false,
            webhooks_enabled: false,
            webhook_requests: Vec::new(),
            webhooks_pending: 0,
            backend_enabled: false,
            backend_connected: false,
            backend_out: Vec::new(),
            room_id,
            tick: 0,
            tick_seconds: 1.0 / 60.0,
            server_ms: 0,
            stamp_state: true,
            clock_ms: 0.0,
            clock_server: false,
            rng: RoomRng::from_u64(seed),
            rewind: features
                .rewind
                .then(|| RewindManager::new(rewind_history_ticks)),
            default_view_delay_ms: 0.0,
            view_delay_ms: FxHashMap::default(),
            reported_view_delay_ms: FxHashMap::default(),
            max_view_delay_ms: 200.0,
            command_wait_ms: 0.0,
            max_rewind_ms: 500.0,
            peer_rtt_ms: FxHashMap::default(),
            peer_jitter_ms: FxHashMap::default(),
            schema_descriptor: None,
            schema_dirty: false,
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
            outbound_bytes: 0,
            sync: SyncState::default(),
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
