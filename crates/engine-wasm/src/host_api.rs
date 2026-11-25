//! Host state and `wasmtime::Linker` bridges to `engine-core`, `engine-spatial`, `engine-physics`, and `engine-nav`.

use engine_core::RoomRng;
use engine_nav::NavGrid2D;
use engine_physics::{BodyKind, ColliderShape2D, PhysicsWorld2D};
use engine_spatial::SpatialIndex2D;
use glam::Vec2;
use tracing::info;
use wasmtime::{Caller, Linker};

use crate::error::WasmError;

pub struct HostState {
    pub room_id: String,
    pub rng: RoomRng,
    pub spatial2d: SpatialIndex2D,
    pub physics2d: PhysicsWorld2D,
    pub nav_grid2d: Option<NavGrid2D>,
    pub outbound_deltas: Vec<Vec<u8>>,
    pub logs: Vec<String>,
}

impl HostState {
    pub fn new(room_id: impl Into<String>, seed: u64) -> Self {
        Self {
            room_id: room_id.into(),
            rng: RoomRng::from_u64(seed),
            spatial2d: SpatialIndex2D::new(),
            physics2d: PhysicsWorld2D::new(Vec2::ZERO, 1.0 / 60.0),
            nav_grid2d: None,
            outbound_deltas: Vec::new(),
            logs: Vec::new(),
        }
    }
}

fn read_guest_bytes(caller: &mut Caller<'_, HostState>, ptr: i32, len: i32) -> Option<Vec<u8>> {
    if ptr < 0 || len < 0 {
        return None;
    }
    let mem = caller.get_export("memory")?.into_memory()?;
    let start = ptr as usize;
    let end = start.checked_add(len as usize)?;
    mem.data(&caller).get(start..end).map(|s| s.to_vec())
}

fn write_guest_bytes(caller: &mut Caller<'_, HostState>, ptr: i32, bytes: &[u8]) -> bool {
    if ptr < 0 {
        return false;
    }
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
        return false;
    };
    mem.write(caller, ptr as usize, bytes).is_ok()
}

pub fn register_host_functions(linker: &mut Linker<HostState>) -> Result<(), WasmError> {
    // --- Core logging, delta fanout & deterministic RNG ---
    linker.func_wrap(
        "env",
        "host_log",
        |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
            if let Some(bytes) = read_guest_bytes(&mut caller, ptr, len)
                && let Ok(msg) = std::str::from_utf8(&bytes)
            {
                let owned = msg.to_string();
                info!(room = %caller.data().room_id, "[wasm] {owned}");
                caller.data_mut().logs.push(owned);
            }
        },
    )?;

    linker.func_wrap(
        "env",
        "host_send_delta",
        |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
            if let Some(bytes) = read_guest_bytes(&mut caller, ptr, len) {
                caller.data_mut().outbound_deltas.push(bytes);
            }
        },
    )?;

    linker.func_wrap("env", "host_random_u32", |mut caller: Caller<'_, HostState>| -> u32 {
        caller.data_mut().rng.next_u32()
    })?;

    // --- Spatial 2D (AOI / KD-Tree) ---
    linker.func_wrap(
        "env",
        "host_spatial_upsert",
        |mut caller: Caller<'_, HostState>, entity_id: i32, x: f32, y: f32| {
            caller
                .data_mut()
                .spatial2d
                .upsert(entity_id as u32, [x as f64, y as f64]);
        },
    )?;

    linker.func_wrap(
        "env",
        "host_spatial_remove",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            caller.data_mut().spatial2d.remove(entity_id as u32);
        },
    )?;

    linker.func_wrap(
        "env",
        "host_spatial_query",
        |mut caller: Caller<'_, HostState>,
         x: f32,
         y: f32,
         radius: f32,
         out_ptr: i32,
         max_items: i32|
         -> i32 {
            if max_items <= 0 {
                return 0;
            }
            let hits = caller
                .data()
                .spatial2d
                .query_radius([x as f64, y as f64], radius as f64);
            let count = hits.len().min(max_items as usize);
            let mut buf = Vec::with_capacity(count * 4);
            for h in &hits[..count] {
                buf.extend_from_slice(&h.entity_id.to_le_bytes());
            }
            if write_guest_bytes(&mut caller, out_ptr, &buf) {
                count as i32
            } else {
                -1
            }
        },
    )?;

    // --- Physics 2D (Rapier) ---
    linker.func_wrap(
        "env",
        "host_physics_spawn_ball",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         body_kind: i32,
         x: f32,
         y: f32,
         radius: f32| {
            let kind = match body_kind {
                1 => BodyKind::Fixed,
                2 => BodyKind::KinematicVelocity,
                3 => BodyKind::KinematicPosition,
                _ => BodyKind::Dynamic,
            };
            caller.data_mut().physics2d.spawn_body(
                entity_id as u32,
                kind,
                Vec2::new(x, y),
                ColliderShape2D::Ball { radius },
                false,
            );
        },
    )?;

    linker.func_wrap("env", "host_physics_step", |mut caller: Caller<'_, HostState>| {
        caller.data_mut().physics2d.step();
    })?;

    linker.func_wrap(
        "env",
        "host_physics_raycast",
        |caller: Caller<'_, HostState>,
         ox: f32,
         oy: f32,
         dx: f32,
         dy: f32,
         max_toi: f32|
         -> i32 {
            match caller.data().physics2d.raycast(
                Vec2::new(ox, oy),
                Vec2::new(dx, dy),
                max_toi,
                true,
            ) {
                Some(hit) => hit.entity_id.map(|id| id as i32).unwrap_or(-1),
                None => -1,
            }
        },
    )?;

    // --- NavGrid 2D (A* Pathfinding) ---
    linker.func_wrap(
        "env",
        "host_nav_find_path",
        |mut caller: Caller<'_, HostState>,
         sx: i32,
         sy: i32,
         gx: i32,
         gy: i32,
         out_ptr: i32,
         max_steps: i32|
         -> i32 {
            if max_steps <= 0 {
                return -1;
            }
            let Some(path) = caller
                .data()
                .nav_grid2d
                .as_ref()
                .and_then(|g| g.find_path_8dir((sx, sy), (gx, gy)))
            else {
                return -1;
            };
            let count = path.len().min(max_steps as usize);
            let mut buf = Vec::with_capacity(count * 8);
            for &(px, py) in &path[..count] {
                buf.extend_from_slice(&px.to_le_bytes());
                buf.extend_from_slice(&py.to_le_bytes());
            }
            if write_guest_bytes(&mut caller, out_ptr, &buf) {
                count as i32
            } else {
                -1
            }
        },
    )?;

    Ok(())
}
