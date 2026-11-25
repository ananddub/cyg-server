use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::bindings::cyg::game::host::{broadcast, send_to};
use crate::envelope::{encode_message, encode_state};

#[derive(Debug, Clone, Copy, Default)]
pub struct NetCtx;

impl NetCtx {
    #[inline]
    pub fn send(&self, pid: i32, data: &[u8]) {
        send_to(pid, true, data);
    }

    #[inline]
    pub fn send_fast(&self, pid: i32, data: &[u8]) {
        send_to(pid, false, data);
    }

    #[inline]
    pub fn broadcast(&self, data: &[u8]) {
        broadcast(true, data);
    }

    #[inline]
    pub fn broadcast_fast(&self, data: &[u8]) {
        broadcast(false, data);
    }

    #[inline]
    pub fn msg(&self, pid: i32, kind: &str, data: &[u8]) {
        send_to(pid, true, &encode_message(kind, data));
    }

    #[inline]
    pub fn emit(&self, kind: &str, data: &[u8]) {
        broadcast(true, &encode_message(kind, data));
    }

    #[inline]
    pub fn send_typed<T: Serialize>(&self, pid: i32, kind: &str, val: &T) {
        if let Ok(bytes) = postcard::to_allocvec(val) {
            self.msg(pid, kind, &bytes);
        }
    }

    #[inline]
    pub fn emit_typed<T: Serialize>(&self, kind: &str, val: &T) {
        if let Ok(bytes) = postcard::to_allocvec(val) {
            self.emit(kind, &bytes);
        }
    }

    #[inline]
    pub fn sync(&self, state: &[u8]) {
        broadcast(false, &encode_state(state));
    }

    #[inline]
    pub fn sync_typed<T: Serialize>(&self, state: &T) {
        if let Ok(bytes) = postcard::to_allocvec(state) {
            self.sync(&bytes);
        }
    }

    #[inline]
    pub fn sync_to(&self, pid: i32, reliable: bool, state: &[u8]) {
        send_to(pid, reliable, &encode_state(state));
    }

    #[inline]
    pub fn decode<T: DeserializeOwned>(&self, data: &[u8]) -> Option<T> {
        postcard::from_bytes(data).ok()
    }
}
