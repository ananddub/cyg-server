//! Concurrent room registry, seat reservations, hibernation, and idle reaping (`scc::HashMap` with default `RandomState`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use engine_bus::RoomPhase;
use engine_config::LifecycleConfig;
use parking_lot::RwLock;
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::error::ManagerError;

pub type RoomId = SmolStr;

/// Longest room name accepted from the network.
pub use engine_constants::manager::MAX_ROOM_NAME_LEN;

/// Room names that clients may use: short ASCII `[A-Za-z0-9_.:-]`.
pub fn is_valid_room_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_ROOM_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// A fresh room instance id for type `kind`.
pub fn random_room_id(kind: &str) -> Result<RoomId, ManagerError> {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(|_| ManagerError::EntropyUnavailable)?;
    // Room types are ASCII (see `is_valid_room_name`), so byte slicing is safe.
    let stem = &kind[..kind.len().min(MAX_ROOM_NAME_LEN - 9)];
    Ok(RoomId::from(format!(
        "{stem}.{:08x}",
        u32::from_le_bytes(bytes)
    )))
}

fn random_seat_token() -> Result<SmolStr, ManagerError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ManagerError::EntropyUnavailable)?;
    Ok(SmolStr::from(format!(
        "seat-{:032x}",
        u128::from_le_bytes(bytes)
    )))
}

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
    /// Opaque join data (options and identity) handed to the room when seating.
    pub data: Option<Arc<str>>,
}

/// Matchmaking visibility and description of a room.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomListingMeta {
    /// JSON published with the room listing.
    pub metadata: Option<Arc<str>>,
    /// Hidden from listings and skipped by matchmaking; joinable by id.
    pub private: bool,
    /// Hidden from listings but still matched.
    pub unlisted: bool,
}

pub type RoomEventListener = Arc<dyn Fn(RoomEvent) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub id: RoomId,
    pub variant: SmolStr,
    pub connected: u32,
    pub max_clients: u32,
    pub locked: bool,
    pub created_ms: u64,
    pub listing: RoomListingMeta,
}

impl RoomSummary {
    /// Whether the room may appear in public listings.
    pub fn is_listed(&self) -> bool {
        !self.listing.private && !self.listing.unlisted
    }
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
    pub listing: RoomListingMeta,
    /// Creation options (JSON object) for the room's `on_create`.
    pub options: Option<Arc<str>>,
    /// Values of the type's `filter_by` keys, matched against join requests.
    pub filter: Vec<(String, String)>,
}

impl RoomMeta {
    /// The room type. Rooms created without one are their own type.
    pub fn kind(&self) -> &str {
        if self.variant == "default" {
            &self.id
        } else {
            &self.variant
        }
    }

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
            created_ms: self.created_ms,
            listing: self.listing.clone(),
        }
    }
}

pub struct RoomRegistry {
    rooms: scc::HashMap<RoomId, RoomMeta>,
    seats: scc::HashMap<SmolStr, SeatTicket>,
    /// Seat tokens of disconnected players inside their reconnection window.
    held: scc::HashMap<SmolStr, SeatTicket>,
    /// Join data of claimed tickets until the simulation seats the player.
    claimed: scc::HashMap<SmolStr, SeatTicket>,
    listeners: RwLock<Vec<RoomEventListener>>,
    max_rooms: u32,
    count: AtomicUsize,
}

impl RoomRegistry {
    pub fn new(max_rooms: u32) -> Self {
        Self {
            rooms: scc::HashMap::new(),
            seats: scc::HashMap::new(),
            held: scc::HashMap::new(),
            claimed: scc::HashMap::new(),
            listeners: RwLock::new(Vec::new()),
            max_rooms: max_rooms.max(1),
            count: AtomicUsize::new(0),
        }
    }

    pub fn on_event(&self, listener: RoomEventListener) {
        self.listeners.write().push(listener);
    }

