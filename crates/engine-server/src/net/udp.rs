use std::net::SocketAddr;

use bytes::{Bytes, BytesMut};
use engine_bus::{Bus, PeerId, Via};
use engine_manager::RoomRegistry;
use engine_net::MioUdpTransport;
use engine_webrtc_protocol::secure::{SECURE_DATA, SECURE_HELLO, SECURE_WELCOME};
use engine_webrtc_protocol::{FrameFlags, Opcode, decode_ack, decode_frame, encode_ack};
use smallvec::SmallVec;
use tracing::{info, trace, warn};

use super::demux::PeerRoute;
use super::state::{CLOSE_FAILED, NetState, PeerKey, claim_token};

pub(crate) fn handle_udp(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
    tx_scratch: &mut BytesMut,
) {
    match pkt.first() {
        Some(&SECURE_HELLO) => {
            answer_hello(state, pkt, remote, now_ms, udp, rooms);
            return;
        }
        Some(&SECURE_DATA) => {
            if let Some((key, frame)) = open_secure(state, pkt, remote, now_ms, bus, rooms) {
                handle_frame(
                    state, key, &frame, remote, now_ms, default_room, udp, bus, rooms, tx_scratch,
                );
            }
            return;
        }
        Some(&SECURE_WELCOME) => return,
        _ => {}
    }
    if state.options.require_udp_encryption {
        return;
    }
    let key = if let Some(&k) = state.addr_peers.get(&remote) {
        if let Some(entry) = state.peers.get_mut(k) {
            // Plain packets cannot speak for an encrypted connection.
            if entry.secure.is_some() {
                return;
            }
            entry.last_seen = now_ms;
        }
        k
    } else {
        let Some(k) = admit(state, pkt, remote, now_ms, rooms) else {
            return;
        };
        k
    };
    handle_frame(
        state, key, pkt, remote, now_ms, default_room, udp, bus, rooms, tx_scratch,
    );
}

/// Answer the holder of a credential whose seat is open to it. Nothing else gets
/// a reply.
fn answer_hello(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    udp: &MioUdpTransport,
    rooms: Option<&RoomRegistry>,
) {
    let Some(secret) = state.options.udp_secret else {
        return;
    };
    // A repeated hello gets the same answer, so both sides derive the same keys.
    if let Some(waiting) = state.handshakes.get(&remote)
        && pkt.get(2..18) == Some(&waiting.accepted.client_random[..])
    {
        let _ = udp.try_send_to(remote, &waiting.accepted.welcome);
        return;
    }
    let Some(accepted) = secret.accept(pkt) else {
        return;
    };
    let seat_open = rooms.is_some_and(|rooms| {
        let now = engine_bus::clock::mono_ns() / 1_000_000;
        rooms.seat_room(&accepted.seat_token, now).is_some()
    });
    if seat_open && state.may_connect(remote.ip()) {
        let _ = udp.try_send_to(remote, &accepted.welcome);
        state.await_client(remote, accepted, now_ms);
    }
}

/// The peer a `DATA` packet comes from and the frame inside it. The first one
/// after a handshake creates the peer.
fn open_secure(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) -> Option<(PeerKey, Vec<u8>)> {
    if let Some(&key) = state.addr_peers.get(&remote)
        && let Some(entry) = state.peers.get_mut(key)
        && let Some(frame) = entry.secure.as_mut().and_then(|link| link.open(pkt))
    {
        entry.last_seen = now_ms;
        return Some((key, frame));
    }
    let frame = state.handshakes.get_mut(&remote)?.accepted.link.open(pkt)?;
    let accepted = state.handshakes.remove(&remote)?.accepted;
    // The address starts over, as after a client restarted on the same port.
    if let Some(&old) = state.addr_peers.get(&remote) {
        state.evict_peer(old, bus, None);
    }
    // A removed player cannot come back this way: their seat is gone.
    if state.is_full() || !state.may_connect(remote.ip()) {
        return None;
    }
    let (room, seat) = claim_token(rooms?, &accepted.seat_token)?;
    // A new identity, so nothing meant for an earlier connection reaches it.
    let id = PeerId::from(format!("udps_{}_{}", state.next_connection_id(), remote));
    info!(peer_id = %id, %remote, %room, "encrypted UDP peer admitted");
    let key = state.insert_peer(id, PeerRoute::Udp(remote), now_ms);
    state.count_address(key, remote.ip());
    let entry = state.peers.get_mut(key)?;
    entry.room_override = Some(room);
    entry.seat = seat;
    entry.secure = Some(Box::new(accepted.link));
    Some((key, frame))
}

