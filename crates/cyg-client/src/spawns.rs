//! Optimistic predicted-spawn store (`PredictedSpawns`).
//!
//! Uses `slotmap` for ABA-safe generational slot storage, `bitflags` for compact
//! per-spawn state, and `glam::Vec3` for SIMD-friendly kinematic integration.

use std::collections::VecDeque;

use bitflags::bitflags;
use glam::Vec3;
use rustc_hash::FxHashMap;
use slotmap::{SlotMap, new_key_type};

/// Maximum active predicted/correlated spawn entries retained at once.
pub const MAX_PENDING_SPAWNS: usize = 256;
/// Minimum mispredict TTL in milliseconds before an unconfirmed spawn expires.
pub const MIN_SPAWN_TTL_MS: f64 = 250.0;

new_key_type! {
    /// Generational key for a predicted spawn inside `SlotMap`.
    pub struct SpawnKey;
}

bitflags! {
    /// Compact 1-byte bitflags for predicted spawn state.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SpawnFlags: u8 {
        const CONFIRMED = 1 << 0;
        const KINEMATIC = 1 << 1;
    }
}

/// Compute dynamic mispredict TTL from smoothed RTT: `max(2 * rtt + 100ms, min_ms)`.
#[inline]
pub(crate) fn rtt_ttl_ms(rtt_ms: Option<f64>, min_ms: f64) -> f64 {
    rtt_ms.map_or(min_ms, |rtt| (rtt.max(0.0) * 2.0 + 100.0).max(min_ms))
}

/// Single optimistic spawn entry tracked across its local -> server lifecycle.
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnEntry {
    pub local_id: u32,
    pub kind: u16,
    pub flags: SpawnFlags,
    pub token: u64,
    pub spawned_at_ms: f64,
    pub ttl_ms: f64,
    pub pos: Vec3,
    pub vel: Vec3,
    pub server_entity_id: Option<i32>,
    pub input_lead_ms: f32,
}

impl SpawnEntry {
    #[inline]
    pub fn is_confirmed(&self) -> bool {
        self.flags.contains(SpawnFlags::CONFIRMED)
    }
}

/// Manages optimistic spawns, server entity correlation, kinematic tick, and TTL pruning.
#[derive(Debug, Default)]
pub struct SpawnStore {
    next_local_id: u32,
    slots: SlotMap<SpawnKey, SpawnEntry>,
    order: VecDeque<SpawnKey>,
    local_to_key: FxHashMap<u32, SpawnKey>,
    server_to_key: FxHashMap<i32, SpawnKey>,
}

impl SpawnStore {
    pub fn new() -> Self {
        Self {
            next_local_id: 1,
            slots: SlotMap::with_key(),
            order: VecDeque::new(),
            local_to_key: FxHashMap::default(),
            server_to_key: FxHashMap::default(),
        }
    }

    /// Register a new optimistic local spawn and return its stable `local_id`.
    pub fn spawn(
        &mut self,
        kind: u16,
        token: u64,
        now_ms: f64,
        rtt_ms: Option<f64>,
        pos: [f32; 3],
        vel: [f32; 3],
    ) -> u32 {
        while self.slots.len() >= MAX_PENDING_SPAWNS {
            let Some(oldest_key) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.slots.remove(oldest_key) {
                self.local_to_key.remove(&evicted.local_id);
                if let Some(sid) = evicted.server_entity_id {
                    self.server_to_key.remove(&sid);
                }
            }
        }
        let local_id = self.next_local_id.max(1);
        self.next_local_id = local_id.wrapping_add(1).max(1);
        let ttl_ms = rtt_ttl_ms(rtt_ms, MIN_SPAWN_TTL_MS);
        let vel_vec = Vec3::from_array(vel);
        let flags = if vel_vec.length_squared() > 0.0 {
            SpawnFlags::KINEMATIC
        } else {
            SpawnFlags::empty()
        };
        let key = self.slots.insert(SpawnEntry {
            local_id,
            kind,
            flags,
            token,
            spawned_at_ms: now_ms,
            ttl_ms,
            pos: Vec3::from_array(pos),
            vel: vel_vec,
            server_entity_id: None,
            input_lead_ms: 0.0,
        });
        self.order.push_back(key);
        self.local_to_key.insert(local_id, key);
        local_id
    }

