use std::net::SocketAddr;
use std::time::Instant;

use engine_bus::{Bus, PeerId, Via};
use engine_net::{MioUdpTransport, WebRtcPeer};
use rustc_hash::FxHashMap;
use str0m::{Event as Str0mEvent, Output as Str0mOutput};

use super::demux::{PeerRoute, ensure_bound};
use super::pump::{WebRtcControl, push_decoded_input};

pub(crate) fn drain_webrtc_controls(
    ctrl_rx: &Option<std::sync::mpsc::Receiver<WebRtcControl>>,
    local_addr: SocketAddr,
    now_ms: u64,
    webrtc_peers: &mut FxHashMap<PeerId, WebRtcPeer>,
    routes: &mut FxHashMap<PeerId, PeerRoute>,
    last_seen: &mut FxHashMap<PeerId, u64>,
) {
    let Some(rx) = ctrl_rx else { return };
    while let Ok(ctrl) = rx.try_recv() {
        match ctrl {
            WebRtcControl::Offer {
                peer_id,
                sdp,
                reply,
            } => match WebRtcPeer::from_offer(&sdp, &[local_addr]) {
                Ok((rtc, answer_sdp)) => {
                    webrtc_peers.insert(peer_id.clone(), rtc);
                    routes.insert(peer_id.clone(), PeerRoute::WebRtc);
                    last_seen.insert(peer_id, now_ms);
                    let _ = reply.send(Ok(answer_sdp));
                }
                Err(e) => {
                    let _ = reply.send(Err(e.to_string()));
                }
            },
            WebRtcControl::Ice { peer_id, candidate } => {
                if let Some(rtc) = webrtc_peers.get_mut(&peer_id) {
                    let _ = rtc.add_remote_candidate(&candidate);
                }
            }
        }
    }
}

pub(crate) fn handle_webrtc_packet(
    pkt: &[u8],
    remote: SocketAddr,
    local_addr: SocketAddr,
    now: Instant,
    now_ms: u64,
    webrtc_peers: &mut FxHashMap<PeerId, WebRtcPeer>,
    webrtc_addrs: &mut FxHashMap<SocketAddr, PeerId>,
    routes: &mut FxHashMap<PeerId, PeerRoute>,
    last_seen: &mut FxHashMap<PeerId, u64>,
) {
    if let Some(peer_id) = webrtc_addrs.get(&remote).cloned()
        && let Some(rtc) = webrtc_peers.get_mut(&peer_id)
    {
        last_seen.insert(peer_id, now_ms);
        let _ = rtc.accepts_and_handle(remote, local_addr, pkt, now);
    } else {
        for (peer_id, rtc) in webrtc_peers {
            if rtc
                .accepts_and_handle(remote, local_addr, pkt, now)
                .unwrap_or(false)
            {
                webrtc_addrs.insert(remote, peer_id.clone());
                routes.insert(peer_id.clone(), PeerRoute::WebRtc);
                last_seen.insert(peer_id.clone(), now_ms);
                break;
            }
        }
    }
}

pub(crate) fn poll_webrtc_peers(
    now: Instant,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    webrtc_peers: &mut FxHashMap<PeerId, WebRtcPeer>,
    bound_players: &mut FxHashMap<PeerId, i64>,
    last_seen: &mut FxHashMap<PeerId, u64>,
) {
    for (peer_id, rtc) in webrtc_peers {
        let _ = rtc.handle_timeout(now);
        while let Ok(out) = rtc.poll_once() {
            match out {
                Str0mOutput::Transmit(t) => {
                    let _ = udp.try_send_to(t.destination, &t.contents);
                }
                Str0mOutput::Event(Str0mEvent::ChannelData(data)) => {
                    last_seen.insert(peer_id.clone(), now_ms);
                    if let Some(pid) = ensure_bound(bus, peer_id, default_room, bound_players) {
                        push_decoded_input(bus, pid, Via::Browser, &data.data);
                    }
                }
                Str0mOutput::Timeout(_) => break,
                _ => {}
            }
        }
    }
}
