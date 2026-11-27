//! Matchmaking addresses (see the `matchmake` module). Each function writes UTF-8
//! into `out_ptr` and returns its length, `-length` if the buffer is too small, or
//! [`MATCHMAKE_INVALID`] if there is no answer for these arguments.

use super::{read_slice, write_out};
use crate::matchmake;

pub const MATCHMAKE_INVALID: i32 = i32::MIN;

unsafe fn read_str<'a>(ptr: *const u8, len: i32) -> Option<&'a str> {
    std::str::from_utf8(unsafe { read_slice(ptr, len) }).ok()
}

unsafe fn answer(out_ptr: *mut u8, out_cap: i32, text: Option<String>) -> i32 {
    match text {
        Some(text) => unsafe { write_out(out_ptr, out_cap, text.as_bytes()) },
        None => MATCHMAKE_INVALID,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_matchmake_path(
    method_ptr: *const u8,
    method_len: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let method = unsafe { read_str(method_ptr, method_len) };
    let name = unsafe { read_str(name_ptr, name_len) };
    let path = method
        .zip(name)
        .and_then(|(method, name)| matchmake::matchmake_path(method, name));
    unsafe { answer(out_ptr, out_cap, path) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_rooms_path(
    type_ptr: *const u8,
    type_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let path = unsafe { read_str(type_ptr, type_len) }.map(matchmake::rooms_path);
    unsafe { answer(out_ptr, out_cap, path) }
}

/// A `port` of `0` and empty strings leave the corresponding part of `base`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_seat_url(
    base_ptr: *const u8,
    base_len: i32,
    port: u32,
    path_ptr: *const u8,
    path_len: i32,
    token_ptr: *const u8,
    token_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let url = unsafe {
        read_str(base_ptr, base_len)
            .zip(u16::try_from(port).ok())
            .zip(read_str(path_ptr, path_len))
            .zip(read_str(token_ptr, token_len))
    }
    .and_then(|(((base, port), path), token)| matchmake::seat_url(base, port, path, token));
    unsafe { answer(out_ptr, out_cap, url) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_reconnect_room_id(
    token_ptr: *const u8,
    token_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let id = unsafe { read_str(token_ptr, token_len) }.and_then(matchmake::reconnect_room_id);
    unsafe { answer(out_ptr, out_cap, id) }
}
