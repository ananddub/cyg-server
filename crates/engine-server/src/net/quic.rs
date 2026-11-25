use std::net::SocketAddr;
use std::time::Instant;

use bytes::BytesMut;
use engine_bus::{Bus, PeerId, Via};
use engine_net::{MioUdpTransport, QuicEngine, QuicEvent};
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use tracing::{info, warn};

use super::demux::{PeerRoute, ensure_bound};
use super::pump::push_decoded_input;

pub(crate) fn handle_quic_packet(
    pkt: &[u8],
    remote: SocketAddr,
    now: Instant,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    quic: &mut Option<QuicEngine>,
    quic_handles: &mut FxHashMap<ConnectionHandle, PeerId>,
    routes: &mut FxHashMap<PeerId, PeerRoute>,
    bound_players: &mut FxHashMap<PeerId, i64>,
    last_seen: &mut FxHashMap<PeerId, u64>,
) {
    let Some(q) = quic else { return };
    let events = q.handle_datagram(remote, BytesMut::from(pkt), now);
    for ev in events {
        match ev {
            QuicEvent::Connected(handle) => {
                let peer_id = PeerId::from(format!("quic_{}", handle.0));
                info!(%peer_id, ?handle, %remote, "QUIC peer connected");
                quic_handles.insert(handle, peer_id.clone());
                routes.insert(peer_id.clone(), PeerRoute::Quic(handle));
                last_seen.insert(peer_id, now_ms);
            }
            QuicEvent::Lost(handle, reason) => {
                warn!(?handle, ?reason, "QUIC peer connection lost");
                if let Some(peer_id) = quic_handles.remove(&handle) {
                    routes.remove(&peer_id);
                    bound_players.remove(&peer_id);
                    last_seen.remove(&peer_id);
                }
            }
            QuicEvent::Datagram { handle, bytes } | QuicEvent::StreamData { handle, bytes, .. } => {
                if let Some(peer_id) = quic_handles.get(&handle) {
                    last_seen.insert(peer_id.clone(), now_ms);
                    if let Some(pid) = ensure_bound(bus, peer_id, default_room, bound_players) {
                        push_decoded_input(bus, pid, Via::NativeUdp, &bytes);
                    }
                }
            }
        }
    }
    while let Some((dest, out_bytes)) = q.poll_outbox() {
        let _ = udp.try_send_to(dest, &out_bytes);
    }
}
