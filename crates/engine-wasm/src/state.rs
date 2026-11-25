//! Per-room WASM host state (`HostState`), WASI Preview 2 context, and `StoreLimits` memory guard.

use engine_core::RoomRng;
use engine_nav::NavGrid2D;
use engine_physics::{PhysicsWorld2D, PhysicsWorld3D};
use engine_spatial::{SpatialIndex2D, SpatialIndex3D};
use glam::{Vec2, Vec3};
use wasmtime::{StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxView, WasiView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundDelta {
    pub target_player: Option<i32>,
    pub reliable: bool,
    pub data: Vec<u8>,
}

pub struct HostState {
    pub room_id: String,
    pub rng: RoomRng,
    pub spatial2d: SpatialIndex2D,
    pub spatial3d: SpatialIndex3D,
    pub physics2d: PhysicsWorld2D,
    pub physics3d: PhysicsWorld3D,
    pub nav_grid2d: Option<NavGrid2D>,
    pub outbound_deltas: Vec<OutboundDelta>,
    pub kicked_players: Vec<i32>,
    pub match_winner: Option<i32>,
    pub limits: StoreLimits,
    pub wasi: WasiCtx,
    pub table: ResourceTable,
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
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
        let limits = StoreLimitsBuilder::new()
            .memory_size(max_memory_bytes.max(64 * 1024))
            .build();
        let wasi = WasiCtx::builder()
            .inherit_stdout()
            .inherit_stderr()
            .build();
        Self {
            room_id: room_id.into(),
            rng: RoomRng::from_u64(seed),
            spatial2d: SpatialIndex2D::new(),
            spatial3d: SpatialIndex3D::new(),
            physics2d: PhysicsWorld2D::new(Vec2::ZERO, 1.0 / 60.0),
            physics3d: PhysicsWorld3D::new(Vec3::ZERO, 1.0 / 60.0),
            nav_grid2d: None,
            outbound_deltas: Vec::new(),
            kicked_players: Vec::new(),
            match_winner: None,
            limits,
            wasi,
            table: ResourceTable::new(),
        }
    }
}
