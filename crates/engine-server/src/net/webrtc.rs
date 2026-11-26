use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use engine_bus::{Bus, Via};
use engine_net::{MioUdpTransport, WebRtcPeer};
use engine_signaling::{SignalHub, SignalMsg};
use smallvec::SmallVec;
use str0m::{Event as Str0mEvent, Output as Str0mOutput};
use tokio_util::sync::CancellationToken;
use tracing::debug;

use super::demux::PeerRoute;
use super::pump::{WebRtcControl, push_decoded_input};
use super::state::{NetState, PeerKey};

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
                    if webrtc_tx
                        .send(WebRtcControl::Offer {
                            peer_id: from.clone(),
                            sdp,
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
    now_ms: u64,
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
                    let key = state.insert_peer(peer_id, PeerRoute::WebRtc, now_ms);
                    if let Some(entry) = state.peers.get_mut(key) {
                        if entry.webrtc.is_none() {
                            state.webrtc_count += 1;
                        }
                        entry.webrtc = Some(rtc);
                    }
                    let _ = reply.send(Ok(answer_sdp));
                }
                Err(e) => {
                    let _ = reply.send(Err(e.to_string()));
                }
            },
            WebRtcControl::Ice { peer_id, candidate } => {
                if let Some(&key) = state.peer_keys.get(&peer_id)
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
) {
    if state.webrtc_count == 0 {
        return;
    }
    let mut inbound: SmallVec<[(PeerKey, Vec<u8>); 8]> = SmallVec::new();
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
                Str0mOutput::Timeout(_) => break,
                _ => {}
            }
        }
    }
    for (key, data) in inbound {
        if let Some(pid) = state.ensure_bound(key, bus, default_room) {
            push_decoded_input(bus, state, key, pid, Via::Browser, &data);
        }
    }
}
