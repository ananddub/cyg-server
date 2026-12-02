use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use engine_bus::{Bus, PeerId, Via};
use engine_manager::RoomRegistry;
use bytes::Bytes;
use engine_net::{MioUdpTransport, WebRtcPeer, announced_candidates};
use engine_webrtc_protocol::{FrameFlags, decode_frame};
use engine_signaling::{SignalHub, SignalMsg};
use smallvec::SmallVec;
use str0m::{Event as Str0mEvent, Output as Str0mOutput};
use tokio_util::sync::CancellationToken;
use tracing::debug;

use super::demux::PeerRoute;
use super::pump::WebRtcControl;
use super::state::{NetState, PeerKey};
use super::udp::deliver_datagram_bytes;

/// Bridge `SignalHub` SDP/ICE messages to the pinned `mio` network thread.
pub(crate) fn spawn_signaling_bridge(
    signaling: Arc<SignalHub>,
    webrtc_tx: std::sync::mpsc::Sender<WebRtcControl>,
    cancel: CancellationToken,
) {
    let mut sig_rx = signaling.attach_server_sink();
    tokio::spawn(async move {
        loop {
            let msg = tokio::select! {
                _ = cancel.cancelled() => break,
                m = sig_rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                }
            };
            match msg {
                SignalMsg::Offer { from, sdp, .. } => {
                    let (reply_tx, reply_rx) = oneshot::channel();
                    let address = signaling.address_of(from.as_str()).await;
                    if webrtc_tx
                        .send(WebRtcControl::Offer {
                            peer_id: from.clone(),
                            sdp,
                            address,
                            reply: reply_tx,
                        })
                        .is_ok()
                        && let Ok(Ok(answer_sdp)) = reply_rx.await
                    {
                        debug!(peer = %from, "WebRTC SDP offer accepted, sending answer");
                        let _ = signaling
                            .send_to(
                                from.as_str(),
                                SignalMsg::Answer {
                                    from: "server".into(),
                                    to: from.clone(),
                                    sdp: answer_sdp,
                                },
                            )
                            .await;
                    }
                }
                SignalMsg::Ice {
                    from, candidate, ..
                } => {
                    let _ = webrtc_tx.send(WebRtcControl::Ice {
                        peer_id: from,
                        candidate,
                    });
                }
                _ => {}
            }
        }
    });
}

pub(crate) fn drain_webrtc_controls(
    state: &mut NetState,
    ctrl_rx: &Option<std::sync::mpsc::Receiver<WebRtcControl>>,
    local_addr: SocketAddr,
    public_ip: Option<std::net::IpAddr>,
    now_ms: u64,
    bus: &Bus,
) {
    let Some(rx) = ctrl_rx else { return };
    while let Ok(ctrl) = rx.try_recv() {
        match ctrl {
            WebRtcControl::Offer {
                peer_id,
                sdp,
                address,
                reply,
            } => {
                // One live session per signaling identity.
                if let Some(old) = state.rtc_signals.get(&peer_id).copied() {
                    state.evict_peer(old, bus, None);
                }
                if state.is_full() || address.is_some_and(|ip| !state.may_connect(ip)) {
                    let _ = reply.send(Err("connection limit reached".into()));
                    continue;
                }
                match WebRtcPeer::from_offer(&sdp, &announced_candidates(local_addr, public_ip)) {
                    Ok((rtc, answer_sdp)) => {
                        // Namespaced and numbered, so a signaling client can never
                        // name (and take over) another peer's session.
                        let id = PeerId::from(format!(
                            "rtc_{}_{}",
                            state.next_connection_id(),
                            peer_id
                        ));
                        let key = state.insert_peer(id, PeerRoute::WebRtc, now_ms);
                        if let Some(ip) = address {
                            state.count_address(key, ip);
                        }
                        state.rtc_signals.insert(peer_id, key);
                        if let Some(entry) = state.peers.get_mut(key) {
                            state.webrtc_count += 1;
                            entry.webrtc = Some(rtc);
                        }
                        let _ = reply.send(Ok(answer_sdp));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e.to_string()));
                    }
                }
            }
            WebRtcControl::Ice { peer_id, candidate } => {
                if let Some(&key) = state.rtc_signals.get(&peer_id)
                    && let Some(entry) = state.peers.get_mut(key)
                    && let Some(ref mut rtc) = entry.webrtc
                {
                    let _ = rtc.add_remote_candidate(&candidate);
                }
            }
        }
    }
}

