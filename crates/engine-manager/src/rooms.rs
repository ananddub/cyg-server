//! Concurrent room registry, seat reservations, hibernation, and idle reaping (`DashMap`).

use dashmap::DashMap;
use engine_bus::RoomPhase;
use engine_config::LifecycleConfig;
use smol_str::SmolStr;

use crate::error::ManagerError;

pub type RoomId = SmolStr;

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
    pub hibernated_snapshot: Option<Vec<u8>>,
}

impl RoomMeta {
    pub fn has_capacity(&self) -> bool {
        self.connected.saturating_add(self.reserved_seats) < self.max_clients
    }
}

pub struct RoomRegistry {
    rooms: DashMap<RoomId, RoomMeta>,
    max_rooms: u32,
}

impl RoomRegistry {
    pub fn new(max_rooms: u32) -> Self {
        Self {
            rooms: DashMap::new(),
            max_rooms: max_rooms.max(1),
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
        if self.rooms.len() >= self.max_rooms as usize {
            return Err(ManagerError::MaxRoomsReached(self.max_rooms));
        }
        if self.rooms.contains_key(&id) {
            return Err(ManagerError::RoomAlreadyExists(id));
        }
        self.rooms.insert(
            id.clone(),
            RoomMeta {
                id,
                variant: variant.into(),
                phase: RoomPhase::Active,
                max_clients: max_clients.max(1),
                connected: 0,
                reserved_seats: 0,
                created_ms: now_ms,
                last_active_ms: now_ms,
                persistent,
                hibernated_snapshot: None,
            },
        );
        Ok(())
    }

    pub fn reserve_seat(&self, room_id: &str, now_ms: u64) -> Result<(), ManagerError> {
        let mut entry = self
            .rooms
            .get_mut(room_id)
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
            .get_mut(room_id)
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
        if let Some(mut entry) = self.rooms.get_mut(room_id) {
            entry.connected = entry.connected.saturating_sub(1);
            entry.last_active_ms = now_ms;
        }
    }

    pub fn hibernate(&self, room_id: &str, snapshot: Vec<u8>) -> Result<(), ManagerError> {
        let mut entry = self
            .rooms
            .get_mut(room_id)
            .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
        entry.phase = RoomPhase::Hibernating;
        entry.hibernated_snapshot = Some(snapshot);
        Ok(())
    }

    pub fn wake(&self, room_id: &str, now_ms: u64) -> Result<Option<Vec<u8>>, ManagerError> {
        let mut entry = self
            .rooms
            .get_mut(room_id)
            .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
        entry.phase = RoomPhase::Active;
        entry.last_active_ms = now_ms;
        Ok(entry.hibernated_snapshot.take())
    }

    /// Reap idle empty rooms and rooms exceeding `room_max_seconds`.
    pub fn reap_idle(&self, now_ms: u64, cfg: &LifecycleConfig) -> Vec<RoomId> {
        let idle_ms = cfg.reap_idle_secs.saturating_mul(1_000);
        let max_life_ms = cfg.room_max_seconds.saturating_mul(1_000);
        let mut to_remove = Vec::new();

        for entry in self.rooms.iter() {
            let r = entry.value();
            let expired_lifetime =
                max_life_ms > 0 && now_ms.saturating_sub(r.created_ms) >= max_life_ms;
            let expired_idle = !r.persistent
                && r.connected == 0
                && r.reserved_seats == 0
                && now_ms.saturating_sub(r.last_active_ms) >= idle_ms;

            if expired_lifetime || expired_idle {
                to_remove.push(r.id.clone());
            }
        }

        for id in &to_remove {
            self.rooms.remove(id);
        }
        to_remove
    }

    pub fn get(&self, room_id: &str) -> Option<RoomMeta> {
        self.rooms.get(room_id).map(|e| e.clone())
    }

    pub fn room_count(&self) -> usize {
        self.rooms.len()
    }
}
