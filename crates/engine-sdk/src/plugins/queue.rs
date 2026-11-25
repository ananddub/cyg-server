//! Matchmaking queue room: groups waiting players by `max_players` or `max_wait_ticks`.

use crate::{GameRoom, RoomContext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPlayer {
    pub player_id: i32,
    pub rating: i32,
    pub joined_tick: i32,
}

pub struct QueueRoom {
    pub max_players: usize,
    pub max_wait_ticks: i32,
    pub queue: Vec<QueuedPlayer>,
    pub current_tick: i32,
    pub matched_batches: Vec<Vec<i32>>,
}

impl Default for QueueRoom {
    fn default() -> Self {
        Self::new(2, 1280)
    }
}

impl QueueRoom {
    pub fn new(max_players: usize, max_wait_ticks: i32) -> Self {
        Self {
            max_players: max_players.max(2),
            max_wait_ticks: max_wait_ticks.max(1),
            queue: Vec::new(),
            current_tick: 0,
            matched_batches: Vec::new(),
        }
    }

    /// Form matches from full groups or timed-out waiting players. Returns newly matched groups.
    pub fn drain_matches(&mut self) -> Vec<Vec<i32>> {
        let mut formed = Vec::new();
        while self.queue.len() >= self.max_players {
            let batch: Vec<i32> = self
                .queue
                .drain(..self.max_players)
                .map(|q| q.player_id)
                .collect();
            formed.push(batch);
        }
        if !self.queue.is_empty()
            && self.current_tick.saturating_sub(self.queue[0].joined_tick) >= self.max_wait_ticks
        {
            let batch: Vec<i32> = self.queue.drain(..).map(|q| q.player_id).collect();
            formed.push(batch);
        }
        self.matched_batches.extend(formed.iter().cloned());
        formed
    }
}

impl GameRoom for QueueRoom {
    fn on_join(&mut self, _ctx: &RoomContext, player_id: i32) {
        if !self.queue.iter().any(|q| q.player_id == player_id) {
            self.queue.push(QueuedPlayer {
                player_id,
                rating: 1000,
                joined_tick: self.current_tick,
            });
        }
    }

    fn on_tick(&mut self, ctx: &RoomContext, tick: i32, _dt: f32) {
        self.current_tick = tick;
        for batch in self.drain_matches() {
            let mut payload = Vec::with_capacity(batch.len() * 4);
            for &pid in &batch {
                payload.extend_from_slice(&pid.to_le_bytes());
            }
            for pid in batch {
                ctx.net().msg(pid, "match_ready", &payload);
            }
        }
    }

    fn on_leave(&mut self, _ctx: &RoomContext, player_id: i32) {
        self.queue.retain(|q| q.player_id != player_id);
    }
}