    /// Correlate an incoming server entity with the oldest unconfirmed spawn (FIFO),
    /// optionally filtering by `kind`.
    pub fn confirm_fifo(
        &mut self,
        kind: Option<u16>,
        server_entity_id: i32,
        server_born_ms: Option<f64>,
    ) -> Option<u32> {
        if let Some(&key) = self.server_to_key.get(&server_entity_id)
            && let Some(entry) = self.slots.get(key)
        {
            return Some(entry.local_id);
        }
        let key = self.order.iter().copied().find(|&k| {
            self.slots
                .get(k)
                .is_some_and(|e| !e.is_confirmed() && kind.is_none_or(|want| e.kind == want))
        })?;
        self.bind_entry(key, server_entity_id, server_born_ms)
    }

    /// Correlate an incoming server entity with an unconfirmed spawn matching `token`.
    pub fn confirm_by_token(
        &mut self,
        token: u64,
        server_entity_id: i32,
        server_born_ms: Option<f64>,
    ) -> Option<u32> {
        if let Some(&key) = self.server_to_key.get(&server_entity_id)
            && let Some(entry) = self.slots.get(key)
        {
            return Some(entry.local_id);
        }
        let key = self.order.iter().copied().find(|&k| {
            self.slots
                .get(k)
                .is_some_and(|e| !e.is_confirmed() && e.token == token)
        })?;
        self.bind_entry(key, server_entity_id, server_born_ms)
    }

    fn bind_entry(
        &mut self,
        key: SpawnKey,
        server_entity_id: i32,
        server_born_ms: Option<f64>,
    ) -> Option<u32> {
        let entry = self.slots.get_mut(key)?;
        entry.flags.insert(SpawnFlags::CONFIRMED);
        entry.server_entity_id = Some(server_entity_id);
        if let Some(born) = server_born_ms {
            entry.input_lead_ms = (born - entry.spawned_at_ms) as f32;
        }
        self.server_to_key.insert(server_entity_id, key);
        Some(entry.local_id)
    }

    /// Remove a correlated spawn when the server destroys the authoritative entity.
    pub fn on_server_removed(&mut self, server_entity_id: i32) -> Option<u32> {
        let key = self.server_to_key.remove(&server_entity_id)?;
        let entry = self.slots.remove(key)?;
        self.local_to_key.remove(&entry.local_id);
        Some(entry.local_id)
    }

    /// Advance unconfirmed spawns kinematically and prune expired mispredicts.
    pub fn tick(&mut self, now_ms: f64, dt_sec: f32, rejected_out: &mut Vec<u32>) {
        let dt = dt_sec.max(0.0);
        let slots = &mut self.slots;
        let local_to_key = &mut self.local_to_key;
        self.order.retain(|&key| {
            let Some(entry) = slots.get_mut(key) else {
                return false;
            };
            if !entry.is_confirmed() && (now_ms - entry.spawned_at_ms) >= entry.ttl_ms {
                let local_id = entry.local_id;
                slots.remove(key);
                local_to_key.remove(&local_id);
                rejected_out.push(local_id);
                return false;
            }
            if !entry.is_confirmed() && dt > 0.0 && entry.flags.contains(SpawnFlags::KINEMATIC) {
                entry.pos += entry.vel * dt;
            }
            true
        });
    }

    pub fn get(&self, local_id: u32) -> Option<&SpawnEntry> {
        let key = *self.local_to_key.get(&local_id)?;
        self.slots.get(key)
    }

    pub fn get_by_server(&self, server_entity_id: i32) -> Option<&SpawnEntry> {
        let key = *self.server_to_key.get(&server_entity_id)?;
        self.slots.get(key)
    }

    pub fn pending_count(&self) -> usize {
        self.slots.values().filter(|e| !e.is_confirmed()).count()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.slots.clear();
        self.local_to_key.clear();
        self.server_to_key.clear();
    }
}
