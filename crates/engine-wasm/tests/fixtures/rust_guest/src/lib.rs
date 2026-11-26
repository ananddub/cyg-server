//! Minimal Rust room used by `engine-wasm` tests.

use engine_sdk::{GameRoom, RoomContext, export_game_room};

#[derive(Default)]
struct Room;

impl GameRoom for Room {
    fn on_drop(&mut self, ctx: &RoomContext, player_id: i32) {
        ctx.allow_reconnection(player_id, 15);
    }

    fn on_input(&mut self, ctx: &RoomContext, _player_id: i32, payload: &[u8]) {
        ctx.net().broadcast(payload);
        // Exercises the random import.
        let _ = ctx.rand();
    }
}

export_game_room!(Room);
