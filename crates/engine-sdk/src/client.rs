//! Lightweight `Copy` client handle exposing JWT auth claims, join options, RTT, and messaging.

use core::any::TypeId;
use serde::{Deserialize, Deserializer, Serialize};
use serde::de::DeserializeOwned;

use crate::abi::{OptionScope, option};
use crate::ctx::RoomContext;

/// Typed wrapper around the JSON join payload passed to `GameRoom::on_join`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinOptions(String);

impl<'de> Deserialize<'de> for JoinOptions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(Self(value.to_string()))
    }
}

/// Parse `Client::join_options_json` into `T`, returning `Err` on invalid JSON/schema
/// (rather than silently falling back to `Default`).
#[doc(hidden)]
pub fn parse_join_options<T: DeserializeOwned + Default + 'static>(
    client: Client,
) -> Result<T, String> {
    if TypeId::of::<T>() == TypeId::of::<()>() {
        return Ok(T::default());
    }
    let Some(raw) = client.join_options_json() else {
        return Ok(T::default());
    };
    if raw.trim().is_empty() {
        return Ok(T::default());
    }
    serde_json::from_str::<T>(&raw).map_err(|e| format!("invalid join options: {e}"))
}

impl JoinOptions {
    #[inline]
    pub fn from_raw(json: impl Into<String>) -> Self {
        Self(json.into())
    }

    #[inline]
    pub fn from_client(client: Client) -> Self {
        Self(client.join_options_json().unwrap_or_default())
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }

    /// Deserialize the join payload into a custom struct `T`.
    #[inline]
    pub fn try_parse<T: DeserializeOwned>(&self) -> Option<T> {
        if self.0.trim().is_empty() {
            return None;
        }
        serde_json::from_str(&self.0).ok()
    }

    /// Deserialize the join payload into `T`, falling back to `T::default()` if absent/invalid.
    #[inline]
    pub fn parse<T: DeserializeOwned + Default>(&self) -> T {
        self.try_parse().unwrap_or_default()
    }
}

/// Zero-overhead handle for a connected player (`4`-byte `Copy` wrapper around `player_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Client {
    id: i32,
}

impl Client {
    #[inline]
    pub const fn new(id: i32) -> Self {
        Self { id }
    }

    /// Numeric player id within this room.
    #[inline]
    pub const fn id(self) -> i32 {
        self.id
    }

    /// Read one verified JWT / identity claim (e.g. `"sub"`, `"name"`, `"role"`).
    #[inline]
    pub fn auth(self, key: &str) -> Option<String> {
        option(OptionScope::Auth, self.id, key)
    }

    /// Read one verified JWT / identity claim parsed as `T` (e.g. `i64`, `u32`, `bool`).
    #[inline]
    pub fn auth_as<T: core::str::FromStr>(self, key: &str) -> Option<T> {
        self.auth(key)?.parse().ok()
    }

    /// Read all verified JWT / identity claims as a raw JSON string.
    #[inline]
    pub fn auth_json(self) -> Option<String> {
        option(OptionScope::Auth, self.id, "")
    }

    /// Deserialize all verified JWT / identity claims into a typed struct `T`.
    #[inline]
    pub fn auth_claims<T: DeserializeOwned>(self) -> Option<T> {
        serde_json::from_str(&self.auth_json()?).ok()
    }

    /// Read one join option sent by the client during matchmaking.
    #[inline]
    pub fn join_option(self, key: &str) -> Option<String> {
        option(OptionScope::Join, self.id, key)
    }

    /// Read one join option parsed as `T` (e.g. `u32`, `i32`, `bool`, `f32`).
    #[inline]
    pub fn join_option_as<T: core::str::FromStr>(self, key: &str) -> Option<T> {
        self.join_option(key)?.parse().ok()
    }

    /// Read all join options as a raw JSON string.
    #[inline]
    pub fn join_options_json(self) -> Option<String> {
        option(OptionScope::Join, self.id, "")
    }

    /// Latest measured round-trip time in milliseconds.
    #[inline]
    pub fn rtt(self) -> f32 {
        RoomContext.rtt(self.id)
    }

    /// Latest measured jitter in milliseconds.
    #[inline]
    pub fn jitter(self) -> f32 {
        RoomContext.jitter(self.id)
    }

    /// Override interpolation view delay (ms) used for lag compensation.
    #[inline]
    pub fn set_view_delay(self, delay_ms: f32) {
        RoomContext.set_view_delay(self.id, delay_ms);
    }

    /// Send a byte-by-byte binary `#[derive(CygMessage)]` message to this client.
    #[inline]
    pub fn send<M: crate::CygMessage>(self, msg: &M) {
        RoomContext.net().send_bin(self, msg);
    }

    /// Send a named `#[derive(CygMessage)]` event to this client.
    #[inline]
    pub fn send_event<M: crate::CygMessage>(self, event: &M) {
        RoomContext.net().send_event(self, event);
    }

    /// Send a named reliable raw-payload message to this client.
    #[inline]
    pub fn send_raw(self, kind: &str, data: &[u8]) {
        RoomContext.net().msg(self.id, kind, data);
    }

    /// Send a `postcard`-serialized typed message to this client (zero-alloc <= 256B).
    #[inline]
    pub fn send_typed<T: Serialize>(self, kind: &str, val: &T) {
        RoomContext.net().send_typed(self.id, kind, val);
    }

    /// Send a typed enum message to this client without needing a string message kind.
    #[inline]
    pub fn send_enum<T: Serialize>(self, msg: &T) {
        RoomContext.net().send_enum(self.id, msg);
    }

    /// Send a byte-by-byte binary `#[derive(CygMessage)]` enum message to this client.
    #[inline]
    pub fn send_bin<M: crate::CygMessage>(self, msg: &M) {
        RoomContext.net().send_bin(self, msg);
    }

    /// Send a raw `bytemuck::NoUninit` struct to this client (zero-alloc).
    #[inline]
    pub fn send_pod<T: bytemuck::NoUninit>(self, reliable: bool, val: &T) {
        RoomContext.net().send_pod(self.id, reliable, val);
    }

    /// Send raw unframed bytes to this client.
    #[inline]
    pub fn send_raw_bytes(self, reliable: bool, data: &[u8]) {
        crate::abi::send_to(self.id, reliable, data);
    }

    /// Disconnect this client from the room.
    #[inline]
    pub fn kick(self) {
        RoomContext.kick(self.id);
    }

    /// Hold this client's seat for `seconds` on disconnect (call from `on_drop`).
    #[inline]
    pub fn allow_reconnection(self, seconds: i32) {
        RoomContext.allow_reconnection(self.id, seconds);
    }
}

impl From<i32> for Client {
    #[inline]
    fn from(id: i32) -> Self {
        Self { id }
    }
}

impl From<Client> for i32 {
    #[inline]
    fn from(c: Client) -> Self {
        c.id
    }
}
