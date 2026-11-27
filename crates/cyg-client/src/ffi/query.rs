//! Reading the synced state.

use super::{read_slice, write_out};
use crate::core::{ClientState, EntityValue};

unsafe fn lookup_field<'a>(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
) -> Option<&'a EntityValue> {
    let st = unsafe { ptr.as_ref() }?;
    let name = std::str::from_utf8(unsafe { read_slice(name_ptr, name_len) }).ok()?;
    st.get_field(entity_id, name)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_f32(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_val: *mut f32,
) -> i32 {
    if let Some(EntityValue::F32(v)) = unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) } {
        if !out_val.is_null() {
            unsafe { *out_val = *v };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_i32(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_val: *mut i32,
) -> i32 {
    if let Some(EntityValue::I32(v)) = unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) } {
        if !out_val.is_null() {
            unsafe { *out_val = *v };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_bool(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_val: *mut i32,
) -> i32 {
    if let Some(EntityValue::Bool(v)) = unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) }
    {
        if !out_val.is_null() {
            unsafe { *out_val = i32::from(*v) };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_str(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(EntityValue::Str(s)) = (unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) })
    else {
        return -1;
    };
    unsafe { write_out(out_ptr, out_cap, s.as_bytes()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_entity_ids(
    ptr: *const ClientState,
    out_ptr: *mut i32,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    let ids = st.entity_ids();
    if out_ptr.is_null() || out_cap <= 0 {
        return ids.len() as i32;
    }
    let count = ids.len().min(out_cap as usize);
    unsafe { std::ptr::copy_nonoverlapping(ids.as_ptr(), out_ptr, count) };
    count as i32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_schema_desc(
    ptr: *const ClientState,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return -1;
    };
    let mut parts: Vec<String> = st
        .schema_fields()
        .into_iter()
        .map(|(id, kind, name)| format!("{id}:{kind}:{name}"))
        .collect();
    parts.sort();
    let s = parts.join(",");
    unsafe { write_out(out_ptr, out_cap, s.as_bytes()) }
}

/// `1` while every reliable packet is deliverable, `0` once the link is broken.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_link_ok(ptr: *const ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    i32::from(!st.link.is_broken())
}

/// Entity id of the root state object, or `0` if the room has none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_root(ptr: *const ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    st.root().unwrap_or(0)
}

/// Ids of all synced collections; with a null buffer, only their number.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_collection_ids(
    ptr: *const ClientState,
    out_ptr: *mut i32,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    let ids = st.collection_ids();
    if out_ptr.is_null() || out_cap <= 0 {
        return ids.len() as i32;
    }
    let count = ids.len().min(out_cap as usize);
    unsafe { std::ptr::copy_nonoverlapping(ids.as_ptr(), out_ptr, count) };
    count as i32
}

/// See `ClientState::dump_entity`. Returns the length, `-length` if the buffer is
/// too small, or `0` if the entity does not exist.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_dump_entity(
    ptr: *const ClientState,
    entity_id: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    match unsafe { ptr.as_ref() }.and_then(|st| st.dump_entity(entity_id)) {
        Some(bytes) => unsafe { write_out(out_ptr, out_cap, &bytes) },
        None => 0,
    }
}

/// See `ClientState::dump_collection`; return values as `cyg_client_dump_entity`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_dump_collection(
    ptr: *const ClientState,
    id: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    match unsafe { ptr.as_ref() }.and_then(|st| st.dump_collection(id)) {
        Some(bytes) => unsafe { write_out(out_ptr, out_cap, &bytes) },
        None => 0,
    }
}
