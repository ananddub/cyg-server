use std::net::SocketAddr;
use std::time::Instant;

use bytes::BytesMut;
use engine_bus::{Bus, PeerId, Via};
use engine_net::{MioUdpTransport, QuicEngine, QuicEvent};
use tracing::{info, warn};

use super::demux::PeerRoute;
use super::pump::push_decoded_input;
use super::state::NetState;

pub(crate) fn handle_quic_packet(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    now: Instant,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    quic: &mut Option<QuicEngine>,
    quic_scratch: &mut BytesMut,
) {
    let Some(q) = quic else { return };
    quic_scratch.clear();
    quic_scratch.extend_from_slice(pkt);
    let events = q.handle_datagram(remote, quic_scratch.split(), now);
    for ev in events {
        match ev {
            QuicEvent::Connected(handle) => {
                let peer_id = PeerId::from(format!("quic_{}", handle.0));
                info!(%peer_id, ?handle, %remote, "QUIC peer connected");
                state.insert_peer(peer_id, PeerRoute::Quic(handle), now_ms);
            }
            QuicEvent::Lost(handle, reason) => {
                warn!(?handle, ?reason, "QUIC peer connection lost");
                if let Some(&key) = state.quic_handles.get(&handle) {
                    state.evict_peer(key, bus, None);
                }
            }
            QuicEvent::Datagram { handle, bytes } | QuicEvent::StreamData { handle, bytes, .. } => {
                if let Some(&key) = state.quic_handles.get(&handle) {
                    if let Some(entry) = state.peers.get_mut(key) {
                        entry.last_seen = now_ms;
                    }
                    if let Some(pid) = state.ensure_bound(key, bus, default_room) {
                        push_decoded_input(bus, state, key, pid, Via::NativeUdp, &bytes);
                    }
                }
            }
        }
    }
    while let Some((dest, out_bytes)) = q.poll_outbox() {
        let _ = udp.try_send_to(dest, &out_bytes);
    }
}
