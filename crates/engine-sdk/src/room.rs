//! Authoritative room lifecycle trait (`GameRoom`).

use crate::ctx::RoomContext;
use crate::plugins::PluginSet;

/// Authoritative room lifecycle trait implemented by guest game modules.
pub trait GameRoom: Default + 'static {
    fn plugins(&mut self) -> Option<&mut PluginSet> {
        None
    }
    fn on_create(&mut self, _ctx: &RoomContext) {}
    /// Return `false` to refuse the player; runs before `on_join`.
    fn on_auth(&mut self, _ctx: &RoomContext, _player_id: i32) -> bool {
        true
    }
    /// Reply to [`RoomContext::webhook`]; `status` is `0` if none arrived.
    fn on_webhook(&mut self, _ctx: &RoomContext, _request_id: i32, _status: i32, _body: &[u8]) {}
    fn on_join(&mut self, _ctx: &RoomContext, _player_id: i32) {}
    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {}
    /// Optional Colyseus-style post-tick auto-sync hook invoked after `on_tick`.
    fn auto_sync(&mut self, _ctx: &RoomContext) {}
    fn on_message(
        &mut self,
        _ctx: &RoomContext,
        _player_id: i32,
        _msg_type: &str,
        _payload: &[u8],
    ) {
    }
    fn on_input(&mut self, _ctx: &RoomContext, _player_id: i32, _payload: &[u8]) {}
    /// One numbered command of a player, at most one a tick unless they are
    /// catching up. By default it is treated as an input.
    fn on_command(&mut self, ctx: &RoomContext, player_id: i32, _number: u32, command: &[u8]) {
        self.on_input(ctx, player_id, command);
    }
    /// The player's connection was lost. Call
    /// [`RoomContext::allow_reconnection`] here to hold the seat.
    fn on_drop(&mut self, _ctx: &RoomContext, _player_id: i32) {}
    fn on_reconnect(&mut self, _ctx: &RoomContext, _player_id: i32) {}
    fn on_leave(&mut self, _ctx: &RoomContext, _player_id: i32) {}
    fn on_dispose(&mut self, _ctx: &RoomContext) {}
}
