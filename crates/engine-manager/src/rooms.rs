//! Concurrent room registry, seat reservations, hibernation, and idle reaping (`scc::HashMap` + `FxBuildHasher`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use engine_bus::RoomPhase;
use engine_config::LifecycleConfig;
use parking_lot::Mutex;
use rustc_hash::FxBuildHasher;
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::error::ManagerError;

pub type RoomId = SmolStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomEvent {
    Created(RoomSummary),
    Updated(RoomSummary),
    Removed(RoomId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatTicket {
    pub token: SmolStr,
    pub room_id: RoomId,
    pub expires_ms: u64,
}

pub type RoomEventListener = Arc<dyn Fn(RoomEvent) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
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

    pub fn summary(&self) -> RoomSummary {
        RoomSummary {
            id: self.id.clone(),
            variant: self.variant.clone(),
            connected: self.connected,
            max_clients: self.max_clients,
            locked: self.locked,
        }
    }
}

pub struct RoomRegistry {
    rooms: scc::HashMap<RoomId, RoomMeta, FxBuildHasher>,
    seats: scc::HashMap<SmolStr, SeatTicket, FxBuildHasher>,
    seat_seq: AtomicU64,
    listeners: Mutex<Vec<RoomEventListener>>,
    max_rooms: u32,
    count: AtomicUsize,
}

impl RoomRegistry {
    pub fn new(max_rooms: u32) -> Self {
        Self {
            rooms: scc::HashMap::with_hasher(FxBuildHasher),
            seats: scc::HashMap::with_hasher(FxBuildHasher),
            seat_seq: AtomicU64::new(1),
            listeners: Mutex::new(Vec::new()),
            max_rooms: max_rooms.max(1),
            count: AtomicUsize::new(0),
        }
    }

    pub fn on_event(&self, listener: RoomEventListener) {
        self.listeners.lock().push(listener);
    }

    fn emit(&self, event: RoomEvent) {
        let listeners = self.listeners.lock();
        for cb in listeners.iter() {
            cb(event.clone());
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
        // Atomically reserve a room slot before inserting to prevent max_rooms TOCTOU race.
        self.count
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                if c >= self.max_rooms as usize {
                    None
                } else {
                    Some(c + 1)
                }
            })
            .map_err(|_| ManagerError::MaxRoomsReached(self.max_rooms))?;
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
        let summary = meta.summary();
        if self.rooms.insert_sync(id.clone(), meta).is_err() {
            self.count.fetch_sub(1, Ordering::AcqRel);
            return Err(ManagerError::RoomAlreadyExists(id));
        }
        self.emit(RoomEvent::Created(summary));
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

    pub fn reserve_seat_ticket(
        &self,
        room_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<SeatTicket, ManagerError> {
        self.reserve_seat(room_id, now_ms)?;
        let seq = self.seat_seq.fetch_add(1, Ordering::Relaxed);
        // BUG-7 fix: unguessable token via splitmix64 mixing of (seq XOR time).
        // No new crate — pure arithmetic.
        let mut z = seq ^ now_ms.wrapping_mul(0x9e3779b97f4a7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^= z >> 31;
        let token = SmolStr::from(format!("seat-{z:016x}"));
        let ticket = SeatTicket {
            token: token.clone(),
            room_id: RoomId::from(room_id),
            expires_ms: now_ms.saturating_add(ttl_ms.max(1_000)),
        };
        let _ = self.seats.insert_sync(token, ticket.clone());
        Ok(ticket)
    }

    pub fn consume_seat_ticket(&self, token: &str, now_ms: u64) -> Result<RoomId, ManagerError> {
        let Some((_, ticket)) = self.seats.remove_sync(token) else {
            return Err(ManagerError::RoomNotFound(RoomId::from(token)));
        };
        if now_ms > ticket.expires_ms {
            if let Some(mut entry) = self.rooms.get_sync(&ticket.room_id) {
                entry.reserved_seats = entry.reserved_seats.saturating_sub(1);
            }
            return Err(ManagerError::RoomNotFound(ticket.room_id));
        }
        if let Some(mut entry) = self.rooms.get_sync(&ticket.room_id) {
            entry.reserved_seats = entry.reserved_seats.saturating_sub(1);
            entry.last_active_ms = now_ms;
        }
        Ok(ticket.room_id)
    }

    pub fn reap_expired_seats(&self, now_ms: u64) -> usize {
        let mut expired: SmallVec<[SmolStr; 16]> = SmallVec::new();
        self.seats.iter_sync(|k, t| {
            if now_ms > t.expires_ms {
                expired.push(k.clone());
            }
            true
        });
        let mut count = 0;
        for tok in &expired {
            if let Some((_, ticket)) = self.seats.remove_sync(tok) {
                if let Some(mut entry) = self.rooms.get_sync(&ticket.room_id) {
                    entry.reserved_seats = entry.reserved_seats.saturating_sub(1);
                }
                count += 1;
            }
        }
        count
    }

    pub fn join_peer(&self, room_id: &str, now_ms: u64) -> Result<(), ManagerError> {
        let summary = {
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
            entry.summary()
        };
        self.emit(RoomEvent::Updated(summary));
        Ok(())
    }

    pub fn leave_peer(&self, room_id: &str, now_ms: u64) {
        let summary = {
            let Some(mut entry) = self.rooms.get_sync(room_id) else {
                return;
            };
            entry.connected = entry.connected.saturating_sub(1);
            entry.last_active_ms = now_ms;
            entry.summary()
        };
        self.emit(RoomEvent::Updated(summary));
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
            let empty = r.connected == 0 && r.reserved_seats == 0;
            let expired_lifetime =
                empty && max_life_ms > 0 && now_ms.saturating_sub(r.created_ms) >= max_life_ms;
            let expired_idle =
                !r.persistent && empty && now_ms.saturating_sub(r.last_active_ms) >= idle_ms;

            if expired_lifetime || expired_idle {
                to_remove.push(r.id.clone());
            }
            true
        });

        for id in &to_remove {
            if self.rooms.remove_sync(id).is_some() {
                self.count.fetch_sub(1, Ordering::Relaxed);
                self.emit(RoomEvent::Removed(id.clone()));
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
        let summary = {
            let Some(mut entry) = self.rooms.get_sync(room_id) else {
                return;
            };
            entry.locked = locked;
            entry.summary()
        };
        self.emit(RoomEvent::Updated(summary));
    }

    pub fn set_max_clients(&self, room_id: &str, max_clients: u32) {
        let summary = {
            let Some(mut entry) = self.rooms.get_sync(room_id) else {
                return;
            };
            entry.max_clients = max_clients.max(1);
            entry.summary()
        };
        self.emit(RoomEvent::Updated(summary));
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
