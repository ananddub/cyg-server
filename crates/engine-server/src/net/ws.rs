use engine_bus::{Bus, PeerId, SeatClaim, Via};
use engine_manager::{RoomRegistry, is_valid_room_name};
use engine_net::{MioPoller, MioWsConn, MioWsListener};
use smol_str::SmolStr;
use tracing::{debug, info};

use super::demux::PeerRoute;
use super::state::{NetState, PeerKey, claim_token};

/// WebSocket close code of a deliberate leave.
const CLOSE_CONSENTED: u16 = 4000;

/// Accept all pending non-blocking WebSocket TCP connections inside `cyg-net-mio`.
pub(crate) fn accept_ws_connections(
    state: &mut NetState,
    listener: &MioWsListener,
    poller: &mut MioPoller,
    rooms: Option<&RoomRegistry>,
    default_room: &str,
    bus: &Bus,
    now_ms: u64,
) {
    while let Ok(Some((stream, remote))) = listener.try_accept() {
        if state.is_full() || !state.may_connect(remote.ip()) {
            debug!(%remote, "connection limit reached");
            continue;
        }
        let mut conn = MioWsConn::accept(stream);
        if conn.is_closed() {
            continue;
        }
        let peer_id = PeerId::from(format!("ws_{}", state.next_connection_id()));
        let key = state.insert_peer(peer_id, PeerRoute::Ws, now_ms);
        state.count_address(key, remote.ip());
        let tok = NetState::ws_token(key);
        if let Some(stream_mut) = conn.stream_mut()
            && poller.register_readable(stream_mut, tok).is_err()
        {
            state.evict_peer(key, bus, None);
            continue;
        }
        if let Some(entry) = state.peers.get_mut(key) {
            entry.ws = Some(conn);
            info!(peer_id = %entry.peer_id, %remote, tok, "mio WebSocket TCP accepted");
        }
        if try_finalize_ws_handshake(state, key, rooms, default_room, bus, now_ms).is_err() {
            state.evict_peer(key, bus, Some(poller));
        }
    }
}

/// Run admission once, as soon as the handshake has completed.
fn try_finalize_ws_handshake(
    state: &mut NetState,
    key: PeerKey,
    rooms: Option<&RoomRegistry>,
    default_room: &str,
    bus: &Bus,
    now_ms: u64,
) -> Result<(), ()> {
    let require_ticket = state.options.require_seat_ticket;
    let entry = state.peers.get_mut(key).ok_or(())?;
    if entry.ws_admitted {
        return Ok(());
    }
    let ws = entry.ws.as_mut().ok_or(())?;
    let ready = ws.poll_handshake();
    if ws.is_closed() {
        return Err(());
    }
    if !ready {
        return Ok(());
    }
    let (path_room, seat_token) = ws.room_and_token();
    if !path_room.is_empty() && !is_valid_room_name(&path_room) {
        debug!("mio WebSocket invalid room name");
        return Err(());
    }

    let (room, seat) = match seat_token {
        Some(token) => {
            let registry = rooms.ok_or(())?;
            let Some((ticket_room, seat)) = claim_token(registry, &token) else {
                debug!(%path_room, "mio WebSocket invalid/expired seatToken");
                return Err(());
            };
            if !path_room.is_empty() && ticket_room.as_str() != path_room {
                debug!(%path_room, "mio WebSocket seatToken is for another room");
                match &seat {
                    SeatClaim::Reserved(_) => registry.release_reservation(&ticket_room),
                    SeatClaim::Resume(token) => {
                        let expires = engine_bus::clock::mono_ns() / 1_000_000 + 1_000;
                        registry.hold_session(token.clone(), &ticket_room, expires);
                    }
                    SeatClaim::Open => {}
                }
                return Err(());
            }
            (ticket_room, seat)
        }
        None if require_ticket => return Err(()),
        None if path_room.is_empty() => (SmolStr::from(default_room), SeatClaim::Open),
        None => (SmolStr::from(path_room), SeatClaim::Open),
    };

    entry.ws_admitted = true;
    entry.room_override = Some(room);
    entry.seat = seat;
    state.ensure_bound(key, bus, default_room, now_ms);
    Ok(())
}

/// Read all available WebSocket frames for a `mio` token and push inputs to `engine-bus`.
pub(crate) fn handle_ws_token(
    state: &mut NetState,
    tok: usize,
    poller: &mut MioPoller,
    rooms: Option<&RoomRegistry>,
    default_room: &str,
    bus: &Bus,
    now_ms: u64,
) {
    let key = NetState::key_from_ws_token(tok);
    if !state.peers.contains_key(key) {
        return;
    }
    if try_finalize_ws_handshake(state, key, rooms, default_room, bus, now_ms).is_err() {
        state.evict_peer(key, bus, Some(poller));
        return;
    }
    let mut msgs: smallvec::SmallVec<[Vec<u8>; 4]> = smallvec::SmallVec::new();
    let closed = {
        let Some(entry) = state.peers.get_mut(key) else {
            return;
        };
        if !entry.ws_admitted {
            return;
        }
        let Some(ref mut ws) = entry.ws else {
            return;
        };
        ws.drain_messages_with(|b| msgs.push(b.to_vec()));
        if ws.take_activity() {
            entry.last_seen = now_ms;
        }
        if ws.peer_close_code() == Some(CLOSE_CONSENTED) {
            entry.leaving = true;
        }
        ws.is_closed()
    };
    state.measure_websocket(key, bus, now_ms);
    for raw in msgs {
        state.deliver(key, bus, default_room, Via::Browser, &raw, now_ms);
    }
    if closed {
        state.evict_peer(key, bus, Some(poller));
    }
}