/// One frame from a raw UDP peer, after any decryption.
fn handle_frame(
    state: &mut NetState,
    key: PeerKey,
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
    tx_scratch: &mut BytesMut,
) {
    if let Ok((hdr, _)) = decode_frame(pkt) {
        if hdr.opcode == Opcode::Ack as u8 {
            if let Some(ack) = decode_ack(pkt) {
                handle_ack(state, key, remote, ack.ack_seq, ack.ack_bitfield, now_ms, udp, bus);
            }
            return;
        }
        if hdr.frame_flags().contains(FrameFlags::RELIABLE) {
            let Some(rel) = state.ensure_reliable_udp(key) else {
                return;
            };
            let (is_new, ack) = rel.on_receive(hdr.seq);
            let ack_pkt = encode_ack(&ack, tx_scratch);
            send_to(state, key, remote, ack_pkt, udp);
            if !is_new {
                return;
            }
            // Reliable messages take effect in the order they were sent.
            let Some(entry) = state.peers.get_mut(key) else {
                return;
            };
            let reorder = entry.reorder.get_or_insert_with(Default::default);
            for packet in reorder.push(hdr.seq, Bytes::copy_from_slice(pkt), now_ms) {
                handle_data_bytes(state, key, packet, now_ms, default_room, bus, rooms);
            }
            return;
        }
    }

    handle_data(state, key, pkt, now_ms, default_room, bus, rooms);
}

/// Pass on a data frame, putting a fragmented message together first.
fn handle_data(
    state: &mut NetState,
    key: PeerKey,
    pkt: &[u8],
    now_ms: u64,
    default_room: &str,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) {
    if let Ok((hdr, payload)) = decode_frame(pkt)
        && hdr.frame_flags().contains(FrameFlags::FRAGMENTED)
    {
        let Some(entry) = state.peers.get_mut(key) else {
            return;
        };
        let asm = entry.frag_assembler.get_or_insert_with(Default::default);
        if let Ok(Some(full)) = asm.push(payload, now_ms) {
            deliver_datagram_bytes(state, key, full, now_ms, default_room, bus, rooms, Via::NativeUdp);
        }
        return;
    }
    handle_message(state, key, pkt, now_ms, default_room, bus, rooms);
}

/// Pass on a [`Bytes`]-backed data frame zero-copy, assembling fragments if needed.
fn handle_data_bytes(
    state: &mut NetState,
    key: PeerKey,
    pkt: Bytes,
    now_ms: u64,
    default_room: &str,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) {
    if let Ok((hdr, payload)) = decode_frame(&pkt)
        && hdr.frame_flags().contains(FrameFlags::FRAGMENTED)
    {
        let Some(entry) = state.peers.get_mut(key) else {
            return;
        };
        let asm = entry.frag_assembler.get_or_insert_with(Default::default);
        if let Ok(Some(full)) = asm.push(payload, now_ms) {
            deliver_datagram_bytes(state, key, full, now_ms, default_room, bus, rooms, Via::NativeUdp);
        }
        return;
    }
    deliver_datagram_bytes(state, key, pkt, now_ms, default_room, bus, rooms, Via::NativeUdp);
}

fn send_to(
    state: &mut NetState,
    key: PeerKey,
    remote: SocketAddr,
    frame: Bytes,
    udp: &MioUdpTransport,
) {
    if let Some(packet) = state.sealed(key, frame) {
        let _ = udp.try_send_to(remote, &packet);
    }
}

/// Decide whether a datagram from an unknown address creates a peer.
fn admit(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    rooms: Option<&RoomRegistry>,
) -> Option<PeerKey> {
    let id = PeerId::from(format!("udp_{}", remote));
    if state.is_full()
        || !state.may_connect(remote.ip())
        || state.banned.get(&id).is_some_and(|until| *until > now_ms)
    {
        return None;
    }
    if !state.options.require_seat_ticket {
        // Leftovers of a connection that is gone must not seat a new player.
        if decode_frame(pkt).is_ok_and(|(hdr, _)| {
            matches!(
                hdr.opcode(),
                Ok(Opcode::Ack | Opcode::Ping | Opcode::Leave)
            )
        }) {
            return None;
        }
        info!(peer_id = %id, %remote, "Raw UDP peer connected");
        let key = state.insert_peer(id, PeerRoute::Udp(remote), now_ms);
        state.count_address(key, remote.ip());
        return Some(key);
    }
    // No state is kept for an address until it shows a valid ticket.
    let (hdr, body) = decode_frame(pkt).ok()?;
    if hdr.opcode().ok()? != Opcode::Join {
        return None;
    }
    let (room, seat) = claim_token(rooms?, std::str::from_utf8(body).ok()?)?;
    info!(peer_id = %id, %remote, %room, "Raw UDP peer admitted");
    let key = state.insert_peer(id, PeerRoute::Udp(remote), now_ms);
    state.count_address(key, remote.ip());
    if let Some(entry) = state.peers.get_mut(key) {
        entry.room_override = Some(room);
        entry.seat = seat;
    }
    Some(key)
}

