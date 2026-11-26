//! Core WASM (`env`) host function bindings for AssemblyScript, Rust, C/C++, and other guests.

use engine_core::{EntityId, TransformSnapshot};
use engine_physics::{BodyKind, ColliderShape2D, ColliderShape3D};
use glam::{Quat, Vec2, Vec3};
use smallvec::{SmallVec, smallvec};
use tracing::{debug, error, info, trace, warn};
use wasmtime::{Caller, Extern, Linker, Result as WasmtimeResult};

use crate::state::{
    EntityVal, HostState, MAX_ENTITY_FIELDS, MAX_FIELD_STRING, MAX_GUEST_READ,
    MAX_PENDING_REQUESTS, MAX_RECONNECT_SECONDS, OutboundDelta, TrackedField,
};

const ENV: &str = "env";

/// Largest navigation grid: path search time grows with the cell count.
const MAX_NAV_CELLS: usize = 1024 * 1024;

/// A usable physics step length, or `None` to keep the previous one.
fn step_duration(dt: f32) -> Option<f32> {
    (dt.is_finite() && dt > 0.0).then(|| dt.clamp(1e-4, 0.1))
}

fn push_bounded<T>(list: &mut Vec<T>, item: T) {
    if list.len() < MAX_PENDING_REQUESTS {
        list.push(item);
    }
}

fn get_memory(caller: &mut Caller<'_, HostState>) -> Option<wasmtime::Memory> {
    match caller.get_export("memory") {
        Some(Extern::Memory(mem)) => Some(mem),
        _ => None,
    }
}

fn read_guest(
    caller: &mut Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> Option<SmallVec<[u8; 256]>> {
    if ptr < 0 || len < 0 {
        return None;
    }
    let len = len as usize;
    if len == 0 {
        return Some(SmallVec::new());
    }
    let mem = get_memory(caller)?;
    // Check the range before allocating: `len` is chosen by the guest.
    let end = (ptr as usize).checked_add(len)?;
    if len > MAX_GUEST_READ || end > mem.data_size(&mut *caller) {
        return None;
    }
    let mut buf = smallvec![0u8; len];
    mem.read(caller, ptr as usize, &mut buf).ok()?;
    Some(buf)
}

fn write_guest(caller: &mut Caller<'_, HostState>, ptr: i32, data: &[u8]) -> bool {
    if ptr < 0 {
        return false;
    }
    if data.is_empty() {
        return true;
    }
    let Some(mem) = get_memory(caller) else {
        return false;
    };
    mem.write(caller, ptr as usize, data).is_ok()
}

fn write_guest_i32s(
    caller: &mut Caller<'_, HostState>,
    out_ptr: i32,
    max_items: i32,
    vals: &[i32],
) -> i32 {
    if out_ptr < 0 || max_items <= 0 {
        return 0;
    }
    let count = vals.len().min(max_items as usize);
    let mut bytes: SmallVec<[u8; 256]> = SmallVec::with_capacity(count * 4);
    for &v in &vals[..count] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    if write_guest(caller, out_ptr, &bytes) {
        count as i32
    } else {
        0
    }
}

fn push_msg(host: &mut HostState, target_player: Option<i32>, kind: &[u8], data: &[u8]) {
    let k_len = kind.len().min(u16::MAX as usize) as u16;
    let mut out = Vec::with_capacity(3 + k_len as usize + data.len());
    out.push(0x02); // TAG_MESSAGE
    out.extend_from_slice(&k_len.to_le_bytes());
    out.extend_from_slice(&kind[..k_len as usize]);
    out.extend_from_slice(data);
    host.push_delta(OutboundDelta {
        target_player,
        reliable: true,
        data: out,
    });
}

fn push_state(host: &mut HostState, reliable: bool, data: &[u8]) {
    let mut out = Vec::with_capacity(1 + data.len());
    out.push(0x01); // TAG_STATE
    out.extend_from_slice(data);
    host.push_delta(OutboundDelta {
        target_player: None,
        reliable,
        data: out,
    });
}

fn set_entity_field(
    host: &mut HostState,
    entity_id: i32,
    field_id: u8,
    reliable: bool,
    val: EntityVal,
) {
    if host.entity_fields.len() >= MAX_ENTITY_FIELDS
        && !host.entity_fields.contains_key(&(entity_id, field_id))
    {
        return;
    }
    host.entity_fields
        .entry((entity_id, field_id))
        .and_modify(|tf| {
            tf.reliable = reliable;
            tf.current = val.clone();
        })
        .or_insert(TrackedField {
            reliable,
            current: val,
            prev: None,
            age: 0,
        });
}

/// Flushes after which an unchanged unreliable field is sent again.
const UNRELIABLE_REFRESH_FLUSHES: u16 = 60;
/// Largest snapshot frame; bigger states are split on field boundaries.
const SNAPSHOT_FRAME_BYTES: usize = 48 * 1024;

fn encode_field(dst: &mut Vec<u8>, eid: i32, fid: u8, value: &EntityVal) {
    dst.push(1); // OP_UPSERT
    dst.extend_from_slice(&eid.to_le_bytes());
    dst.push(fid);
    match value {
        EntityVal::I32(v) => {
            dst.push(1);
            dst.extend_from_slice(&v.to_le_bytes());
        }
        EntityVal::F32(v) => {
            dst.push(2);
            dst.extend_from_slice(&v.to_le_bytes());
        }
        EntityVal::Bool(v) => {
            dst.push(3);
            dst.push(u8::from(*v));
        }
        EntityVal::Str(s) => {
            let b = s.as_bytes();
            let n = b.len().min(u16::MAX as usize) as u16;
            dst.push(4);
            dst.extend_from_slice(&n.to_le_bytes());
            dst.extend_from_slice(&b[..n as usize]);
        }
    }
}

/// `TAG_STATE` frames carrying every tracked field.
pub(crate) fn encode_state_snapshot(host: &HostState) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut frame: Vec<u8> = Vec::new();
    for (&(eid, fid), tf) in &host.entity_fields {
        if frame.len() >= SNAPSHOT_FRAME_BYTES {
            frames.push(std::mem::take(&mut frame));
        }
        if frame.is_empty() {
            frame.push(0x01); // TAG_STATE
        }
        encode_field(&mut frame, eid, fid, &tf.current);
    }
    if !frame.is_empty() {
        frames.push(frame);
    }
    frames
}

