use std::net::SocketAddr;

use bytes::BytesMut;
use engine_bus::{Bus, PeerId, SimCommand, Via};
use engine_manager::RoomRegistry;
use engine_net::MioUdpTransport;
use engine_webrtc_protocol::{FrameFlags, Opcode, decode_ack, decode_frame, encode_ack};
use smallvec::SmallVec;
use tracing::{info, trace, warn};

use super::demux::PeerRoute;
use super::state::{NetState, PeerKey, claim_token};

/// Minimum spacing of RTT reports to the simulation per peer.
const RTT_REPORT_INTERVAL_MS: u64 = 250;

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
    let key = if let Some(&k) = state.addr_peers.get(&remote) {
        if let Some(entry) = state.peers.get_mut(k) {
            entry.last_seen = now_ms;
        }
        k
    } else {
        let Some(k) = admit(state, pkt, remote, now_ms, rooms) else {
            return;
        };
        k
    };

    if let Ok((hdr, payload)) = decode_frame(pkt) {
        if hdr.opcode == Opcode::Ack as u8 {
            if let Some(ack) = decode_ack(pkt) {
                handle_ack(state, key, remote, ack.ack_seq, ack.ack_bitfield, now_ms, udp, bus);
            }
            return;
        }
        let flags = hdr.frame_flags();
        if flags.contains(FrameFlags::RELIABLE) {
            let Some(rel) = state.ensure_reliable_udp(key) else {
                return;
            };
            let (is_new, ack) = rel.on_receive(hdr.seq);
            let ack_pkt = encode_ack(&ack, tx_scratch);
            let _ = udp.try_send_to(remote, &ack_pkt);
            if !is_new {
                return;
            }
        }
        if flags.contains(FrameFlags::FRAGMENTED) {
            let Some(entry) = state.peers.get_mut(key) else {
                return;
            };
            let asm = entry.frag_assembler.get_or_insert_with(Default::default);
            if let Ok(Some(full)) = asm.push(payload, now_ms) {
                handle_message(state, key, &full, now_ms, default_room, bus, rooms);
            }
            return;
        }
    }

    handle_message(state, key, pkt, now_ms, default_room, bus, rooms);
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
    if state.is_full() || state.banned.get(&id).is_some_and(|until| *until > now_ms) {
        return None;
    }
    if !state.options.require_seat_ticket {
        info!(peer_id = %id, %remote, "Raw UDP peer connected");
        return Some(state.insert_peer(id, PeerRoute::Udp(remote), now_ms));
    }
    // No state is kept for an address until it shows a valid ticket.
    let (hdr, body) = decode_frame(pkt).ok()?;
    if hdr.opcode().ok()? != Opcode::Join {
        return None;
    }
    let (room, seat) = claim_token(rooms?, std::str::from_utf8(body).ok()?)?;
    info!(peer_id = %id, %remote, %room, "Raw UDP peer admitted");
    let key = state.insert_peer(id, PeerRoute::Udp(remote), now_ms);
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
    rel.on_ack_at(ack_seq, ack_bitfield, now_ms);
    let rtt_ms = rel.srtt_ms() as f32;
    let jitter_ms = rel.rttvar_ms() as f32;
    for packet in rel.release(now_ms) {
        let _ = udp.try_send_to(remote, &packet);
    }
    if let Some(entry) = state.peers.get_mut(key)
        && entry.bound_player.is_some()
        && now_ms.saturating_sub(entry.last_rtt_report) >= RTT_REPORT_INTERVAL_MS
    {
        entry.last_rtt_report = now_ms;
        let _ = bus.commands.tx.try_send(SimCommand::PeerRtt {
            peer_id: entry.peer_id.clone(),
            rtt_ms,
            jitter_ms,
        });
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
            let _ = udp.try_send_to(addr, &pkt);
        }
        if r_state.is_broken() {
            warn!(peer_id = %entry.peer_id, "reliable delivery failed; disconnecting");
            broken.push(key);
        }
    }
    for key in broken {
        state.evict_peer(key, bus, None);
    }
}
