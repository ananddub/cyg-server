use std::net::SocketAddr;
use std::time::Instant;

use bytes::BytesMut;
use engine_bus::{Bus, PeerId, Via};
use engine_manager::RoomRegistry;
use engine_net::{MioUdpTransport, QuicEngine, QuicEvent};
use engine_webrtc_protocol::{FrameFlags, decode_frame};
use tracing::{info, warn};

use super::demux::PeerRoute;
use super::state::NetState;
use super::udp::deliver_datagram_bytes;

pub(crate) fn handle_quic_packet(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now: Instant,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
    quic: &mut Option<QuicEngine>,
    quic_scratch: &mut BytesMut,
) {
    let Some(q) = quic else { return };
    quic_scratch.clear();
    quic_scratch.extend_from_slice(pkt);
    let events = q.handle_datagram(remote, quic_scratch.split(), now);
    handle_quic_events(state, q, events, now, now_ms, default_room, bus, rooms);
    flush_quic(q, udp);
}

/// Close evicted connections, drive QUIC timers and send everything queued.
pub(crate) fn drive_quic(
    state: &mut NetState,
    quic: &mut Option<QuicEngine>,
    now: Instant,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) {
    let Some(q) = quic else { return };
    for handle in std::mem::take(&mut state.quic_closing) {
        q.close(handle, now);
    }
    let events = q.tick(now);
    handle_quic_events(state, q, events, now, now_ms, default_room, bus, rooms);
    flush_quic(q, udp);
}

fn flush_quic(q: &mut QuicEngine, udp: &MioUdpTransport) {
    while let Some((dest, out_bytes)) = q.poll_outbox() {
        let _ = udp.try_send_to(dest, &out_bytes);
    }
}

fn handle_quic_events(
    state: &mut NetState,
    q: &mut QuicEngine,
    events: Vec<QuicEvent>,
    now: Instant,
    now_ms: u64,
    default_room: &str,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) {
    for ev in events {
        match ev {
            QuicEvent::Connected(handle) => {
                let address = q.remote_address(handle).map(|remote| remote.ip());
                if state.is_full() || address.is_some_and(|ip| !state.may_connect(ip)) {
                    q.close(handle, now);
                    continue;
                }
                // Handles are recycled by quinn; identities must not be.
                let peer_id = PeerId::from(format!("quic_{}", state.next_connection_id()));
                info!(%peer_id, ?handle, "QUIC peer connected");
                let key = state.insert_peer(peer_id, PeerRoute::Quic(handle), now_ms);
                if let Some(ip) = address {
                    state.count_address(key, ip);
                }
            }
            QuicEvent::Lost(handle, reason) => {
                warn!(?handle, ?reason, "QUIC peer connection lost");
                if let Some(&key) = state.quic_handles.get(&handle) {
                    state.evict_peer(key, bus, None);
                    state.quic_closing.retain(|h| *h != handle);
                }
            }
            QuicEvent::Datagram { handle, bytes } | QuicEvent::StreamData { handle, bytes, .. } => {
                if let Some(&key) = state.quic_handles.get(&handle) {
                    // Fragments arrive as separate datagrams or streams.
                    let Some(entry) = state.peers.get_mut(key) else {
                        continue;
                    };
                    entry.last_seen = now_ms;
                    let mut message = bytes;
                    if let Ok((hdr, body)) = decode_frame(&message)
                        && hdr.frame_flags().contains(FrameFlags::FRAGMENTED)
                    {
                        let asm = entry.frag_assembler.get_or_insert_with(Default::default);
                        match asm.push(body, now_ms) {
                            Ok(Some(full)) => message = full,
                            _ => continue,
                        }
                    }
                    deliver_datagram_bytes(
                        state,
                        key,
                        message,
                        now_ms,
                        default_room,
                        bus,
                        rooms,
                        Via::NativeUdp,
                    );
                }
            }
        }
    }
}
