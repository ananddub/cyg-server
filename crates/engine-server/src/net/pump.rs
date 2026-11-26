//! Pinned single-thread `mio` (UDP + WebRTC `str0m` + QUIC `quinn-proto` + WebSocket `tungstenite`) <-> `engine-bus` pump.

use std::io::IoSliceMut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, InputMsg, PeerId, Via};
use engine_manager::RoomRegistry;
use engine_net::{
    MioPoller, MioUdpTransport, MioWsListener, QuicEngine, RecvMeta, UDP_TOKEN, WS_LISTENER_TOKEN,
};
use engine_webrtc_protocol::{
    FrameFlags, FrameHeader, MAX_FRAME, Opcode, decode_frame, encode_frame, fragment_payload,
};
use smallvec::{SmallVec, smallvec};
use str0m::Output as Str0mOutput;
use tracing::debug;

use super::demux::{PacketKind, PeerRoute, classify_packet};
use super::quic::handle_quic_packet;
use super::state::{NetState, PeerKey};
use super::udp::{handle_udp, retransmit_reliable};
use super::voice::NetVoiceRouter;
use super::webrtc::{drain_webrtc_controls, handle_webrtc_packet, poll_webrtc_peers};
use super::ws::{accept_ws_connections, handle_ws_token};

const PEER_IDLE_TIMEOUT_MS: u64 = 30_000;
const GC_INTERVAL_MS: u64 = 5_000;

