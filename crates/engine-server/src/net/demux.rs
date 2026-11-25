use std::net::SocketAddr;

use engine_bus::{Bus, PeerId, SimCommand};
use engine_webrtc_protocol::FrameHeader;
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketKind {
    Udp,
    WebRtc,
    Quic,
}

/// RFC 5764 / RFC 7983 + QUIC long-header demuxing based on leading bytes.
#[inline]
pub fn classify_packet(pkt: &[u8]) -> PacketKind {
    if pkt.is_empty() {
        return PacketKind::Udp;
    }
    let is_stun = pkt.len() >= 20 && pkt[4..8] == [0x21, 0x12, 0xA4, 0x42];
    let is_dtls = (20..=63).contains(&pkt[0]);
    if is_stun || is_dtls {
        return PacketKind::WebRtc;
    }
    if pkt.len() >= FrameHeader::SIZE && (1..=7).contains(&pkt[0]) {
        return PacketKind::Udp;
    }
    PacketKind::Quic
}

pub enum PeerRoute {
    Udp(SocketAddr),
    WebRtc,
    Quic(ConnectionHandle),
}

pub(crate) fn ensure_bound(
    bus: &Bus,
    peer_id: &PeerId,
    room: &str,
    bound: &mut FxHashMap<PeerId, i64>,
) -> Option<i64> {
    if let Some(&pid) = bound.get(peer_id) {
        return Some(pid);
    }
    let (tx, rx) = oneshot::channel();
    if bus
        .commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: peer_id.clone(),
            room: room.into(),
            reply: tx,
        })
        .is_err()
    {
        return None;
    }
    let pid = rx.recv_timeout(std::time::Duration::from_millis(25)).ok()?;
    if pid > 0 {
        bound.insert(peer_id.clone(), pid);
        Some(pid)
    } else {
        None
    }
}
