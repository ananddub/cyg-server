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

pub(super) use {ffi_mut, ffi_ref};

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