fn map_body_kind(kind: i32) -> BodyKind {
    match kind {
        1 => BodyKind::Fixed,
        2 => BodyKind::KinematicVelocity,
        3 => BodyKind::KinematicPosition,
        _ => BodyKind::Dynamic,
    }
}

pub fn register_core_host(linker: &mut Linker<HostState>) -> WasmtimeResult<()> {
    linker.func_wrap(
        ENV,
        "abort",
        |caller: Caller<'_, HostState>, _msg: i32, _file: i32, line: i32, col: i32| {
            error!(room = %caller.data().room_id, line, col, "WASM guest abort");
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_log",
        |mut caller: Caller<'_, HostState>, level: i32, ptr: i32, len: i32| {
            let Some(bytes) = read_guest(&mut caller, ptr, len) else {
                return;
            };
            let msg = String::from_utf8_lossy(&bytes);
            let room = caller.data().room_id.clone();
            match level {
                0 => trace!(room = %room, "{msg}"),
                1 => debug!(room = %room, "{msg}"),
                3 => warn!(room = %room, "{msg}"),
                4 => error!(room = %room, "{msg}"),
                _ => info!(room = %room, "{msg}"),
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_send_to",
        |mut caller: Caller<'_, HostState>, player_id: i32, reliable: i32, ptr: i32, len: i32| {
            if let Some(data) = read_guest(&mut caller, ptr, len) {
                caller.data_mut().push_delta(OutboundDelta {
                    target_player: Some(player_id),
                    reliable: reliable != 0,
                    data: data.into_vec(),
                });
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_broadcast",
        |mut caller: Caller<'_, HostState>, reliable: i32, ptr: i32, len: i32| {
            if let Some(data) = read_guest(&mut caller, ptr, len) {
                caller.data_mut().push_delta(OutboundDelta {
                    target_player: None,
                    reliable: reliable != 0,
                    data: data.into_vec(),
                });
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_send_msg",
        |mut caller: Caller<'_, HostState>,
         player_id: i32,
         kind_ptr: i32,
         kind_len: i32,
         ptr: i32,
         len: i32| {
            let Some(kind) = read_guest(&mut caller, kind_ptr, kind_len) else {
                return;
            };
            let Some(data) = read_guest(&mut caller, ptr, len) else {
                return;
            };
            push_msg(caller.data_mut(), Some(player_id), &kind, &data);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_emit_msg",
        |mut caller: Caller<'_, HostState>,
         kind_ptr: i32,
         kind_len: i32,
         ptr: i32,
         len: i32| {
            let Some(kind) = read_guest(&mut caller, kind_ptr, kind_len) else {
                return;
            };
            let Some(data) = read_guest(&mut caller, ptr, len) else {
                return;
            };
            push_msg(caller.data_mut(), None, &kind, &data);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_sync_state",
        |mut caller: Caller<'_, HostState>, reliable: i32, ptr: i32, len: i32| {
            if let Some(data) = read_guest(&mut caller, ptr, len) {
                push_state(caller.data_mut(), reliable != 0, &data);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_sync_timed",
        |mut caller: Caller<'_, HostState>,
         player_id: i32,
         s_now_ms: u32,
         input_seq: u32,
         reliable: i32,
         ptr: i32,
         len: i32| {
            if let Some(data) = read_guest(&mut caller, ptr, len) {
                let mut out = Vec::with_capacity(9 + data.len());
                out.push(0x03); // TAG_STATE_TIMED
                out.extend_from_slice(&s_now_ms.to_le_bytes());
                out.extend_from_slice(&input_seq.to_le_bytes());
                out.extend_from_slice(&data);
                caller.data_mut().push_delta(OutboundDelta {
                    target_player: (player_id >= 0).then_some(player_id),
                    reliable: reliable != 0,
                    data: out,
                });
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_upsert",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         reliable: i32,
         ptr: i32,
         len: i32| {
            if let Some(fields) = read_guest(&mut caller, ptr, len) {
                let f_len = fields.len().min(u16::MAX as usize) as u16;
                let mut out = Vec::with_capacity(8 + f_len as usize);
                out.push(0x01); // TAG_STATE
                out.push(1); // OP_UPSERT
                out.extend_from_slice(&entity_id.to_le_bytes());
                out.extend_from_slice(&f_len.to_le_bytes());
                out.extend_from_slice(&fields[..f_len as usize]);
                caller.data_mut().push_delta(OutboundDelta {
                    target_player: None,
                    reliable: reliable != 0,
                    data: out,
                });
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_remove",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            let host = caller.data_mut();
            host.entity_fields.retain(|&(eid, _), _| eid != entity_id);
            let mut out = Vec::with_capacity(6);
            out.push(0x01); // TAG_STATE
            out.push(2); // OP_REMOVE
            out.extend_from_slice(&entity_id.to_le_bytes());
            host.push_delta(OutboundDelta {
                target_player: None,
                reliable: true,
                data: out,
            });
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_set_i32",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         field_id: i32,
         reliable: i32,
         val: i32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                reliable != 0,
                EntityVal::I32(val),
            );
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_set_f32",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         field_id: i32,
         reliable: i32,
         val: f32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                reliable != 0,
                EntityVal::F32(val),
            );
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_set_bool",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         field_id: i32,
         reliable: i32,
         val: i32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                reliable != 0,
                EntityVal::Bool(val != 0),
            );
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_set_str",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         field_id: i32,
         reliable: i32,
         ptr: i32,
         len: i32| {
            if let Some(bytes) = read_guest(&mut caller, ptr, len)
                && bytes.len() <= MAX_FIELD_STRING
            {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                set_entity_field(
                    caller.data_mut(),
                    entity_id,
                    field_id as u8,
                    reliable != 0,
                    EntityVal::Str(s),
                );
            }
        },
    )?;

    linker.func_wrap(ENV, "host_entity_flush", |mut caller: Caller<'_, HostState>| {
        let host = caller.data_mut();
        let mut rel: SmallVec<[u8; 256]> = SmallVec::new();
        let mut unrel: SmallVec<[u8; 256]> = SmallVec::new();
        for (&(eid, fid), tf) in &mut host.entity_fields {
            let changed = tf.prev.as_ref() != Some(&tf.current);
            // Unreliable updates can be lost, so unchanged ones are repeated
            // periodically until every client has converged.
            tf.age = tf.age.saturating_add(1);
            if changed || (!tf.reliable && tf.age >= UNRELIABLE_REFRESH_FLUSHES) {
                tf.age = 0;
                let dst = if tf.reliable { &mut rel } else { &mut unrel };
                if dst.is_empty() {
                    dst.push(0x01); // TAG_STATE
                }
                dst.push(1); // OP_UPSERT
                dst.extend_from_slice(&eid.to_le_bytes());
                dst.push(fid);
                match &tf.current {
                    EntityVal::I32(v) => {
                        dst.push(1);
                        dst.extend_from_slice(&v.to_le_bytes());
                    }
                    EntityVal::F32(v) => {
                        dst.push(2);
                        dst.extend_from_slice(&v.to_le_bytes());
                    }
                    EntityVal::Bool(v) => {
                        dst.push(3);
                        dst.push(u8::from(*v));
                    }
                    EntityVal::Str(s) => {
                        let b = s.as_bytes();
                        let n = b.len().min(u16::MAX as usize) as u16;
                        dst.push(4);
                        dst.extend_from_slice(&n.to_le_bytes());
                        dst.extend_from_slice(&b[..n as usize]);
                    }
                }
                tf.prev = Some(tf.current.clone());
            }
        }
        if !rel.is_empty() {
            host.push_delta(OutboundDelta {
                target_player: None,
                reliable: true,
                data: rel.into_vec(),
            });
        }
        if !unrel.is_empty() {
            host.push_delta(OutboundDelta {
                target_player: None,
                reliable: false,
                data: unrel.into_vec(),
            });
        }
    })?;

    linker.func_wrap(
        ENV,
        "host_random_u32",
        |mut caller: Caller<'_, HostState>| -> u32 { caller.data_mut().rng.next_u32() },
    )?;

    linker.func_wrap(
        ENV,
        "host_room_id",
        |mut caller: Caller<'_, HostState>, out_ptr: i32, max_len: i32| -> i32 {
            if max_len <= 0 {
                return caller.data().room_id.len() as i32;
            }
            let bytes = caller.data().room_id.as_bytes().to_vec();
            let n = bytes.len().min(max_len as usize);
            if write_guest(&mut caller, out_ptr, &bytes[..n]) {
                n as i32
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_kick_player",
        |mut caller: Caller<'_, HostState>, player_id: i32| {
            push_bounded(&mut caller.data_mut().kicked_players, player_id);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_finish_match",
        |mut caller: Caller<'_, HostState>, winner_id: i32| {
            caller.data_mut().match_winner = Some(winner_id);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_spatial_upsert",
        |mut caller: Caller<'_, HostState>, entity_id: i32, x: f32, y: f32| {
            if let Some(ref mut s) = caller.data_mut().spatial2d {
                s.upsert(entity_id as u32, [x as f64, y as f64]);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_spatial_remove",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            if let Some(ref mut s) = caller.data_mut().spatial2d {
                s.remove(entity_id as u32);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_spatial_query",
        |mut caller: Caller<'_, HostState>,
         x: f32,
         y: f32,
         radius: f32,
         out_ptr: i32,
         max_results: i32|
         -> i32 {
            let Some(ref mut s) = caller.data_mut().spatial2d else {
                return 0;
            };
            let hits: SmallVec<[i32; 64]> = s
                .query_radius([x as f64, y as f64], radius as f64)
                .into_iter()
                .map(|hit| hit.entity_id as i32)
                .collect();
            if out_ptr <= 0 || max_results <= 0 {
                return hits.len() as i32;
            }
            write_guest_i32s(&mut caller, out_ptr, max_results, &hits)
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_spatial3d_upsert",
        |mut caller: Caller<'_, HostState>, entity_id: i32, x: f32, y: f32, z: f32| {
            let state = caller.data_mut();
            if let Some(ref mut s) = state.spatial3d {
                s.upsert(entity_id as u32, [x as f64, y as f64, z as f64]);
            }
            if state.voice_enabled {
                push_bounded(&mut state.voice_positions, (entity_id, [x, y, z]));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_spatial3d_remove",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            if let Some(ref mut s) = caller.data_mut().spatial3d {
                s.remove(entity_id as u32);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_spatial3d_query",
        |mut caller: Caller<'_, HostState>,
         x: f32,
         y: f32,
         z: f32,
         radius: f32,
         out_ptr: i32,
         max_results: i32|
         -> i32 {
            let Some(ref mut s) = caller.data_mut().spatial3d else {
                return 0;
            };
            let hits: SmallVec<[i32; 64]> = s
                .query_radius([x as f64, y as f64, z as f64], radius as f64)
                .into_iter()
                .map(|hit| hit.entity_id as i32)
                .collect();
            if out_ptr <= 0 || max_results <= 0 {
                return hits.len() as i32;
            }
            write_guest_i32s(&mut caller, out_ptr, max_results, &hits)
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics_spawn_body",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         kind: i32,
         x: f32,
         y: f32,
         radius: f32|
         -> i32 {
            let Some(ref mut p) = caller.data_mut().physics2d else {
                return 0;
            };
            let shape = ColliderShape2D::Ball {
                radius: radius.max(0.05),
            };
            p.spawn_body(
                entity_id as u32,
                map_body_kind(kind),
                Vec2::new(x, y),
                shape,
                false,
            );
            1
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics_step",
        |mut caller: Caller<'_, HostState>, dt: f32| {
            if let Some(ref mut p) = caller.data_mut().physics2d {
                if let Some(dt) = step_duration(dt) {
                    p.integration_parameters.dt = dt;
                }
                p.step();
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics_position",
        |mut caller: Caller<'_, HostState>, entity_id: i32, out_ptr: i32| -> i32 {
            let Some(pos) = caller
                .data()
                .physics2d
                .as_ref()
                .and_then(|p| p.position(entity_id as u32))
            else {
                return 0;
            };
            let mut bytes = [0u8; 8];
            bytes[0..4].copy_from_slice(&pos.x.to_le_bytes());
            bytes[4..8].copy_from_slice(&pos.y.to_le_bytes());
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics3d_position",
        |mut caller: Caller<'_, HostState>, entity_id: i32, out_ptr: i32| -> i32 {
            let Some(pos) = caller
                .data()
                .physics3d
                .as_ref()
                .and_then(|p| p.position(entity_id as u32))
            else {
                return 0;
            };
            let mut bytes = [0u8; 12];
            bytes[0..4].copy_from_slice(&pos.x.to_le_bytes());
            bytes[4..8].copy_from_slice(&pos.y.to_le_bytes());
            bytes[8..12].copy_from_slice(&pos.z.to_le_bytes());
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics3d_spawn_body",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         kind: i32,
         x: f32,
         y: f32,
         z: f32,
         radius: f32|
         -> i32 {
            let Some(ref mut p) = caller.data_mut().physics3d else {
                return 0;
            };
            let shape = ColliderShape3D::Ball {
                radius: radius.max(0.05),
            };
            p.spawn_body(
                entity_id as u32,
                map_body_kind(kind),
                Vec3::new(x, y, z),
                shape,
                false,
            );
            1
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics3d_step",
        |mut caller: Caller<'_, HostState>, dt: f32| {
            if let Some(ref mut p) = caller.data_mut().physics3d {
                if let Some(dt) = step_duration(dt) {
                    p.integration_parameters.dt = dt;
                }
                p.step();
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_nav_init_grid",
        |mut caller: Caller<'_, HostState>, w: i32, h: i32| -> i32 {
            if !caller.data().nav_2d_enabled || w <= 0 || h <= 0 {
                return 0;
            }
            let Some(len) = (w as usize).checked_mul(h as usize) else {
                return 0;
            };
            if len > MAX_NAV_CELLS {
                return 0;
            }
            caller.data_mut().nav_grid2d =
                Some(engine_nav::NavGrid2D::new(w as usize, h as usize, vec![0u8; len]));
            1
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_nav_set_blocked",
        |mut caller: Caller<'_, HostState>, x: i32, y: i32, blocked: i32| {
            let Some(ref mut grid) = caller.data_mut().nav_grid2d else {
                return;
            };
            if x >= 0 && y >= 0 && x < grid.width && y < grid.height {
                grid.solid[(y * grid.width + x) as usize] = u8::from(blocked != 0);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_nav_find_path",
        |mut caller: Caller<'_, HostState>,
         sx: i32,
         sy: i32,
         gx: i32,
         gy: i32,
         out_ptr: i32,
         max_points: i32|
         -> i32 {
            let flat: SmallVec<[i32; 64]> = {
                let Some(grid) = &caller.data().nav_grid2d else {
                    return 0;
                };
                let Some(path) = grid.find_path_8dir((sx, sy), (gx, gy)) else {
                    return 0;
                };
                path.into_iter().flat_map(|(x, y)| [x, y]).collect()
            };
            let max_i32s = max_points.saturating_mul(2);
            let written = write_guest_i32s(&mut caller, out_ptr, max_i32s, &flat);
            written / 2
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_clock_ticks",
        |caller: Caller<'_, HostState>| -> i32 { caller.data().tick },
    )?;

    linker.func_wrap(
        ENV,
        "host_clock_ms",
        |caller: Caller<'_, HostState>| -> f64 { caller.data().clock_ms },
    )?;

    linker.func_wrap(
        ENV,
        "host_client_rtt",
        |caller: Caller<'_, HostState>, player_id: i32| -> f32 {
            caller.data().peer_rtt_ms.get(&player_id).copied().unwrap_or(0.0)
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_client_jitter",
        |caller: Caller<'_, HostState>, player_id: i32| -> f32 {
            caller.data().peer_jitter_ms.get(&player_id).copied().unwrap_or(0.0)
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_rewind_record",
        |mut caller: Caller<'_, HostState>, entity_id: i32, x: f32, y: f32, z: f32| {
            let tick = caller.data().tick.max(0) as u64;
            if let Some(ref mut r) = caller.data_mut().rewind {
                r.record(
                    EntityId(entity_id as u32),
                    TransformSnapshot::new(tick, Vec3::new(x, y, z), Quat::IDENTITY),
                );
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_rewind_sample",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         target_tick: f32,
         out_ptr: i32|
         -> i32 {
            let Some(ref r) = caller.data().rewind else {
                return 0;
            };
            let Some(snap) = r.sample(EntityId(entity_id as u32), target_tick) else {
                return 0;
            };
            let mut bytes = [0u8; 12];
            bytes[0..4].copy_from_slice(&snap.pos.x.to_le_bytes());
            bytes[4..8].copy_from_slice(&snap.pos.y.to_le_bytes());
            bytes[8..12].copy_from_slice(&snap.pos.z.to_le_bytes());
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_rewind_at_rtt",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         player_id: i32,
         tick_rate: f32,
         out_ptr: i32|
         -> i32 {
            let snap = {
                let host = caller.data();
                let Some(ref r) = host.rewind else {
                    return 0;
                };
                let rtt_ms = host.peer_rtt_ms.get(&player_id).copied().unwrap_or(0.0);
                let back_ticks = (rtt_ms.max(0.0) / 1000.0) * tick_rate.max(1.0);
                let target_tick = (host.tick as f32 - back_ticks).max(0.0);
                r.sample(EntityId(entity_id as u32), target_tick)
            };
            let Some(snap) = snap else {
                return 0;
            };
            let mut bytes = [0u8; 12];
            bytes[0..4].copy_from_slice(&snap.pos.x.to_le_bytes());
            bytes[4..8].copy_from_slice(&snap.pos.y.to_le_bytes());
            bytes[8..12].copy_from_slice(&snap.pos.z.to_le_bytes());
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_rewind_remove",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            if let Some(ref mut r) = caller.data_mut().rewind {
                r.remove(EntityId(entity_id as u32));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_register_schema",
        |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
            if let Some(bytes) = read_guest(&mut caller, ptr, len) {
                caller.data_mut().schema_descriptor = Some(bytes.into_vec());
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_allow_reconnection",
        |mut caller: Caller<'_, HostState>, player_id: i32, seconds: i32| {
            let seconds = (seconds.max(1) as u32).min(MAX_RECONNECT_SECONDS);
            let windows = &mut caller.data_mut().reconnect_windows;
            if windows.len() < MAX_PENDING_REQUESTS {
                windows.insert(player_id, seconds);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_locked",
        |mut caller: Caller<'_, HostState>, locked: i32| {
            caller.data_mut().lock_change = Some(locked != 0);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_max_clients",
        |mut caller: Caller<'_, HostState>, max_clients: i32| {
            caller.data_mut().max_clients_change = Some(max_clients.clamp(1, 10_000) as u32);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_voice_set_position",
        |mut caller: Caller<'_, HostState>, player_id: i32, x: f32, y: f32, z: f32| {
            let state = caller.data_mut();
            if state.voice_enabled {
                push_bounded(&mut state.voice_positions, (player_id, [x, y, z]));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_voice_set_mute",
        |mut caller: Caller<'_, HostState>, player_id: i32, muted: i32| {
            let state = caller.data_mut();
            if state.voice_enabled {
                push_bounded(&mut state.voice_mutes, (player_id, muted != 0));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_voice_set_deafened",
        |mut caller: Caller<'_, HostState>, player_id: i32, deafened: i32| {
            let state = caller.data_mut();
            if state.voice_enabled {
                push_bounded(&mut state.voice_deafens, (player_id, deafened != 0));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_voice_set_peer_mute",
        |mut caller: Caller<'_, HostState>, listener_id: i32, speaker_id: i32, muted: i32| {
            let state = caller.data_mut();
            if state.voice_enabled {
                push_bounded(
                    &mut state.voice_peer_mutes,
                    (listener_id, speaker_id, muted != 0),
                );
            }
        },
    )?;

    Ok(())
}
