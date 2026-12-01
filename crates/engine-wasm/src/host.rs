//! Core WASM (`env`) host function bindings for AssemblyScript, Rust, C/C++, and other guests.

use engine_core::{EntityId, Hitbox, RayHit, Shape, TransformSnapshot};
use engine_physics::{BodyKind, ColliderShape2D, ColliderShape3D};
use engine_webrtc_protocol::state::{kind, op, tag};
use glam::{Quat, Vec2, Vec3};
use smallvec::{SmallVec, smallvec};
use tracing::{debug, error, info, trace, warn};
use wasmtime::{Caller, Extern, Linker, Result as WasmtimeResult};

use crate::state::{
    HostState, MAX_FIELD_STRING, MAX_GUEST_READ, MAX_PENDING_REQUESTS, MAX_PENDING_WEBHOOKS,
    MAX_RECONNECT_SECONDS, MAX_WEBHOOK_DATA, MAX_WEBHOOK_EVENT, OutboundDelta,
};
use crate::sync::{EntityVal, MAX_MAP_KEY, STAMP_LEN, stamp_state};
use cyg_wire::WriteExt;
use cyg_wire::bytes::BufMut;
use cyg_wire::Reader;

use engine_constants::wasm::{
    ENV_MODULE as ENV, MAX_BACKEND_DATA, MAX_BACKEND_EVENT, MAX_METADATA_BYTES, MAX_NAV_CELLS,
    MAX_PENDING_BACKEND,
};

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

fn guest_range(
    mem: &wasmtime::Memory,
    store: &Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> Option<std::ops::Range<usize>> {
    if ptr < 0 || len < 0 {
        return None;
    }
    let len = len as usize;
    if len == 0 {
        return Some(0..0);
    }
    let start = ptr as usize;
    let end = start.checked_add(len)?;
    if len > MAX_GUEST_READ || end > mem.data_size(store) {
        return None;
    }
    Some(start..end)
}

fn read_guest_with_store<'a>(
    caller: &'a mut Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> Option<(&'a [u8], &'a mut HostState)> {
    let mem = get_memory(caller)?;
    let range = guest_range(&mem, caller, ptr, len)?;
    let (data, host) = mem.data_and_store_mut(caller);
    Some((&data[range], host))
}

