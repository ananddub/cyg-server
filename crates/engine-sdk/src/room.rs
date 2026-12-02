//! Authoritative room lifecycle trait (`GameRoom`).

use core::fmt;
use serde::de::DeserializeOwned;

use crate::client::Client;
use crate::clock::TimerId;
use crate::ctx::RoomContext;
use crate::plugins::PluginSet;

/// Error returned by [`GameRoom::on_auth`] to reject a player join with a reason and code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthError {
    pub code: i32,
    pub message: String,
}

impl AuthError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            code: 403,
            message: message.into(),
        }
    }

    pub fn with_code(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "auth rejected ({}): {}", self.code, self.message)
    }
}

impl std::error::Error for AuthError {}

impl From<&str> for AuthError {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl From<String> for AuthError {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

/// Hidden bridge trait implemented by `#[derive(AutoSync)]` so `#[game_room]`
/// can automatically call `snapshot_all` / `sync_all` via autoref specialization.
#[doc(hidden)]
pub trait AutoSyncRoom {
    fn __cyg_auto_snapshot(&self, ctx: &RoomContext, client: Client);
    fn __cyg_auto_sync(&mut self, ctx: &RoomContext);
    /// Number the `#[sync]` fields' entity ids (see [`crate::EntityBinder`]); called once on room creation.
    fn __cyg_bind_ids(&mut self);
}

/// Authoritative room lifecycle trait implemented by guest game modules.
pub trait GameRoom: Default + 'static {
    /// Typed join options deserialized from the client's matchmaking payload.
    /// Use `()` if the room does not require structured join options.
    type Options: DeserializeOwned + Default + 'static;

    fn plugins(&mut self) -> Option<&mut PluginSet> {
        None
    }
    fn on_create(&mut self, _ctx: &RoomContext) {}
    /// Return `Err(AuthError)` to refuse the player; runs before `on_join`.
    fn on_auth(
        &mut self,
        _ctx: &RoomContext,
        _client: Client,
        _options: &Self::Options,
    ) -> Result<(), AuthError> {
        Ok(())
    }
    /// Reply to [`RoomContext::webhook`]; `status` is `0` if none arrived.
    fn on_webhook(&mut self, _ctx: &RoomContext, _request_id: i32, _status: i32, _body: &[u8]) {}
    /// Catch-all for backend WebSocket events (unknown event or payload decode failure).
    fn on_backend_event(&mut self, _ctx: &RoomContext, _event: &str, _data: &[u8]) {}
    fn on_join(&mut self, _ctx: &RoomContext, _client: Client, _options: Self::Options) {}
    /// Fixed-step simulation (also exported as `cyg_predict_step`); runs before `on_tick`.
    fn on_step(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {}
    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {}
    /// Called when a timer scheduled via [`ClockCtx::after`](crate::ClockCtx::after) or
    /// [`ClockCtx::every`](crate::ClockCtx::every) fires.
    fn on_timer(&mut self, _ctx: &RoomContext, _timer: TimerId) {}
    /// Optional Colyseus-style post-tick auto-sync hook invoked after `on_tick`.
    fn auto_sync(&mut self, _ctx: &RoomContext) {}
    fn on_message(
        &mut self,
        _ctx: &RoomContext,
        _client: Client,
        _msg_type: &str,
        _payload: &[u8],
    ) {
    }
    fn on_input(&mut self, _ctx: &RoomContext, _client: Client, _payload: &[u8]) {}
    /// One numbered command of a player, at most one a tick unless they are
    /// catching up. By default it is treated as an input.
    fn on_command(&mut self, ctx: &RoomContext, client: Client, _number: u32, command: &[u8]) {
        self.on_input(ctx, client, command);
    }
    /// The player's connection was lost. Call
    /// [`Client::allow_reconnection`] here to hold the seat.
    fn on_drop(&mut self, _ctx: &RoomContext, _client: Client) {}
    fn on_reconnect(&mut self, _ctx: &RoomContext, _client: Client) {}
    fn on_leave(&mut self, _ctx: &RoomContext, _client: Client, _consented: bool) {}
    fn on_dispose(&mut self, _ctx: &RoomContext) {}
}
