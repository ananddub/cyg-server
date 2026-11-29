//! Live room-browser lobby: tracks active public rooms and notifies subscribers on updates.

use crate::{Client, GameRoom, RoomContext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobbyListing {
    pub room_id: String,
    pub players: u32,
    pub max_players: u32,
}

#[derive(Default)]
pub struct LobbyRoom {
    pub listings: Vec<LobbyListing>,
    pub subscribers: Vec<i32>,
}

impl LobbyRoom {
    pub fn upsert_room(&mut self, room_id: impl Into<String>, players: u32, max_players: u32) {
        let room_id = room_id.into();
        if let Some(existing) = self.listings.iter_mut().find(|r| r.room_id == room_id) {
            existing.players = players;
            existing.max_players = max_players;
        } else {
            self.listings.push(LobbyListing {
                room_id,
                players,
                max_players,
            });
        }
    }

    pub fn remove_room(&mut self, room_id: &str) -> bool {
        let before = self.listings.len();
        self.listings.retain(|r| r.room_id != room_id);
        self.listings.len() != before
    }

    pub fn encode_listings(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.listings.len() as u32).to_le_bytes());
        for r in &self.listings {
            let id = r.room_id.as_bytes();
            out.extend_from_slice(&(id.len() as u16).to_le_bytes());
            out.extend_from_slice(id);
            out.extend_from_slice(&r.players.to_le_bytes());
            out.extend_from_slice(&r.max_players.to_le_bytes());
        }
        out
    }
}

impl GameRoom for LobbyRoom {
    type Options = ();

    fn on_join(&mut self, _ctx: &RoomContext, client: Client, _options: ()) {
        let player_id = client.id();
        if !self.subscribers.contains(&player_id) {
            self.subscribers.push(player_id);
        }
        client.send_raw("rooms", &self.encode_listings());
    }

    fn on_leave(&mut self, _ctx: &RoomContext, client: Client, _consented: bool) {
        let player_id = client.id();
        self.subscribers.retain(|&p| p != player_id);
    }
}