    fn emit(&self, event: RoomEvent) {
        let listeners = self.listeners.read();
        let Some((last, rest)) = listeners.split_last() else {
            return;
        };
        for cb in rest {
            cb(event.clone());
        }
        last(event);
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
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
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
            listing: RoomListingMeta::default(),
            options: None,
            filter: Vec::new(),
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

    /// Record the options a room was created with.
    pub fn set_creation_options(
        &self,
        room_id: &str,
        options: Option<Arc<str>>,
        filter: Vec<(String, String)>,
    ) {
        if let Some(mut entry) = self.rooms.get_sync(room_id) {
            entry.options = options;
            entry.filter = filter;
        }
    }

    /// Change how a room appears to matchmaking.
    pub fn set_listing(&self, room_id: &str, listing: RoomListingMeta) {
        let summary = {
            let Some(mut entry) = self.rooms.get_sync(room_id) else {
                return;
            };
            entry.listing = listing;
            entry.summary()
        };
        self.emit(RoomEvent::Updated(summary));
    }

    /// Rooms of type `kind` that matchmaking may put another player into: public,
    /// unlocked, with a free seat, and agreeing with every `filter` value.
    pub fn matchable_rooms(&self, kind: &str, filter: &[(String, String)]) -> Vec<RoomMeta> {
        let mut out = Vec::new();
        self.rooms.iter_sync(|_, room| {
            if room.kind() == kind
                && !room.listing.private
                && room.has_capacity()
                && filter.iter().all(|wanted| room.filter.contains(wanted))
            {
                out.push(room.clone());
            }
            true
        });
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn reserve_seat_ticket(
        &self,
        room_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<SeatTicket, ManagerError> {
        self.reserve_seat_ticket_with(room_id, now_ms, ttl_ms, None)
    }

    /// Like [`Self::reserve_seat_ticket`], attaching join data to the seat.
    pub fn reserve_seat_ticket_with(
        &self,
        room_id: &str,
        now_ms: u64,
        ttl_ms: u64,
        data: Option<Arc<str>>,
    ) -> Result<SeatTicket, ManagerError> {
        let token = random_seat_token()?;
        self.reserve_seat(room_id, now_ms)?;
        let ticket = SeatTicket {
            token: token.clone(),
            room_id: RoomId::from(room_id),
            expires_ms: now_ms.saturating_add(ttl_ms.max(1_000)),
            data,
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

    /// Take a seat ticket for a connecting peer. The reservation stays in place
    /// until [`Self::join_reserved`] turns it into a seat (or
    /// [`Self::release_reservation`] gives it back).
    pub fn claim_seat_ticket(&self, token: &str, now_ms: u64) -> Result<RoomId, ManagerError> {
        let Some((_, ticket)) = self.seats.remove_sync(token) else {
            return Err(ManagerError::InvalidSeatToken);
        };
        if now_ms > ticket.expires_ms {
            self.release_reservation(&ticket.room_id);
            return Err(ManagerError::InvalidSeatToken);
        }
        let room_id = ticket.room_id.clone();
        if ticket.data.is_some() {
            let _ = self.claimed.upsert_sync(ticket.token.clone(), ticket);
        }
        Ok(room_id)
    }

    /// The room a seat token still leads to, as a fresh ticket or a seat held for
    /// reconnection, without using it up.
    pub fn seat_room(&self, token: &str, now_ms: u64) -> Option<RoomId> {
        let live = |_: &SmolStr, ticket: &SeatTicket| {
            (now_ms <= ticket.expires_ms).then(|| ticket.room_id.clone())
        };
        self.seats
            .read_sync(token, live)
            .flatten()
            .or_else(|| self.held.read_sync(token, live).flatten())
    }

    /// The join data of a claimed ticket (once).
    pub fn take_join_data(&self, token: &str) -> Option<Arc<str>> {
        self.claimed.remove_sync(token)?.1.data
    }

    pub fn release_reservation(&self, room_id: &str) {
        if let Some(mut entry) = self.rooms.get_sync(room_id) {
            entry.reserved_seats = entry.reserved_seats.saturating_sub(1);
        }
    }

    /// Seat the holder of a claimed ticket. A reserved seat is honoured even if the
    /// room was locked after the reservation was made.
    pub fn join_reserved(&self, room_id: &str, now_ms: u64) -> Result<(), ManagerError> {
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

    /// Remember the seat token of a disconnected player until `expires_ms`.
    pub fn hold_session(&self, token: SmolStr, room_id: &str, expires_ms: u64) {
        let ticket = SeatTicket {
            token: token.clone(),
            room_id: RoomId::from(room_id),
            expires_ms,
            data: None,
        };
        let _ = self.held.upsert_sync(token, ticket);
    }

    /// Let a disconnected player resume with their original seat token (single use).
    pub fn claim_held_session(&self, token: &str, now_ms: u64) -> Option<RoomId> {
        let (_, ticket) = self.held.remove_sync(token)?;
        (now_ms <= ticket.expires_ms).then_some(ticket.room_id)
    }

    pub fn drop_held_session(&self, token: &str) {
        self.held.remove_sync(token);
    }

    /// Remove a room immediately, regardless of occupancy.
    pub fn remove_room(&self, room_id: &str) -> bool {
        if self.rooms.remove_sync(room_id).is_none() {
            return false;
        }
        self.count.fetch_sub(1, Ordering::AcqRel);
        self.emit(RoomEvent::Removed(RoomId::from(room_id)));
        true
    }

    pub fn reap_expired_seats(&self, now_ms: u64) -> usize {
        // Claimed data normally leaves at seating time; this catches vanished peers.
        self.claimed
            .retain_sync(|_, ticket| now_ms <= ticket.expires_ms.saturating_add(60_000));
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

    /// Seat a peer that holds no reservation. Seats reserved for ticket holders
    /// and room locks are respected.
    pub fn join_peer(&self, room_id: &str, now_ms: u64) -> Result<(), ManagerError> {
        let summary = {
            let mut entry = self
                .rooms
                .get_sync(room_id)
                .ok_or_else(|| ManagerError::RoomNotFound(RoomId::from(room_id)))?;
            if !entry.has_capacity() {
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
            out.push(r.summary());
            true
        });
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn room_count(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }
}
