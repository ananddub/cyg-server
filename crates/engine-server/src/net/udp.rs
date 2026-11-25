use std::net::SocketAddr;

use bytes::BytesMut;
use engine_bus::{Bus, PeerId, SimCommand, Via};
use engine_net::MioUdpTransport;
use engine_webrtc_protocol::{
    AckFrame, DeltaFragHeader, FrameFlags, Opcode, decode_frame, encode_frame,
};
use tracing::{info, trace};

use super::demux::PeerRoute;
use super::pump::push_decoded_input;
use super::state::NetState;

pub(crate) fn handle_udp(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    tx_scratch: &mut BytesMut,
) {
    let key = if let Some(&k) = state.addr_peers.get(&remote) {
        if let Some(entry) = state.peers.get_mut(k) {
            entry.last_seen = now_ms;
        }
        k
    } else {
        let id = PeerId::from(format!("udp_{}", remote)); // BUG-4 fix: full addr (ip+port)
        info!(peer_id = %id, %remote, "Raw UDP peer connected");
        state.insert_peer(id, PeerRoute::Udp(remote), now_ms)
    };

    if let Ok((hdr, payload)) = decode_frame(pkt) {
        if hdr.opcode == Opcode::Ack as u8 {
            if payload.len() >= AckFrame::SIZE
                && let Ok(ack) = AckFrame::from_bytes(&payload[..AckFrame::SIZE])
                && let Some(rel) = state.ensure_reliable_udp(key)
            {
                rel.on_ack_at(ack.ack_seq, ack.ack_bitfield, now_ms);
                let rtt_ms = rel.srtt_ms() as f32;
                let jitter_ms = rel.rttvar_ms() as f32;
                if let Some(entry) = state.peers.get(key) {
                    let _ = bus.commands.tx.try_send(SimCommand::PeerRtt {
                        peer_id: entry.peer_id.clone(),
                        rtt_ms,
                        jitter_ms,
                    });
                }
            }
            return;
        }
        if hdr.frame_flags().contains(FrameFlags::RELIABLE) {
            let Some(rel) = state.ensure_reliable_udp(key) else {
                return;
            };
            let (is_new, ack) = rel.on_receive(hdr.seq);
            let ack_pkt = encode_frame(Opcode::Ack, 0, hdr.seq, 0, ack.as_bytes(), tx_scratch);
            let _ = udp.try_send_to(remote, &ack_pkt);
            if !is_new {
                return;
            }
        }
        if hdr.opcode == Opcode::Delta as u8
            && hdr.flags == 0
            && pkt.len() >= DeltaFragHeader::SIZE
            && let Some(entry) = state.peers.get_mut(key)
        {
            let asm = entry.frag_assembler.get_or_insert_with(Default::default);
            asm.prune_expired(now_ms);
            if let Ok(Some(full)) = asm.push(pkt, now_ms)
                && let Some(pid) = state.ensure_bound(key, bus, default_room)
            {
                push_decoded_input(bus, state, key, pid, Via::NativeUdp, &full);
            }
            return;
        }
    }

    if let Some(pid) = state.ensure_bound(key, bus, default_room) {
        push_decoded_input(bus, state, key, pid, Via::NativeUdp, pkt);
    }
}

pub(crate) fn retransmit_reliable(state: &mut NetState, now_ms: u64, udp: &MioUdpTransport) {
    if state.reliable_count == 0 {
        return;
    }
    for (_, entry) in &mut state.peers {
        let PeerRoute::Udp(addr) = entry.route else {
            continue;
        };
        let Some(ref mut r_state) = entry.reliable_udp else {
            continue;
        };
        let rto = r_state.rto_ms();
        let resends = r_state.collect_retransmits(now_ms, rto, 8);
        if !resends.is_empty() {
            trace!(
                peer_id = %entry.peer_id,
                count = resends.len(),
                rto_ms = rto,
                "Reliable UDP RTO retransmit"
            );
        }
        for pkt in resends {
            let _ = udp.try_send_to(addr, &pkt);
        }
    }
}