/// Route one complete message of a datagram transport: join handshake or input.
pub(crate) fn handle_message(
    state: &mut NetState,
    key: PeerKey,
    raw: &[u8],
    now_ms: u64,
    default_room: &str,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) {
    deliver_datagram(state, key, raw, now_ms, default_room, bus, rooms, Via::NativeUdp);
}

pub(crate) fn deliver_datagram(
    state: &mut NetState,
    key: PeerKey,
    raw: &[u8],
    now_ms: u64,
    default_room: &str,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
    via: Via,
) {
    if let Ok((hdr, body)) = decode_frame(raw)
        && hdr.opcode == Opcode::Join as u8
    {
        let accepted = std::str::from_utf8(body).is_ok_and(|token| {
            state.join_with_token(key, token, rooms, bus, default_room, now_ms)
        });
        if accepted {
            state.ensure_bound(key, bus, default_room, now_ms);
        } else if state.options.require_seat_ticket {
            state.evict_peer(key, bus, None);
        }
        return;
    }
    state.deliver(key, bus, default_room, via, raw, now_ms);
}

pub(crate) fn deliver_datagram_bytes(
    state: &mut NetState,
    key: PeerKey,
    raw: Bytes,
    now_ms: u64,
    default_room: &str,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
    via: Via,
) {
    if let Ok((hdr, body)) = decode_frame(&raw)
        && hdr.opcode == Opcode::Join as u8
    {
        let accepted = std::str::from_utf8(body).is_ok_and(|token| {
            state.join_with_token(key, token, rooms, bus, default_room, now_ms)
        });
        if accepted {
            state.ensure_bound(key, bus, default_room, now_ms);
        } else if state.options.require_seat_ticket {
            state.evict_peer(key, bus, None);
        }
        return;
    }
    state.deliver_bytes(key, bus, default_room, via, raw, now_ms);
}

fn handle_ack(
    state: &mut NetState,
    key: PeerKey,
    remote: SocketAddr,
    ack_seq: u16,
    ack_bitfield: u32,
    now_ms: u64,
    udp: &MioUdpTransport,
    bus: &Bus,
) {
    let Some(rel) = state.ensure_reliable_udp(key) else {
        return;
    };
    let sample = rel.on_ack_at(ack_seq, ack_bitfield, now_ms);
    for packet in rel.release(now_ms) {
        send_to(state, key, remote, packet, udp);
    }
    if let Some(sample_ms) = sample {
        state.record_rtt(key, sample_ms as f32, bus, now_ms);
    }
}

pub(crate) fn retransmit_reliable(
    state: &mut NetState,
    now_ms: u64,
    udp: &MioUdpTransport,
    bus: &Bus,
) {
    if state.reliable_count == 0 {
        return;
    }
    let mut broken: SmallVec<[PeerKey; 4]> = SmallVec::new();
    for (key, entry) in &mut state.peers {
        let PeerRoute::Udp(addr) = entry.route else {
            continue;
        };
        let Some(ref mut r_state) = entry.reliable_udp else {
            continue;
        };
        let mut packets = r_state.release(now_ms);
        let resends = r_state.retransmit_due(now_ms);
        if !resends.is_empty() {
            trace!(
                peer_id = %entry.peer_id,
                count = resends.len(),
                rto_ms = r_state.rto_ms(),
                "Reliable UDP RTO retransmit"
            );
        }
        packets.extend(resends);
        for pkt in packets {
            let packet = match entry.secure.as_mut() {
                Some(link) => link.seal(&pkt).map(Bytes::from),
                None => Some(pkt),
            };
            if let Some(packet) = packet {
                let _ = udp.try_send_to(addr, &packet);
            }
        }
        if r_state.is_broken() {
            warn!(peer_id = %entry.peer_id, "reliable delivery failed; disconnecting");
            broken.push(key);
        }
    }
    for key in broken {
        state.notify(key, CLOSE_FAILED);
        state.evict_peer(key, bus, None);
    }
}
