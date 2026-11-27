use std::net::SocketAddr;

use engine_webrtc_protocol::FrameHeader;
use engine_webrtc_protocol::secure::{SECURE_DATA, SECURE_HELLO};
use quinn_proto::ConnectionHandle;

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
    // Encrypted raw UDP; the first bytes below 20 belong to nobody else here.
    if pkt.len() >= FrameHeader::SIZE && (SECURE_HELLO..=SECURE_DATA).contains(&pkt[0]) {
        return PacketKind::Udp;
    }
    let is_stun = pkt.len() >= 20 && pkt[4..8] == [0x21, 0x12, 0xA4, 0x42];
    let is_dtls = (20..=63).contains(&pkt[0]);
    if is_stun || is_dtls {
        return PacketKind::WebRtc;
    }
    if pkt.len() >= FrameHeader::SIZE && (1..=11).contains(&pkt[0]) {
        return PacketKind::Udp;
    }
    PacketKind::Quic
}

#[derive(Clone, Copy)]
pub enum PeerRoute {
    Udp(SocketAddr),
    WebRtc,
    Quic(ConnectionHandle),
    Ws,
}
