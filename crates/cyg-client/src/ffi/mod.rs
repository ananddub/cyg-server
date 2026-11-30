//! C-ABI (`extern "C"`) exports for Godot, Unity, Unreal, C/C++, and WebAssembly.
//!
//! | module | exports |
//! |---|---|
//! | `lifecycle` | buffers and creating or freeing a client |
//! | `encode` | outgoing frames |
//! | `events` | feeding packets and draining events |
//! | `query` | reading the synced state |
//! | `changes` | change batches and resynchronising |
//! | `prediction` | prediction and interpolation |
//! | `net` | the native UDP connection |
//! | `session` | joining, reconnecting and leaving |
//! | `matchmake` | matchmaking paths and seat addresses |
//! | `clock` | the server's clock and when the state is from |
//! | `smoothing` | interpolated reading of the state |
//! | `command` | numbered player commands |
//! | `predict` | predicting the player's own entity |
//!
//! `build.rs` generates the C# bindings from every file in this directory.

mod changes;
mod clock;
mod command;
mod encode;
mod events;
mod lifecycle;
mod matchmake;
#[cfg(not(target_arch = "wasm32"))]
mod net;
mod predict;
mod prediction;
mod query;
mod session;
mod smoothing;

pub use changes::*;
pub use clock::*;
pub use command::*;
pub use encode::*;
pub use events::*;
pub use lifecycle::*;
pub use matchmake::*;
#[cfg(not(target_arch = "wasm32"))]
pub use net::*;
pub use predict::*;
pub use prediction::*;
pub use query::*;
pub use session::*;
pub use smoothing::*;

use std::slice;

macro_rules! ffi_ref {
    ($ptr:expr) => {
        match unsafe { $ptr.as_ref() } {
            Some(v) => v,
            None => return,
        }
    };
    ($ptr:expr, $default:expr) => {
        match unsafe { $ptr.as_ref() } {
            Some(v) => v,
            None => return $default,
        }
    };
}

macro_rules! ffi_mut {
    ($ptr:expr) => {
        match unsafe { $ptr.as_mut() } {
            Some(v) => v,
            None => return,
        }
    };
    ($ptr:expr, $default:expr) => {
        match unsafe { $ptr.as_mut() } {
            Some(v) => v,
            None => return $default,
        }
    };
}

/// Typed getter body. `$found` is an `Option<&EntityValue>`; if it matches `$pat`, writes
/// `$val` through `$out` (null-safe) and returns `1`, otherwise `0`.
macro_rules! ffi_get {
    ($found:expr, $out:expr, $pat:pat => $val:expr) => {
        match $found {
            Some($pat) => {
                unsafe { super::set_out($out, $val) };
                1
            }
            _ => 0,
        }
    };
}

/// "Write into the caller's buffer, return its length or `-length` if too small."
/// With an `Option` (`ffi_out!(dst, cap, opt, none = value)`), `None` returns `value`.
macro_rules! ffi_out {
    ($dst:expr, $cap:expr, $bytes:expr) => {
        unsafe { super::write_out($dst, $cap, $bytes) }
    };
    ($dst:expr, $cap:expr, $opt:expr, none = $none:expr) => {
        match $opt {
            Some(bytes) => unsafe { super::write_out($dst, $cap, bytes.as_ref()) },
            None => $none,
        }
    };
}

/// Copy as many of `$ids` (`&[i32]`) as fit; with a null or empty buffer, only their number.
macro_rules! ffi_ids {
    ($out_ptr:expr, $out_cap:expr, $ids:expr) => {{
        let ids: &[i32] = $ids;
        if $out_ptr.is_null() || $out_cap <= 0 {
            ids.len() as i32
        } else {
            let count = ids.len().min($out_cap as usize);
            unsafe { std::ptr::copy_nonoverlapping(ids.as_ptr(), $out_ptr, count) };
            count as i32
        }
    }};
}

/// Return `-$min` unless the caller's buffer is at least `$min` bytes.
macro_rules! ffi_require_buf {
    ($out_ptr:expr, $out_cap:expr, $min:expr) => {
        if $out_ptr.is_null() || $out_cap < $min {
            return -$min;
        }
    };
}

pub(super) use {ffi_get, ffi_ids, ffi_mut, ffi_out, ffi_ref, ffi_require_buf};

unsafe fn read_slice<'a>(ptr: *const u8, len: i32) -> &'a [u8] {
    if ptr.is_null() || len <= 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(ptr, len as usize) }
    }
}

unsafe fn write_out(dst: *mut u8, cap: i32, src: &[u8]) -> i32 {
    if dst.is_null() || cap < src.len() as i32 {
        return -(src.len() as i32);
    }
    if !src.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len()) };
    }
    src.len() as i32
}

#[inline]
pub(super) unsafe fn read_str<'a>(ptr: *const u8, len: i32) -> Option<&'a str> {
    std::str::from_utf8(unsafe { read_slice(ptr, len) }).ok()
}

#[inline]
pub(super) unsafe fn set_out<T: Copy>(ptr: *mut T, val: T) {
    if !ptr.is_null() {
        unsafe { *ptr = val };
    }
}
