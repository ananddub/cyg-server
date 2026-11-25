use std::net::SocketAddr;

use bytes::BytesMut;
use engine_bus::{Bus, PeerId, Via};
use engine_net::{MioUdpTransport, ReliableUdpState};
use engine_webrtc_protocol::{
    AckFrame, DeltaFragHeader, FragmentAssembler, Opcode, decode_frame, encode_frame,
};
use rustc_hash::FxHashMap;
use tracing::{info, trace};

use super::demux::{PeerRoute, ensure_bound};
use super::pump::push_decoded_input;

pub(crate) fn handle_udp(
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    addr_peers: &mut FxHashMap<SocketAddr, PeerId>,
    routes: &mut FxHashMap<PeerId, PeerRoute>,
    reliable_udp: &mut FxHashMap<PeerId, ReliableUdpState>,
    frag_assemblers: &mut FxHashMap<PeerId, FragmentAssembler>,
    bound_players: &mut FxHashMap<PeerId, i64>,
    last_seen: &mut FxHashMap<PeerId, u64>,
    tx_scratch: &mut BytesMut,
) {
    let peer_id = if let Some(existing) = addr_peers.get(&remote) {
        let id = existing.clone();
        if let Some(seen) = last_seen.get_mut(&id) {
            *seen = now_ms;
        } else {
            last_seen.insert(id.clone(), now_ms);
        }
        id
    } else {
        let id = PeerId::from(format!("udp_{}", remote.port()));
        info!(peer_id = %id, %remote, "Raw UDP peer connected");
        addr_peers.insert(remote, id.clone());
        last_seen.insert(id.clone(), now_ms);
        routes.insert(id.clone(), PeerRoute::Udp(remote));
        id
    };

    if let Ok((hdr, payload)) = decode_frame(pkt) {
        if hdr.opcode == Opcode::Ack as u8 {
            if payload.len() >= AckFrame::SIZE
                && let Ok(ack) = AckFrame::from_bytes(&payload[..AckFrame::SIZE])
            {
                let rel = reliable_udp.entry(peer_id.clone()).or_default();
                rel.on_ack_at(ack.ack_seq, ack.ack_bitfield, now_ms);
                let _ = bus.commands.tx.try_send(engine_bus::SimCommand::PeerRtt {
                    peer_id,
                    rtt_ms: rel.srtt_ms() as f32,
                    jitter_ms: rel.rttvar_ms() as f32,
                });
            }
            return;
        }
        if (hdr.flags & 1) != 0 {
            let (is_new, ack) = reliable_udp
                .entry(peer_id.clone())
                .or_default()
                .on_receive(hdr.seq);
            let ack_pkt = encode_frame(
                Opcode::Ack,
                0,
                hdr.seq,
                0,
                ack.as_bytes(),
                tx_scratch,
            );
            let _ = udp.try_send_to(remote, &ack_pkt);
            if !is_new {
                return;
            }
        }
        if hdr.opcode == Opcode::Delta as u8
            && hdr.flags == 0
            && pkt.len() >= DeltaFragHeader::SIZE
        {
            let asm = frag_assemblers.entry(peer_id.clone()).or_default();
            asm.prune_expired(now_ms);
            if let Ok(Some(full)) = asm.push(pkt, now_ms)
                && let Some(pid) = ensure_bound(bus, &peer_id, default_room, bound_players)
            {
                push_decoded_input(bus, pid, Via::NativeUdp, &full);
            }
            return;
        }
    }

    if let Some(pid) = ensure_bound(bus, &peer_id, default_room, bound_players) {
        push_decoded_input(bus, pid, Via::NativeUdp, pkt);
    }
}

pub(crate) fn retransmit_reliable(
    now_ms: u64,
    udp: &MioUdpTransport,
    routes: &FxHashMap<PeerId, PeerRoute>,
    reliable_udp: &mut FxHashMap<PeerId, ReliableUdpState>,
) {
    if reliable_udp.is_empty() {
        return;
    }
    for (peer_id, r_state) in reliable_udp {
        if let Some(PeerRoute::Udp(addr)) = routes.get(peer_id) {
            let rto = r_state.rto_ms();
            let resends = r_state.collect_retransmits(now_ms, rto, 8);
            if !resends.is_empty() {
                trace!(%peer_id, count = resends.len(), rto_ms = rto, "Reliable UDP RTO retransmit");
            }
            for pkt in resends {
                let _ = udp.try_send_to(*addr, &pkt);
            }
        }
    }
}
