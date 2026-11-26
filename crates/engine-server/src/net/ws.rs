use engine_bus::clock::mono_ns;
use engine_bus::{Bus, PeerId, Via};
use engine_manager::RoomRegistry;
use engine_net::{MioPoller, MioWsConn, MioWsListener};
use smol_str::SmolStr;
use tracing::{debug, info};

use super::demux::PeerRoute;
use super::pump::push_decoded_input;
use super::state::{NetState, PeerKey};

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
        let mut conn = MioWsConn::accept(stream);
        if conn.is_closed() {
            continue;
        }
        let peer_id = PeerId::from(format!("ws_{}", remote.port()));
        let key = state.insert_peer(peer_id, PeerRoute::Ws, now_ms);
        let tok = NetState::ws_token(key);
        if let Some(entry) = state.peers.get_mut(key) {
            let old_id = std::mem::replace(&mut entry.peer_id, PeerId::from(format!("ws_{tok}")));
            state.peer_keys.remove(&old_id);
            state.peer_keys.insert(entry.peer_id.clone(), key);
        }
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
        if try_finalize_ws_handshake(state, key, rooms, default_room, bus, poller).is_err() {
            state.evict_peer(key, bus, Some(poller));
        }
    }
}

fn try_finalize_ws_handshake(
    state: &mut NetState,
    key: PeerKey,
    rooms: Option<&RoomRegistry>,
    default_room: &str,
    bus: &Bus,
    _poller: &MioPoller,
) -> Result<(), ()> {
    let (ready, room, seat_token, already_bound) = {
        let Some(entry) = state.peers.get_mut(key) else {
            return Err(());
        };
        let Some(ref mut ws) = entry.ws else {
            return Err(());
        };
        let ready = ws.poll_handshake();
        if ws.is_closed() {
            return Err(());
        }
        let (room, seat_token) = ws.room_and_token();
        (ready, room, seat_token, entry.bound_player.is_some())
    };
    if !ready || already_bound {
        return Ok(());
    }
    let target_room = if room.is_empty() {
        default_room.to_string()
    } else {
        room
    };
    if let Some(tok) = seat_token
        && let Some(reg) = rooms
    {
        let wall_ms = mono_ns() / 1_000_000;
        match reg.consume_seat_ticket(&tok, wall_ms) {
            Ok(ticket_room) if ticket_room.as_str() == target_room => {}
            _ => {
                debug!(%target_room, "mio WebSocket invalid/expired seatToken");
                return Err(());
            }
        }
    }
    if let Some(entry) = state.peers.get_mut(key) {
        entry.room_override = Some(SmolStr::from(target_room));
    }
    let _ = state.ensure_bound(key, bus, default_room);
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
    if try_finalize_ws_handshake(state, key, rooms, default_room, bus, poller).is_err() {
        state.evict_peer(key, bus, Some(poller));
        return;
    }
    let mut msgs: smallvec::SmallVec<[Vec<u8>; 4]> = smallvec::SmallVec::new();
    let closed = {
        let Some(entry) = state.peers.get_mut(key) else {
            return;
        };
        let Some(ref mut ws) = entry.ws else {
            return;
        };
        ws.drain_messages_with(|b| msgs.push(b.to_vec()));
        if !msgs.is_empty() {
            entry.last_seen = now_ms;
        }
        ws.is_closed()
    };
    if !msgs.is_empty()
        && let Some(pid) = state.ensure_bound(key, bus, default_room)
    {
        for raw in msgs {
            push_decoded_input(bus, state, key, pid, Via::Browser, &raw);
        }
    }
    if closed {
        state.evict_peer(key, bus, Some(poller));
    }
}