fn read_guest(
    caller: &mut Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> Option<SmallVec<[u8; 256]>> {
    let mem = get_memory(caller)?;
    let range = guest_range(&mem, caller, ptr, len)?;
    if range.is_empty() {
        return Some(SmallVec::new());
    }
    Some(SmallVec::from_slice(&mem.data(caller)[range]))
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

/// Largest room metadata published with listings.

/// Copy as much of `text` as fits and return its full length.
fn write_guest_text(
    caller: &mut Caller<'_, HostState>,
    out_ptr: i32,
    max_len: i32,
    text: &str,
) -> i32 {
    let n = text.len().min(max_len.max(0) as usize);
    if n > 0 && !write_guest(caller, out_ptr, &text.as_bytes()[..n]) {
        return -1;
    }
    text.len() as i32
}

fn push_msg(host: &mut HostState, target_player: Option<i32>, kind: &[u8], data: &[u8]) {
    let out = cyg_wire::named_message(tag::MESSAGE, kind, data);
    host.push_delta(OutboundDelta::to_player(target_player, true, out));
}

fn push_msg_except(host: &mut HostState, except_player: i32, kind: &[u8], data: &[u8]) {
    let out = cyg_wire::named_message(tag::MESSAGE, kind, data);
    host.push_delta(OutboundDelta::except_player(except_player, true, out));
}

fn push_state(host: &mut HostState, reliable: bool, data: &[u8]) {
    let mut out = Vec::with_capacity(1 + data.len() + STAMP_LEN);
    out.put_u8(tag::STATE);
    out.put_slice(data);
    if host.stamp_state {
        stamp_state(&mut out, host.tick, host.server_ms);
    }
    host.push_delta(OutboundDelta::to_player(None, reliable, out));
}

/// Copy a guest frame, closing a `TAG_STATE` one with the server time.
fn stamped_frame(host: &HostState, data: &[u8]) -> Vec<u8> {
    let stamp = host.stamp_state && data.first() == Some(&tag::STATE);
    let mut out = Vec::with_capacity(data.len() + if stamp { STAMP_LEN } else { 0 });
    out.put_slice(data);
    if stamp {
        stamp_state(&mut out, host.tick, host.server_ms);
    }
    out
}

/// `flags` of the field setters: bit 0 reliable, bit 1 view-only.
fn add_hitbox(host: &mut HostState, entity_id: i32, part: i32, shape: Shape) {
    if let Some(ref mut r) = host.rewind {
        r.add_hitbox(EntityId(entity_id as u32), Hitbox { part, shape });
    }
}

fn add_wall(host: &mut HostState, shape: Shape, position: Vec3, rotation: Quat) {
    if let Some(ref mut r) = host.rewind {
        r.add_wall(shape, position, rotation);
    }
}

/// `[entity i32][part i32][distance f32][x f32][y f32][z f32]`.
fn hit_record(hit: &RayHit) -> [u8; 24] {
    let mut bytes = [0u8; 24];
    let mut out = &mut bytes[..];
    out.put_i32_le(hit.entity.0 as i32);
    out.put_i32_le(hit.part);
    out.put_f32_le(hit.distance);
    out.put_vec3(hit.point.x, hit.point.y, hit.point.z);
    bytes
}

fn set_entity_field(host: &mut HostState, entity_id: i32, field_id: u8, flags: i32, val: EntityVal) {
    host.sync
        .set_field(entity_id, field_id, flags & 1 != 0, flags & 2 != 0, val);
}

/// Decode a collection element passed as `(kind, bytes)`.
fn element(
    caller: &mut Caller<'_, HostState>,
    value_kind: i32,
    ptr: i32,
    len: i32,
) -> Option<EntityVal> {
    let bytes = read_guest(caller, ptr, len)?;
    let mut r = Reader(&bytes);
    Some(match u8::try_from(value_kind).ok()? {
        kind::I32 => EntityVal::I32(r.i32()?),
        kind::F32 => EntityVal::F32(r.f32()?),
        kind::BOOL => EntityVal::Bool(r.u8()? != 0),
        kind::STR if bytes.len() <= MAX_FIELD_STRING => {
            EntityVal::Str(String::from_utf8_lossy(&bytes).into())
        }
        kind::REF => EntityVal::Ref(r.i32()?),
        kind::I64 => EntityVal::I64(r.i64()?),
        kind::U64 => EntityVal::U64(r.u64()?),
        kind::F64 => EntityVal::F64(r.f64()?),
        kind::VEC2 => EntityVal::Vec2(r.vec2()?),
        kind::VEC3 => EntityVal::Vec3(r.vec3()?),
        _ => return None,
    })
}

fn read_key(caller: &mut Caller<'_, HostState>, ptr: i32, len: i32) -> Option<String> {
    let bytes = read_guest(caller, ptr, len)?;
    (bytes.len() <= MAX_MAP_KEY).then(|| String::from_utf8_lossy(&bytes).into_owned())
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
            let Some((bytes, host)) = read_guest_with_store(&mut caller, ptr, len) else {
                return;
            };
            let msg = String::from_utf8_lossy(bytes);
            let room = &host.room_id;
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
            if let Some((data, host)) = read_guest_with_store(&mut caller, ptr, len) {
                let out = stamped_frame(host, data);
                host.push_delta(OutboundDelta::to_player(
                    Some(player_id),
                    reliable != 0,
                    out,
                ));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_broadcast",
        |mut caller: Caller<'_, HostState>, reliable: i32, ptr: i32, len: i32| {
            if let Some((data, host)) = read_guest_with_store(&mut caller, ptr, len) {
                let out = stamped_frame(host, data);
                host.push_delta(OutboundDelta::to_player(None, reliable != 0, out));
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
            let Some(mem) = get_memory(&mut caller) else {
                return;
            };
            let Some(kind_range) = guest_range(&mem, &caller, kind_ptr, kind_len) else {
                return;
            };
            let Some(data_range) = guest_range(&mem, &caller, ptr, len) else {
                return;
            };
            let (mem_data, host) = mem.data_and_store_mut(&mut caller);
            push_msg(
                host,
                Some(player_id),
                &mem_data[kind_range],
                &mem_data[data_range],
            );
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
            let Some(mem) = get_memory(&mut caller) else {
                return;
            };
            let Some(kind_range) = guest_range(&mem, &caller, kind_ptr, kind_len) else {
                return;
            };
            let Some(data_range) = guest_range(&mem, &caller, ptr, len) else {
                return;
            };
            let (mem_data, host) = mem.data_and_store_mut(&mut caller);
            push_msg(host, None, &mem_data[kind_range], &mem_data[data_range]);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_emit_msg_except",
        |mut caller: Caller<'_, HostState>,
         except_player_id: i32,
         kind_ptr: i32,
         kind_len: i32,
         ptr: i32,
         len: i32| {
            let Some(mem) = get_memory(&mut caller) else {
                return;
            };
            let Some(kind_range) = guest_range(&mem, &caller, kind_ptr, kind_len) else {
                return;
            };
            let Some(data_range) = guest_range(&mem, &caller, ptr, len) else {
                return;
            };
            let (mem_data, host) = mem.data_and_store_mut(&mut caller);
            push_msg_except(
                host,
                except_player_id,
                &mem_data[kind_range],
                &mem_data[data_range],
            );
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_sync_state",
        |mut caller: Caller<'_, HostState>, reliable: i32, ptr: i32, len: i32| {
            if let Some((data, host)) = read_guest_with_store(&mut caller, ptr, len) {
                push_state(host, reliable != 0, data);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_state_stamp",
        |mut caller: Caller<'_, HostState>, on: i32| {
            caller.data_mut().stamp_state = on != 0;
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
            if let Some((data, host)) = read_guest_with_store(&mut caller, ptr, len) {
                let mut out = Vec::with_capacity(9 + data.len());
                out.put_u8(tag::STATE_TIMED);
                out.put_u32_le(s_now_ms);
                out.put_u32_le(input_seq);
                out.put_slice(data);
                host.push_delta(OutboundDelta::to_player(
                    (player_id >= 0).then_some(player_id),
                    reliable != 0,
                    out,
                ));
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
            if let Some((fields, host)) = read_guest_with_store(&mut caller, ptr, len) {
                let f_len = fields.len().min(u16::MAX as usize) as u16;
                let mut out = Vec::with_capacity(8 + f_len as usize);
                out.put_u8(tag::STATE);
                out.put_u8(op::UPSERT);
                out.put_i32_le(entity_id);
                out.put_u16_le(f_len);
                out.put_slice(&fields[..f_len as usize]);
                host.push_delta(OutboundDelta::to_player(None, reliable != 0, out));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_remove",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            let host = caller.data_mut();
            let (mut data, audience) = host.sync.remove(entity_id);
            stamp_state(&mut data, host.tick, host.server_ms);
            let targets: SmallVec<[Option<i32>; 4]> = match audience {
                None => smallvec![None],
                Some(players) => players.into_iter().map(Some).collect(),
            };
            for target_player in targets {
                host.push_delta(OutboundDelta::to_player(target_player, true, data.clone()));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_set_i32",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         field_id: i32,
         flags: i32,
         val: i32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                flags,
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
         flags: i32,
         val: f32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                flags,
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
         flags: i32,
         val: i32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                flags,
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
         flags: i32,
         ptr: i32,
         len: i32| {
            if let Some((bytes, host)) = read_guest_with_store(&mut caller, ptr, len)
                && bytes.len() <= MAX_FIELD_STRING
            {
                let s = String::from_utf8_lossy(bytes).into();
                set_entity_field(
                    host,
                    entity_id,
                    field_id as u8,
                    flags,
                    EntityVal::Str(s),
                );
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_entity_set_ref",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         field_id: i32,
         flags: i32,
         ref_id: i32| {
            set_entity_field(
                caller.data_mut(),
                entity_id,
                field_id as u8,
                flags,
                EntityVal::Ref(ref_id),
            );
        },
    )?;

    // Declares an empty map, so that clients see it before it has entries.
    linker.func_wrap(
        ENV,
        "host_map_declare",
        |mut caller: Caller<'_, HostState>, id: i32| {
            caller.data_mut().sync.declare_map(id);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_map_set",
        |mut caller: Caller<'_, HostState>,
         id: i32,
         key_ptr: i32,
         key_len: i32,
         kind: i32,
         ptr: i32,
         len: i32| {
            let Some(key) = read_key(&mut caller, key_ptr, key_len) else {
                return;
            };
            if let Some(value) = element(&mut caller, kind, ptr, len) {
                caller.data_mut().sync.map_set(id, key, value);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_map_remove",
        |mut caller: Caller<'_, HostState>, id: i32, key_ptr: i32, key_len: i32| {
            if let Some(key) = read_key(&mut caller, key_ptr, key_len) {
                caller.data_mut().sync.map_remove(id, &key);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_array_set",
        |mut caller: Caller<'_, HostState>,
         id: i32,
         index: i32,
         kind: i32,
         ptr: i32,
         len: i32| {
            if index < 0 {
                return;
            }
            if let Some(value) = element(&mut caller, kind, ptr, len) {
                caller.data_mut().sync.array_set(id, index as u32, value);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_array_truncate",
        |mut caller: Caller<'_, HostState>, id: i32, len: i32| {
            caller.data_mut().sync.array_truncate(id, len.max(0) as u32);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_root",
        |mut caller: Caller<'_, HostState>, id: i32| {
            caller.data_mut().sync.set_root(id);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_view_add",
        |mut caller: Caller<'_, HostState>, player_id: i32, id: i32| {
            // Negative ids are the host's own view keys.
            if id >= 0 {
                caller.data_mut().sync.view_add(player_id, id);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_interest_set",
        |mut caller: Caller<'_, HostState>, entity_id: i32, x: f32, y: f32| {
            caller.data_mut().sync.interest_set(entity_id, x, y);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_interest_observe",
        |mut caller: Caller<'_, HostState>, player_id: i32, x: f32, y: f32, radius: f32| {
            caller
                .data_mut()
                .sync
                .interest_observe(player_id, x, y, radius);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_interest_budget",
        |mut caller: Caller<'_, HostState>, bytes: i32| {
            let bytes = bytes.max(0) as usize;
            caller.data_mut().sync.interest_budget(bytes);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_view_remove",
        |mut caller: Caller<'_, HostState>, player_id: i32, id: i32| {
            if id >= 0 {
                caller.data_mut().sync.view_remove(player_id, id);
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_view_has",
        |caller: Caller<'_, HostState>, player_id: i32, id: i32| -> i32 {
            i32::from(caller.data().sync.view_has(player_id, id))
        },
    )?;

    linker.func_wrap(ENV, "host_entity_flush", |mut caller: Caller<'_, HostState>| {
        let host = caller.data_mut();
        for mut frame in host.sync.flush() {
            stamp_state(&mut frame.data, host.tick, host.server_ms);
            host.push_delta(OutboundDelta::to_player(
                frame.player,
                frame.reliable,
                frame.data,
            ));
        }
    })?;

    linker.func_wrap(
        ENV,
        "host_random_u32",
        |mut caller: Caller<'_, HostState>| -> u32 { caller.data_mut().rng.next_u32() },
    )?;

    linker.func_wrap(
        ENV,
        "host_abi_version",
        |_caller: Caller<'_, HostState>| -> u32 { engine_constants::wasm::WASM_ABI_VERSION },
    )?;

    linker.func_wrap(
        ENV,
        "host_room_id",
        |mut caller: Caller<'_, HostState>, out_ptr: i32, max_len: i32| -> i32 {
            let id = caller.data().room_id.clone();
            write_guest_text(&mut caller, out_ptr, max_len, &id)
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_room_type",
        |mut caller: Caller<'_, HostState>, out_ptr: i32, max_len: i32| -> i32 {
            let kind = caller.data().room_type.clone();
            write_guest_text(&mut caller, out_ptr, max_len, &kind)
        },
    )?;

    // Reads one value of the room options (scope 0), a player's join options (1)
    // or verified identity claims (2). An empty key returns the whole object.
    // Returns the full byte length (call again with a larger buffer if it exceeds
    // `max_len`) or -1 if the value does not exist.
    linker.func_wrap(
        ENV,
        "host_option",
        |mut caller: Caller<'_, HostState>,
         scope: i32,
         player_id: i32,
         key_ptr: i32,
         key_len: i32,
         out_ptr: i32,
         max_len: i32|
         -> i32 {
            let Some(key) = read_guest(&mut caller, key_ptr, key_len) else {
                return -1;
            };
            let host = caller.data();
            let object = match scope {
                0 => Some(&host.room_options),
                1 => host.join_data.get(&player_id).and_then(|d| d.get("options")),
                2 => host.join_data.get(&player_id).and_then(|d| d.get("auth")),
                _ => None,
            };
            let value = match object {
                Some(object) if key.is_empty() => Some(object),
                Some(object) => std::str::from_utf8(&key)
                    .ok()
                    .and_then(|key| object.get(key)),
                None => None,
            };
            let text = match value {
                Some(serde_json::Value::Null) | None => return -1,
                Some(serde_json::Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
            };
            write_guest_text(&mut caller, out_ptr, max_len, &text)
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_metadata",
        |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
            let Some(bytes) = read_guest(&mut caller, ptr, len) else {
                return;
            };
            if bytes.len() > MAX_METADATA_BYTES {
                return;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let host = caller.data_mut();
            host.listing.metadata = Some(text);
            host.listing_changed = true;
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_private",
        |mut caller: Caller<'_, HostState>, private: i32| {
            let host = caller.data_mut();
            host.listing.private = private != 0;
            host.listing_changed = true;
        },
    )?;

    // Queues a backend request; returns 0 if webhooks are off or the room has
    // too many in progress.
    linker.func_wrap(
        ENV,
        "host_webhook",
        |mut caller: Caller<'_, HostState>,
         request_id: i32,
         event_ptr: i32,
         event_len: i32,
         ptr: i32,
         len: i32|
         -> i32 {
            let (Some(event), Some(data)) = (
                read_guest(&mut caller, event_ptr, event_len),
                read_guest(&mut caller, ptr, len),
            ) else {
                return 0;
            };
            let host = caller.data_mut();
            if !host.webhooks_enabled
                || host.webhooks_pending >= MAX_PENDING_WEBHOOKS
                || event.len() > MAX_WEBHOOK_EVENT
                || data.len() > MAX_WEBHOOK_DATA
            {
                return 0;
            }
            host.webhooks_pending += 1;
            host.webhook_requests.push((
                request_id,
                String::from_utf8_lossy(&event).into_owned(),
                String::from_utf8_lossy(&data).into_owned(),
            ));
            1
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_backend_emit",
        |mut caller: Caller<'_, HostState>,
         event_ptr: i32,
         event_len: i32,
         ptr: i32,
         len: i32|
         -> i32 {
            let (Some(event), Some(data)) = (
                read_guest(&mut caller, event_ptr, event_len),
                read_guest(&mut caller, ptr, len),
            ) else {
                return 0;
            };
            let Ok(ev_str) = core::str::from_utf8(&event) else {
                return 0;
            };
            if ev_str.is_empty()
                || ev_str.starts_with("room.")
                || ev_str.starts_with("backend.")
                || !ev_str
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
            {
                return 0;
            }
            if event.len() > MAX_BACKEND_EVENT || data.len() > MAX_BACKEND_DATA {
                return -3;
            }
            let json_bytes = if serde_json::from_slice::<serde_json::Value>(&data).is_ok() {
                data.into_vec()
            } else if let Ok(text) = core::str::from_utf8(&data) {
                let Ok(wrapped) = serde_json::to_vec(text) else {
                    return 0;
                };
                if wrapped.len() > MAX_BACKEND_DATA {
                    return -3;
                }
                wrapped
            } else {
                return 0;
            };
            let host = caller.data_mut();
            if !host.backend_enabled {
                return -1;
            }
            if host.backend_out.len() >= MAX_PENDING_BACKEND {
                return -2;
            }
            host.backend_out.push((ev_str.to_owned(), json_bytes));
            1
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_backend_connected",
        |caller: Caller<'_, HostState>| -> i32 { i32::from(caller.data().backend_connected) },
    )?;

    linker.func_wrap(
        ENV,
        "host_set_unlisted",
        |mut caller: Caller<'_, HostState>, unlisted: i32| {
            let host = caller.data_mut();
            host.listing.unlisted = unlisted != 0;
            host.listing_changed = true;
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
        "host_physics_raycast",
        |mut caller: Caller<'_, HostState>,
         ox: f32,
         oy: f32,
         dx: f32,
         dy: f32,
         max_toi: f32,
         out_ptr: i32|
         -> i32 {
            let hit = caller
                .data()
                .physics2d
                .as_ref()
                .and_then(|p| p.raycast(Vec2::new(ox, oy), Vec2::new(dx, dy), max_toi, true));
            let Some(hit) = hit else {
                return 0;
            };
            let mut bytes = [0u8; 8];
            let entity_id = hit.entity_id.map_or(-1, |id| id as i32);
            let mut out = &mut bytes[..];
            out.put_i32_le(entity_id);
            out.put_f32_le(hit.toi);
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_physics3d_raycast",
        |mut caller: Caller<'_, HostState>,
         ox: f32,
         oy: f32,
         oz: f32,
         dx: f32,
         dy: f32,
         dz: f32,
         max_toi: f32,
         out_ptr: i32|
         -> i32 {
            let hit = caller.data().physics3d.as_ref().and_then(|p| {
                p.raycast(Vec3::new(ox, oy, oz), Vec3::new(dx, dy, dz), max_toi, true)
            });
            let Some(hit) = hit else {
                return 0;
            };
            let mut bytes = [0u8; 8];
            let entity_id = hit.entity_id.map_or(-1, |id| id as i32);
            let mut out = &mut bytes[..];
            out.put_i32_le(entity_id);
            out.put_f32_le(hit.toi);
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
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
            (&mut bytes[..]).put_vec2(pos.x, pos.y);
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
            (&mut bytes[..]).put_vec3(pos.x, pos.y, pos.z);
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
        "host_set_view_delay",
        |mut caller: Caller<'_, HostState>, player_id: i32, delay_ms: f32| {
            if delay_ms.is_finite() {
                caller
                    .data_mut()
                    .view_delay_ms
                    .insert(player_id, delay_ms.max(0.0));
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_rewind_record_pose",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         x: f32,
         y: f32,
         z: f32,
         qx: f32,
         qy: f32,
         qz: f32,
         qw: f32| {
            let tick = caller.data().tick.max(0) as u64;
            let turn = Quat::from_xyzw(qx, qy, qz, qw);
            // A zero quaternion turns nothing.
            let turn = if turn.length_squared() > 1e-12 {
                turn.normalize()
            } else {
                Quat::IDENTITY
            };
            if let Some(ref mut r) = caller.data_mut().rewind {
                r.record(
                    EntityId(entity_id as u32),
                    TransformSnapshot::new(tick, Vec3::new(x, y, z), turn),
                );
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_hitbox_sphere",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         part: i32,
         x: f32,
         y: f32,
         z: f32,
         radius: f32| {
            let shape = Shape::Sphere {
                center: Vec3::new(x, y, z),
                radius,
            };
            add_hitbox(caller.data_mut(), entity_id, part, shape);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_hitbox_box",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         part: i32,
         x: f32,
         y: f32,
         z: f32,
         half_x: f32,
         half_y: f32,
         half_z: f32| {
            let shape = Shape::Cuboid {
                center: Vec3::new(x, y, z),
                half: Vec3::new(half_x, half_y, half_z),
            };
            add_hitbox(caller.data_mut(), entity_id, part, shape);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_hitbox_capsule",
        |mut caller: Caller<'_, HostState>,
         entity_id: i32,
         part: i32,
         ax: f32,
         ay: f32,
         az: f32,
         bx: f32,
         by: f32,
         bz: f32,
         radius: f32| {
            let shape = Shape::Capsule {
                a: Vec3::new(ax, ay, az),
                b: Vec3::new(bx, by, bz),
                radius,
            };
            add_hitbox(caller.data_mut(), entity_id, part, shape);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_hitbox_clear",
        |mut caller: Caller<'_, HostState>, entity_id: i32| {
            if let Some(ref mut r) = caller.data_mut().rewind {
                r.clear_hitboxes(EntityId(entity_id as u32));
            }
        },
    )?;

    // Writes `[entity i32][part i32][distance f32][x f32][y f32][z f32]`.
    linker.func_wrap(
        ENV,
        "host_rewind_raycast",
        |mut caller: Caller<'_, HostState>,
         shooter: i32,
         ox: f32,
         oy: f32,
         oz: f32,
         dx: f32,
         dy: f32,
         dz: f32,
         max_distance: f32,
         ignore: i32,
         out_ptr: i32|
         -> i32 {
            let hit = {
                let host = caller.data();
                let Some(ref r) = host.rewind else {
                    return 0;
                };
                r.raycast(
                    host.seen_tick(shooter),
                    Vec3::new(ox, oy, oz),
                    Vec3::new(dx, dy, dz),
                    max_distance,
                    Some(EntityId(ignore as u32)),
                )
            };
            let Some(hit) = hit else {
                return 0;
            };
            let bytes = hit_record(&hit);
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    // A ray, or a ball of `radius` along it. Writes `[kind i32]` and, for an
    // entity (kind 1), a hit record; for a wall (kind 2) the record has only the
    // distance and the point. Returns the kind, `0` for nothing.
    linker.func_wrap(
        ENV,
        "host_rewind_sweep",
        |mut caller: Caller<'_, HostState>,
         shooter: i32,
         ox: f32,
         oy: f32,
         oz: f32,
         dx: f32,
         dy: f32,
         dz: f32,
         max_distance: f32,
         radius: f32,
         ignore: i32,
         out_ptr: i32|
         -> i32 {
            let found = {
                let host = caller.data();
                let Some(ref r) = host.rewind else {
                    return 0;
                };
                let origin = Vec3::new(ox, oy, oz);
                let direction = Vec3::new(dx, dy, dz);
                let hit = r.sweep(
                    host.seen_tick(shooter),
                    origin,
                    direction,
                    max_distance,
                    radius,
                    Some(EntityId(ignore as u32)),
                );
                match hit {
                    Some(hit) => Some((1, hit)),
                    None => r
                        .wall_distance(origin, direction, max_distance, radius.max(0.0))
                        .map(|distance| {
                            let wall = RayHit {
                                entity: EntityId(0),
                                part: 0,
                                distance,
                                point: origin + direction.normalize_or_zero() * distance,
                            };
                            (2, wall)
                        }),
                }
            };
            let Some((kind, hit)) = found else {
                return 0;
            };
            let mut bytes = [0u8; 28];
            bytes[..4].copy_from_slice(&i32::to_le_bytes(kind));
            bytes[4..].copy_from_slice(&hit_record(&hit));
            if write_guest(&mut caller, out_ptr, &bytes) {
                kind
            } else {
                0
            }
        },
    )?;

    // Writes up to `max_hits` hit records, nearest first; returns how many.
    linker.func_wrap(
        ENV,
        "host_rewind_blast",
        |mut caller: Caller<'_, HostState>,
         shooter: i32,
         x: f32,
         y: f32,
         z: f32,
         radius: f32,
         ignore: i32,
         walls_shield: i32,
         out_ptr: i32,
         max_hits: i32|
         -> i32 {
            let hits = {
                let host = caller.data();
                let Some(ref r) = host.rewind else {
                    return 0;
                };
                r.overlap(
                    host.seen_tick(shooter),
                    Vec3::new(x, y, z),
                    radius,
                    Some(EntityId(ignore as u32)),
                    walls_shield != 0,
                )
            };
            let count = hits.len().min(max_hits.max(0) as usize);
            let mut bytes: SmallVec<[u8; 256]> = SmallVec::with_capacity(count * 24);
            for h in &hits[..count] {
                bytes.extend_from_slice(&hit_record(h));
            }
            if write_guest(&mut caller, out_ptr, &bytes) {
                count as i32
            } else {
                0
            }
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_wall_box",
        |mut caller: Caller<'_, HostState>,
         x: f32,
         y: f32,
         z: f32,
         half_x: f32,
         half_y: f32,
         half_z: f32,
         qx: f32,
         qy: f32,
         qz: f32,
         qw: f32| {
            let shape = Shape::Cuboid {
                center: Vec3::ZERO,
                half: Vec3::new(half_x, half_y, half_z),
            };
            let turn = Quat::from_xyzw(qx, qy, qz, qw);
            add_wall(caller.data_mut(), shape, Vec3::new(x, y, z), turn);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_wall_sphere",
        |mut caller: Caller<'_, HostState>, x: f32, y: f32, z: f32, radius: f32| {
            let shape = Shape::Sphere {
                center: Vec3::ZERO,
                radius,
            };
            add_wall(caller.data_mut(), shape, Vec3::new(x, y, z), Quat::IDENTITY);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_wall_capsule",
        |mut caller: Caller<'_, HostState>,
         ax: f32,
         ay: f32,
         az: f32,
         bx: f32,
         by: f32,
         bz: f32,
         radius: f32| {
            let shape = Shape::Capsule {
                a: Vec3::new(ax, ay, az),
                b: Vec3::new(bx, by, bz),
                radius,
            };
            add_wall(caller.data_mut(), shape, Vec3::ZERO, Quat::IDENTITY);
        },
    )?;

    linker.func_wrap(
        ENV,
        "host_wall_clear",
        |mut caller: Caller<'_, HostState>| {
            if let Some(ref mut r) = caller.data_mut().rewind {
                r.clear_walls();
            }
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
            (&mut bytes[..]).put_vec3(snap.pos.x, snap.pos.y, snap.pos.z);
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
                let back_ticks = (host.rewind_ms(player_id) / 1000.0) * tick_rate.max(1.0);
                let target_tick = (host.tick as f32 - back_ticks).max(0.0);
                r.sample(EntityId(entity_id as u32), target_tick)
            };
            let Some(snap) = snap else {
                return 0;
            };
            let mut bytes = [0u8; 12];
            (&mut bytes[..]).put_vec3(snap.pos.x, snap.pos.y, snap.pos.z);
            i32::from(write_guest(&mut caller, out_ptr, &bytes))
        },
    )?;

    // `host_rewind_at_rtt` with the turn: x, y, z and the yaw about +Y (radians) the entity had.
    linker.func_wrap(
        ENV,
        "host_rewind_pose_at_rtt",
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
                let back_ticks = (host.rewind_ms(player_id) / 1000.0) * tick_rate.max(1.0);
                let target_tick = (host.tick as f32 - back_ticks).max(0.0);
                r.sample(EntityId(entity_id as u32), target_tick)
            };
            let Some(snap) = snap else {
                return 0;
            };
            let yaw = 2.0 * snap.rot.y.atan2(snap.rot.w);
            let mut bytes = [0u8; 16];
            (&mut bytes[..12]).put_vec3(snap.pos.x, snap.pos.y, snap.pos.z);
            bytes[12..].copy_from_slice(&yaw.to_le_bytes());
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
            if let Some((bytes, data)) = read_guest_with_store(&mut caller, ptr, len)
                && data.schema_descriptor.as_deref() != Some(bytes)
            {
                data.schema_descriptor = Some(bytes.to_vec());
                data.schema_dirty = true;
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

    linker.func_wrap(
        ENV,
        "host_auth_error",
        |mut caller: Caller<'_, HostState>, player_id: i32, code: i32, ptr: i32, len: i32| {
            let Some(bytes) = read_guest(&mut caller, ptr, len) else {
                return;
            };
            let msg = String::from_utf8_lossy(&bytes).into_owned();
            let state = caller.data_mut();
            if state.auth_errors.len() < MAX_PENDING_REQUESTS
                || state.auth_errors.contains_key(&player_id)
            {
                state.auth_errors.insert(player_id, (code, msg));
            }
        },
    )?;

    Ok(())
}
