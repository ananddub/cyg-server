use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::abi::{
    broadcast, emit_msg, send_msg as host_send_msg, send_to, sync_state as host_sync_state,
    sync_timed as host_sync_timed,
};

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
        host_send_msg(pid, kind, data);
    }

    #[inline]
    pub fn emit(&self, kind: &str, data: &[u8]) {
        emit_msg(kind, data);
    }

    #[inline]
    pub fn send_typed<T: Serialize>(&self, pid: i32, kind: &str, val: &T) {
        let mut stack = [0u8; 256];
        if let Ok(slice) = postcard::to_slice(val, &mut stack) {
            self.msg(pid, kind, slice);
        } else if let Ok(bytes) = postcard::to_allocvec(val) {
            self.msg(pid, kind, &bytes);
        }
    }

    #[inline]
    pub fn emit_typed<T: Serialize>(&self, kind: &str, val: &T) {
        let mut stack = [0u8; 256];
        if let Ok(slice) = postcard::to_slice(val, &mut stack) {
            self.emit(kind, slice);
        } else if let Ok(bytes) = postcard::to_allocvec(val) {
            self.emit(kind, &bytes);
        }
    }

    #[inline]
    pub fn sync(&self, state: &[u8]) {
        host_sync_state(false, state);
    }

    #[inline]
    pub fn sync_reliable(&self, state: &[u8]) {
        host_sync_state(true, state);
    }

    #[inline]
    pub fn sync_timed(&self, pid: i32, s_now_ms: u32, input_seq: u32, reliable: bool, state: &[u8]) {
        host_sync_timed(pid, s_now_ms, input_seq, reliable, state);
    }

    #[inline]
    pub fn sync_typed<T: Serialize>(&self, state: &T) {
        let mut stack = [0u8; 256];
        if let Ok(slice) = postcard::to_slice(state, &mut stack) {
            self.sync(slice);
        } else if let Ok(bytes) = postcard::to_allocvec(state) {
            self.sync(&bytes);
        }
    }

    #[inline]
    pub fn sync_to(&self, pid: i32, reliable: bool, state: &[u8]) {
        let mut buf = smallvec::SmallVec::<[u8; 256]>::with_capacity(1 + state.len());
        buf.push(crate::envelope::TAG_STATE);
        buf.extend_from_slice(state);
        send_to(pid, reliable, &buf);
    }

    #[inline]
    pub fn decode<T: DeserializeOwned>(&self, data: &[u8]) -> Option<T> {
        postcard::from_bytes(data).ok()
    }
}
