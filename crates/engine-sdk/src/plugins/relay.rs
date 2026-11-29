//! Zero-logic relay room: tracks connected players and forwards messages/inputs to peers.

use crate::{Client, GameRoom, RoomContext};

#[derive(Default)]
pub struct RelayRoom {
    pub players: Vec<i32>,
}

impl RelayRoom {
    pub fn player_count(&self) -> usize {
        self.players.len()
    }
}

impl GameRoom for RelayRoom {
    type Options = ();

    fn on_join(&mut self, ctx: &RoomContext, client: Client, _options: ()) {
        let player_id = client.id();
        if !self.players.contains(&player_id) {
            self.players.push(player_id);
        }
        ctx.net().emit("player_joined", &player_id.to_le_bytes());
    }

    fn on_message(&mut self, ctx: &RoomContext, client: Client, msg_type: &str, payload: &[u8]) {
        let player_id = client.id();
        for &pid in &self.players {
            if pid != player_id {
                ctx.net().msg(pid, msg_type, payload);
            }
        }
    }

    fn on_input(&mut self, ctx: &RoomContext, client: Client, payload: &[u8]) {
        let player_id = client.id();
        for &pid in &self.players {
            if pid != player_id {
                ctx.net().send_fast(pid, payload);
            }
        }
    }

    fn on_leave(&mut self, ctx: &RoomContext, client: Client, _consented: bool) {
        let player_id = client.id();
        self.players.retain(|&p| p != player_id);
        ctx.net().emit("player_left", &player_id.to_le_bytes());
    }
}
