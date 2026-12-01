use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::abi::{
    broadcast, emit_msg, emit_msg_except, send_msg as host_send_msg, send_to,
    set_state_stamp as host_set_state_stamp, sync_state as host_sync_state, sync_timed as host_sync_timed,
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
        let framed = crate::envelope::encode_message("broadcast", data);
        broadcast(true, &framed);
    }

    #[inline]
    pub fn broadcast_fast(&self, data: &[u8]) {
        let framed = crate::envelope::encode_message("broadcast", data);
        broadcast(false, &framed);
    }

    /// Broadcast pre-framed envelope bytes without wrapping (`TAG_STATE`, etc.).
    #[inline]
    pub fn broadcast_raw(&self, reliable: bool, data: &[u8]) {
        broadcast(reliable, data);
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
    pub fn emit_except(&self, except_pid: i32, kind: &str, data: &[u8]) {
        emit_msg_except(except_pid, kind, data);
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

    /// Send a typed enum message to one player without needing a string message kind.
    #[inline]
    pub fn send_enum<T: Serialize>(&self, pid: i32, msg: &T) {
        self.send_typed(pid, "", msg);
    }

    /// Broadcast a typed enum message to all players without needing a string message kind.
    #[inline]
    pub fn emit_enum<T: Serialize>(&self, msg: &T) {
        self.emit_typed("", msg);
    }

    /// Send a `#[derive(CygMessage)]` event to one specific client.
    #[inline]
    pub fn send_event<M: crate::CygMessage>(&self, client: crate::Client, event: &M) {
        M::register();
        self.msg(client.id(), event.event_name(), &event.encode_event_json());
    }

    /// Broadcast a `#[derive(CygMessage)]` event to all clients except `except`.
    #[inline]
    pub fn broadcast_except<M: crate::CygMessage>(&self, except: crate::Client, event: &M) {
        M::register();
        self.emit_except(except.id(), event.event_name(), &event.encode_event_json());
    }

    /// Send a byte-by-byte binary `#[derive(CygMessage)]` enum message to one client.
    #[inline]
    pub fn send_bin<M: crate::CygMessage>(&self, client: crate::Client, msg: &M) {
        crate::schema_registry::announce::<M>(Some(client.id()));
        self.msg(client.id(), crate::messages::BIN_MSG_KIND, &msg.encode_bin());
    }

    /// Broadcast a byte-by-byte binary `#[derive(CygMessage)]` enum message to all clients.
    #[inline]
    pub fn broadcast_bin<M: crate::CygMessage>(&self, msg: &M) {
        crate::schema_registry::announce::<M>(None);
        self.emit(crate::messages::BIN_MSG_KIND, &msg.encode_bin());
    }

    #[inline]
    pub fn sync(&self, state: &[u8]) {
        host_sync_state(false, state);
    }

    #[inline]
    pub fn sync_reliable(&self, state: &[u8]) {
        host_sync_state(true, state);
    }

    /// The host closes every state frame with the server tick and time
    /// (`OP_TIME`) so clients get `stateTime`/`onTimedState` and stamped
    /// interpolation. Pass `false` for rooms whose `sync*` bytes are not an
    /// op-stream (opaque payloads); default is on.
    #[inline]
    pub fn set_state_stamp(&self, on: bool) {
        host_set_state_stamp(on);
    }

    #[inline]
    pub fn sync_timed(&self, pid: i32, s_now_ms: u32, input_seq: u32, reliable: bool, state: &[u8]) {
        host_sync_timed(pid, s_now_ms, input_seq, reliable, state);
    }

    /// Stamp a timed state frame with the host's current `clock_ms()` automatically.
    #[inline]
    pub fn sync_timed_now(&self, pid: i32, input_seq: u32, reliable: bool, state: &[u8]) {
        host_sync_timed(pid, crate::abi::clock_ms() as u32, input_seq, reliable, state);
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

    /// Zero-copy unaligned read of a `bytemuck::Pod` input/command struct from raw bytes.
    #[inline]
    pub fn decode_pod<T: bytemuck::AnyBitPattern>(&self, data: &[u8]) -> Option<T> {
        let size = core::mem::size_of::<T>();
        (data.len() >= size).then(|| bytemuck::pod_read_unaligned(&data[..size]))
    }

    /// Zero-alloc send of a `bytemuck::NoUninit` struct directly from its stack bytes.
    #[inline]
    pub fn send_pod<T: bytemuck::NoUninit>(&self, pid: i32, reliable: bool, val: &T) {
        send_to(pid, reliable, bytemuck::bytes_of(val));
    }

    /// Zero-alloc broadcast of a `bytemuck::NoUninit` struct directly from its stack bytes.
    #[inline]
    pub fn broadcast_pod<T: bytemuck::NoUninit>(&self, reliable: bool, val: &T) {
        broadcast(reliable, bytemuck::bytes_of(val));
    }
}