pub enum WebRtcControl {
    Offer {
        peer_id: PeerId,
        sdp: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Ice {
        peer_id: PeerId,
        candidate: String,
    },
}

pub(crate) fn push_decoded_input(
    bus: &Bus,
    state: &mut NetState,
    key: PeerKey,
    player_id: i64,
    via: Via,
    raw: &[u8],
) {
    if raw.is_empty() {
        return;
    }
    if let Ok((hdr, body)) = decode_frame(raw) {
        match hdr.opcode() {
            Ok(Opcode::Input) => {
                let mut payload = [0u8; 20];
                let copy_len = body.len().min(20);
                payload[..copy_len].copy_from_slice(&body[..copy_len]);
                bus.inputs.push(InputMsg {
                    player_id,
                    seq: hdr.seq,
                    payload,
                    arrival_ns: mono_ns(),
                    via,
                });
                return;
            }
            Ok(Opcode::Voice) => {
                state
                    .voice_inbox
                    .push((key, hdr.seq, Bytes::copy_from_slice(body)));
                return;
            }
            _ => return,
        }
    }
    // Direct binary / Colyseus-style 0x02 message input without FrameHeader (e.g. standard WebSocket)
    let mut payload = [0u8; 20];
    let copy_len = raw.len().min(20);
    payload[..copy_len].copy_from_slice(&raw[..copy_len]);
    bus.inputs.push(InputMsg {
        player_id,
        seq: 0,
        payload,
        arrival_ns: mono_ns(),
        via,
    });
}

pub fn run_mio_udp_pump(
    udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
) {
    run_mio_udp_pump_with_bridges(udp, bus, default_room, shutdown, None, None, None);
}

pub fn run_mio_udp_pump_with_bridges(
    mut udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
    webrtc_ctrl_rx: Option<std::sync::mpsc::Receiver<WebRtcControl>>,
    mut ws_listener: Option<MioWsListener>,
    rooms: Option<Arc<RoomRegistry>>,
) {
    let Ok(mut poller) = MioPoller::new(128) else {
        return;
    };
    if poller.register_udp(&mut udp).is_err() {
        return;
    }
    if let Some(ref mut ws_l) = ws_listener {
        let _ = poller.register_readable(ws_l.listener_mut(), WS_LISTENER_TOKEN.0);
    }

    let local_addr = udp.local_addr();
    let start_time = Instant::now();
    let mut quic = QuicEngine::server_self_signed("localhost").ok();
    let mut state = NetState::new();
    let mut voice_router = NetVoiceRouter::new(Default::default());
    let mut last_gc_ms: u64 = 0;
    let mut last_rtx_ms: u64 = 0;

    const RX_BATCH: usize = 32;
    let mut rx_bufs = vec![[0u8; 2048]; RX_BATCH];
    let mut recv_meta = [RecvMeta::default(); RX_BATCH];
    let mut tx_scratch = BytesMut::with_capacity(MAX_FRAME);
    let mut quic_scratch = BytesMut::with_capacity(2048);
    let mut udp_tx_batch: Vec<(std::net::SocketAddr, Bytes)> = Vec::with_capacity(64);
    let mut tx_seq: u16 = 0;
    let mut msg_id: u16 = 0;
    let mut ready_ws_tokens: SmallVec<[usize; 16]> = SmallVec::new();

    while !shutdown.load(Ordering::Relaxed) && !bus.is_draining() {
        let mut udp_ready = false;
        let mut ws_accept_ready = false;
        ready_ws_tokens.clear();

        let _ = poller.poll_tokens(Some(Duration::from_millis(1)), |tok, readable, _| {
            if !readable {
                return;
            }
            if tok == UDP_TOKEN {
                udp_ready = true;
            } else if tok == WS_LISTENER_TOKEN {
                ws_accept_ready = true;
            } else {
                ready_ws_tokens.push(tok.0);
            }
        });

        let now = Instant::now();
        let now_ms = start_time.elapsed().as_millis() as u64;

        drain_webrtc_controls(&mut state, &webrtc_ctrl_rx, local_addr, now_ms);

        // 1a. Accept pending mio WebSocket TCP connections
        if ws_accept_ready && let Some(ref ws_l) = ws_listener {
            accept_ws_connections(
                &mut state,
                ws_l,
                &mut poller,
                rooms.as_deref(),
                &default_room,
                &bus,
                now_ms,
            );
        }

        // 1b. Drain ready mio WebSocket connections
        for &tok in &ready_ws_tokens {
            handle_ws_token(
                &mut state,
                tok,
                &mut poller,
                rooms.as_deref(),
                &default_room,
                &bus,
                now_ms,
            );
        }

        // 1c. Batch-drain inbound UDP datagrams (recvmmsg + GRO) and demux
        if udp_ready {
            loop {
                let mut io_slices: [IoSliceMut<'_>; RX_BATCH] = {
                    let mut iter = rx_bufs.iter_mut();
                    std::array::from_fn(|_| IoSliceMut::new(iter.next().unwrap()))
                };
                let Ok(count) = udp.try_recv_batch(&mut io_slices, &mut recv_meta) else {
                    break;
                };
                if count == 0 {
                    break;
                }
                for i in 0..count {
                    let meta = recv_meta[i];
                    let remote = meta.addr;
                    let stride = if meta.stride == 0 {
                        meta.len
                    } else {
                        meta.stride
                    };
                    for pkt in rx_bufs[i][..meta.len].chunks(stride.max(1)) {
                        match classify_packet(pkt) {
                            PacketKind::Udp => handle_udp(
                                &mut state,
                                pkt,
                                remote,
                                now_ms,
                                &default_room,
                                &udp,
                                &bus,
                                &mut tx_scratch,
                            ),
                            PacketKind::WebRtc => handle_webrtc_packet(
                                &mut state,
                                pkt,
                                remote,
                                local_addr,
                                now,
                                now_ms,
                            ),
                            PacketKind::Quic => handle_quic_packet(
                                &mut state,
                                pkt,
                                remote,
                                now,
                                now_ms,
                                &default_room,
                                &udp,
                                &bus,
                                &mut quic,
                                &mut quic_scratch,
                            ),
                        }
                    }
                }
            }
        }

        // 2. Poll active WebRTC peers
        poll_webrtc_peers(&mut state, now, now_ms, &default_room, &udp, &bus);

        // 3. Drain outbound deltas + direct 3D spatial voice routing -> Raw UDP (batched sendmmsg) | WebRTC | QUIC | mio WebSocket
        udp_tx_batch.clear();
        voice_router.drain_commands(&bus);
        voice_router.route_inbox(&mut state, &udp, &mut quic, &mut udp_tx_batch);
        while let Ok(frame) = bus.deltas.rx.try_recv() {
            let Some(&key) = state.peer_keys.get(&frame.peer_id) else {
                continue;
            };
            let Some(route) = state.peers.get(key).map(|e| e.route) else {
                continue;
            };
            if matches!(route, PeerRoute::Ws) {
                let closed = if let Some(entry) = state.peers.get_mut(key)
                    && let Some(ref mut ws) = entry.ws
                {
                    let _ = ws.send_binary(frame.bytes);
                    ws.is_closed()
                } else {
                    false
                };
                if closed {
                    state.evict_peer(key, &bus, Some(&mut poller));
                }
                continue;
            }

            let reliable = frame.kind == FrameKind::Reliable;
            let is_raw_reliable = reliable && matches!(route, PeerRoute::Udp(_));
            let flags = if is_raw_reliable {
                FrameFlags::RELIABLE.bits()
            } else {
                0
            };
            let seq = if is_raw_reliable {
                state
                    .ensure_reliable_udp(key)
                    .map(|r| r.next_tx_seq())
                    .unwrap_or(0)
            } else {
                tx_seq = tx_seq.wrapping_add(1);
                tx_seq
            };

            let send_pkts: SmallVec<[Bytes; 4]> =
                if frame.bytes.len() + FrameHeader::SIZE <= MAX_FRAME {
                    smallvec![encode_frame(
                        Opcode::Delta,
                        flags,
                        seq,
                        0,
                        &frame.bytes,
                        &mut tx_scratch,
                    )]
                } else {
                    msg_id = msg_id.wrapping_add(1);
                    fragment_payload(msg_id, &frame.bytes)
                        .map(SmallVec::from_vec)
                        .unwrap_or_default()
                };

            let Some(entry) = state.peers.get_mut(key) else {
                continue;
            };
            match route {
                PeerRoute::Udp(addr) => {
                    for pkt in send_pkts {
                        if is_raw_reliable
                            && let Some(ref mut r_state) = entry.reliable_udp
                        {
                            r_state.track_sent(seq, pkt.clone(), now_ms);
                        }
                        udp_tx_batch.push((addr, pkt));
                    }
                }
                PeerRoute::WebRtc => {
                    if let Some(ref mut rtc) = entry.webrtc {
                        for pkt in send_pkts {
                            let _ = rtc.send_data(reliable, &pkt);
                        }
                        while let Ok(Str0mOutput::Transmit(t)) = rtc.poll_once() {
                            let _ = udp.try_send_to(t.destination, &t.contents);
                        }
                    }
                }
                PeerRoute::Quic(handle) => {
                    if let Some(ref mut q) = quic {
                        for pkt in send_pkts {
                            if reliable {
                                let _ = q.send_reliable_stream(handle, &pkt);
                            } else {
                                let _ = q.send_datagram(handle, pkt);
                            }
                        }
                        while let Some((dest, out_bytes)) = q.poll_outbox() {
                            let _ = udp.try_send_to(dest, &out_bytes);
                        }
                    }
                }
                PeerRoute::Ws => {}
            }
        }
        if !udp_tx_batch.is_empty() {
            let refs: SmallVec<[(std::net::SocketAddr, &[u8]); 32]> =
                udp_tx_batch.iter().map(|(a, b)| (*a, b.as_ref())).collect();
            let sent = udp.try_send_batch(&refs);
            if sent < refs.len() {
                debug!(sent, total = refs.len(), "mio udp try_send_batch partial");
            }
        }

        // 4. Retransmit unacked reliable Raw UDP packets (~10ms cadence)
        if state.reliable_count > 0 && now_ms.saturating_sub(last_rtx_ms) >= 10 {
            last_rtx_ms = now_ms;
            retransmit_reliable(&mut state, now_ms, &udp);
        }

        // 5. Periodic dead-peer GC (evict crashed/idle UDP/WebRTC/QUIC/WS peers every 5s)
        if now_ms.saturating_sub(last_gc_ms) >= GC_INTERVAL_MS {
            last_gc_ms = now_ms;
            state.gc_expired(now_ms, PEER_IDLE_TIMEOUT_MS, &bus, Some(&mut poller));
        }
    }
}