pub(crate) fn handle_webrtc_packet(
    state: &mut NetState,
    pkt: &[u8],
    remote: SocketAddr,
    local_addr: SocketAddr,
    now: Instant,
    now_ms: u64,
) {
    if state.webrtc_count == 0 {
        return;
    }
    if let Some(&key) = state.webrtc_addrs.get(&remote)
        && let Some(entry) = state.peers.get_mut(key)
        && let Some(ref mut rtc) = entry.webrtc
    {
        entry.last_seen = now_ms;
        let _ = rtc.accepts_and_handle(remote, local_addr, pkt, now);
        return;
    }
    let mut matched: Option<PeerKey> = None;
    for (key, entry) in &mut state.peers {
        if let Some(ref mut rtc) = entry.webrtc
            && rtc
                .accepts_and_handle(remote, local_addr, pkt, now)
                .unwrap_or(false)
        {
            entry.last_seen = now_ms;
            matched = Some(key);
            break;
        }
    }
    if let Some(key) = matched {
        state.webrtc_addrs.insert(remote, key);
    }
}

pub(crate) fn poll_webrtc_peers(
    state: &mut NetState,
    now: Instant,
    now_ms: u64,
    default_room: &str,
    udp: &MioUdpTransport,
    bus: &Bus,
    rooms: Option<&RoomRegistry>,
) {
    if state.webrtc_count == 0 {
        return;
    }
    let mut inbound: SmallVec<[(PeerKey, Vec<u8>); 8]> = SmallVec::new();
    let mut round_trips: SmallVec<[(PeerKey, f32); 4]> = SmallVec::new();
    let mut closed: SmallVec<[PeerKey; 4]> = SmallVec::new();
    for (key, entry) in &mut state.peers {
        let Some(ref mut rtc) = entry.webrtc else {
            continue;
        };
        let _ = rtc.handle_timeout(now);
        while let Ok(out) = rtc.poll_once() {
            match out {
                Str0mOutput::Transmit(t) => {
                    let _ = udp.try_send_to(t.destination, &t.contents);
                }
                Str0mOutput::Event(Str0mEvent::ChannelData(data)) => {
                    entry.last_seen = now_ms;
                    inbound.push((key, data.data));
                }
                // Timed by the ICE checks the client's network stack answers.
                Str0mOutput::Event(Str0mEvent::PeerStats(stats)) => {
                    if let Some(rtt) = stats
                        .selected_candidate_pair
                        .and_then(|pair| pair.current_round_trip_time)
                    {
                        round_trips.push((key, rtt.as_secs_f32() * 1_000.0));
                    }
                }
                // The browser closed a data channel (a closed tab or a closed peer connection): the
                // peer is gone, so end it now instead of after the idle timeout (~30 s) of a silent one.
                Str0mOutput::Event(Str0mEvent::ChannelClose(_)) => {
                    if !closed.contains(&key) {
                        closed.push(key);
                    }
                }
                Str0mOutput::Timeout(_) => break,
                _ => {}
            }
        }
    }
    for (key, sample_ms) in round_trips {
        state.record_rtt(key, sample_ms, bus, now_ms);
    }
    for (key, data) in inbound {
        let Some(entry) = state.peers.get_mut(key) else {
            continue;
        };
        let mut message = Bytes::from(data);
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
            Via::Browser,
        );
    }
    // After the frames that came with it, so a `Leave` sent just before closing still counts as consented.
    for key in closed {
        state.evict_peer(key, bus, None);
    }
}
