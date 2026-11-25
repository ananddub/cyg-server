//! Concurrent room registry, seat reservations, hibernation, and idle reaping (`scc::HashMap` + `FxBuildHasher`).

use std::sync::atomic::{AtomicUsize, Ordering};

use engine_bus::RoomPhase;
use engine_config::LifecycleConfig;
use rustc_hash::FxBuildHasher;
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::error::ManagerError;

pub type RoomId = SmolStr;

#[derive(Debug, Clone)]
pub struct RoomSummary {
    pub id: RoomId,
    pub variant: SmolStr,
    pub connected: u32,
    pub max_clients: u32,
    pub locked: bool,
}

#[derive(Debug, Clone)]
pub struct RoomMeta {
    pub id: RoomId,
    pub variant: SmolStr,
    pub phase: RoomPhase,
    pub max_clients: u32,
    pub connected: u32,
    pub reserved_seats: u32,
    pub created_ms: u64,
    pub last_active_ms: u64,
    pub persistent: bool,
    pub locked: bool,
    pub hibernated_snapshot: Option<Vec<u8>>,
}

impl RoomMeta {
    pub fn has_capacity(&self) -> bool {
        !self.locked && self.connected.saturating_add(self.reserved_seats) < self.max_clients
    }
}

pub struct RoomRegistry {
    rooms: scc::HashMap<RoomId, RoomMeta, FxBuildHasher>,
    max_rooms: u32,
    count: AtomicUsize,
}

impl RoomRegistry {
    pub fn new(max_rooms: u32) -> Self {
        Self {
            rooms: scc::HashMap::with_hasher(FxBuildHasher),
            max_rooms: max_rooms.max(1),
            count: AtomicUsize::new(0),
        }
    }

    pub fn create_room(
        &self,
        id: impl Into<RoomId>,
        variant: impl Into<SmolStr>,
        max_clients: u32,
        persistent: bool,
        now_ms: u64,
    ) -> Result<(), ManagerError> {
        let id = id.into();
        if self.count.load(Ordering::Relaxed) >= self.max_rooms as usize {
            return Err(ManagerError::MaxRoomsReached(self.max_rooms));
        }
        let meta = RoomMeta {
            id: id.clone(),
            variant: variant.into(),
            phase: RoomPhase::Active,
            max_clients: max_clients.max(1),
            connected: 0,
            reserved_seats: 0,
            created_ms: now_ms,
            last_active_ms: now_ms,
            persistent,
            locked: false,
            hibernated_snapshot: None,
        };
        if self.rooms.insert_sync(id.clone(), meta).is_err() {
            return Err(ManagerError::RoomAlreadyExists(id));
        }
        self.count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn reserve_seat(&self, room_id: &str, now_ms: u64) -> Result<(), ManagerError> {
        let mut entry = self
            .rooms
            .get_sync(room_id)
            .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
        if !entry.has_capacity() {
            return Err(ManagerError::RoomFull(RoomId::from(room_id)));
        }
        entry.reserved_seats += 1;
        entry.last_active_ms = now_ms;
        Ok(())
    }

    pub fn join_peer(&self, room_id: &str, now_ms: u64) -> Result<(), ManagerError> {
        let mut entry = self
            .rooms
            .get_sync(room_id)
            .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
        if entry.reserved_seats > 0 {
            entry.reserved_seats -= 1;
        } else if !entry.has_capacity() {
            return Err(ManagerError::RoomFull(RoomId::from(room_id)));
        }
        entry.connected += 1;
        entry.phase = RoomPhase::Active;
        entry.last_active_ms = now_ms;
        Ok(())
    }

    pub fn leave_peer(&self, room_id: &str, now_ms: u64) {
        if let Some(mut entry) = self.rooms.get_sync(room_id) {
            entry.connected = entry.connected.saturating_sub(1);
            entry.last_active_ms = now_ms;
        }
    }

    pub fn hibernate(&self, room_id: &str, snapshot: Vec<u8>) -> Result<(), ManagerError> {
        let mut entry = self
            .rooms
            .get_sync(room_id)
            .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
        entry.phase = RoomPhase::Hibernating;
        entry.hibernated_snapshot = Some(snapshot);
        Ok(())
    }

    pub fn wake(&self, room_id: &str, now_ms: u64) -> Result<Option<Vec<u8>>, ManagerError> {
        let mut entry = self
            .rooms
            .get_sync(room_id)
            .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
        entry.phase = RoomPhase::Active;
        entry.last_active_ms = now_ms;
        Ok(entry.hibernated_snapshot.take())
    }

    /// Reap idle empty rooms and rooms exceeding `room_max_seconds`.
    pub fn reap_idle(&self, now_ms: u64, cfg: &LifecycleConfig) -> SmallVec<[RoomId; 32]> {
        let idle_ms = cfg.reap_idle_secs.saturating_mul(1_000);
        let max_life_ms = cfg.room_max_seconds.saturating_mul(1_000);
        let mut to_remove: SmallVec<[RoomId; 32]> = SmallVec::new();

        self.rooms.iter_sync(|_, r| {
            let expired_lifetime =
                max_life_ms > 0 && now_ms.saturating_sub(r.created_ms) >= max_life_ms;
            let expired_idle = !r.persistent
                && r.connected == 0
                && r.reserved_seats == 0
                && now_ms.saturating_sub(r.last_active_ms) >= idle_ms;

            if expired_lifetime || expired_idle {
                to_remove.push(r.id.clone());
            }
            true
        });

        for id in &to_remove {
            if self.rooms.remove_sync(id).is_some() {
                self.count.fetch_sub(1, Ordering::Relaxed);
            }
        }
        to_remove
    }

    pub fn contains(&self, room_id: &str) -> bool {
        self.rooms.contains_sync(room_id)
    }

    pub fn get(&self, room_id: &str) -> Option<RoomMeta> {
        self.rooms.get_sync(room_id).map(|e| e.clone())
    }

    pub fn set_locked(&self, room_id: &str, locked: bool) {
        if let Some(mut entry) = self.rooms.get_sync(room_id) {
            entry.locked = locked;
        }
    }

    pub fn set_max_clients(&self, room_id: &str, max_clients: u32) {
        if let Some(mut entry) = self.rooms.get_sync(room_id) {
            entry.max_clients = max_clients.max(1);
        }
    }

    pub fn list_rooms(&self) -> Vec<RoomSummary> {
        let mut out = Vec::new();
        self.rooms.iter_sync(|_, r| {
            out.push(RoomSummary {
                id: r.id.clone(),
                variant: r.variant.clone(),
                connected: r.connected,
                max_clients: r.max_clients,
                locked: r.locked,
            });
            true
        });
        out
    }

    pub fn room_count(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }
}
