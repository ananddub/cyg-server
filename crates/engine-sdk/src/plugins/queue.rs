//! Matchmaking queue room: groups waiting players by `max_players` or `max_wait_ticks`.

use cyg_wire::bytes::BufMut as _;
use crate::{Client, GameRoom, RoomContext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPlayer {
    pub player_id: i32,
    pub rating: i32,
    pub joined_tick: i32,
}

pub struct QueueRoom {
    pub max_players: usize,
    pub max_wait_ticks: i32,
    pub max_rating_diff: i32,
    pub rating_expand_per_tick: i32,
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
            max_rating_diff: 0,
            rating_expand_per_tick: 0,
            queue: Vec::new(),
            current_tick: 0,
            matched_batches: Vec::new(),
        }
    }

    pub fn with_mmr(mut self, max_rating_diff: i32, rating_expand_per_tick: i32) -> Self {
        self.max_rating_diff = max_rating_diff.max(0);
        self.rating_expand_per_tick = rating_expand_per_tick.max(0);
        self
    }

    pub fn join_with_rating(&mut self, player_id: i32, rating: i32) {
        if !self.queue.iter().any(|q| q.player_id == player_id) {
            self.queue.push(QueuedPlayer {
                player_id,
                rating,
                joined_tick: self.current_tick,
            });
        }
    }

    /// Form matches from full groups (with optional MMR window) or timed-out waiting players.
    pub fn drain_matches(&mut self) -> Vec<Vec<i32>> {
        let mut formed = Vec::new();
        if self.max_rating_diff <= 0 {
            while self.queue.len() >= self.max_players {
                let batch: Vec<i32> = self
                    .queue
                    .drain(..self.max_players)
                    .map(|q| q.player_id)
                    .collect();
                formed.push(batch);
            }
        } else {
            let mut i = 0;
            while i < self.queue.len() && self.queue.len() >= self.max_players {
                let anchor = &self.queue[i];
                let wait = self.current_tick.saturating_sub(anchor.joined_tick);
                let allowed = self
                    .max_rating_diff
                    .saturating_add(wait.saturating_mul(self.rating_expand_per_tick));
                let mut picked = vec![i];
                for (j, cand) in self.queue.iter().enumerate() {
                    if j != i && (cand.rating - anchor.rating).abs() <= allowed {
                        picked.push(j);
                        if picked.len() == self.max_players {
                            break;
                        }
                    }
                }
                if picked.len() == self.max_players {
                    picked.sort_unstable_by(|a, b| b.cmp(a));
                    let mut batch = Vec::with_capacity(self.max_players);
                    for idx in picked {
                        batch.push(self.queue.remove(idx).player_id);
                    }
                    batch.reverse();
                    formed.push(batch);
                } else {
                    i += 1;
                }
            }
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
    type Options = ();

    fn on_join(&mut self, _ctx: &RoomContext, client: Client, _options: ()) {
        let player_id = client.id();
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
                payload.put_i32_le(pid);
            }
            for pid in batch {
                ctx.net().msg(pid, "match_ready", &payload);
            }
        }
    }

    fn on_leave(&mut self, _ctx: &RoomContext, client: Client, _consented: bool) {
        let player_id = client.id();
        self.queue.retain(|q| q.player_id != player_id);
    }
}
