//! Pinned single-thread `mio` (UDP + WebRTC `str0m` + QUIC `quinn-proto` + WebSocket `tungstenite`) <-> `engine-bus` pump.

use std::io::IoSliceMut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::{BufMut, Bytes, BytesMut};
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, InputMsg, MAX_INPUT_BYTES, OutFrame, PeerId, Via};
use engine_manager::RoomRegistry;
use engine_net::{
    MioPoller, MioUdpTransport, MioWsListener, QuicEngine, RecvMeta, UDP_TOKEN, WS_LISTENER_TOKEN,
    candidate_addr,
};
use engine_webrtc_protocol::{
    FrameFlags, FrameHeader, HEARTBEAT_NONCE, MAX_FRAME, Opcode, decode_frame,
    encode_frame, fragment_frames, is_clock_nonce,
};
use engine_webrtc_protocol::state::tag;
use smallvec::{SmallVec, smallvec};
use str0m::Output as Str0mOutput;
use tracing::{debug, warn};

use super::demux::{PacketKind, PeerRoute, classify_packet};
use super::options::PumpOptions;
use super::quic::{drive_quic, handle_quic_packet};
use super::state::{CLOSE_GOING_AWAY, NetState, PeerEntry, PeerKey};
use super::udp::{handle_udp, retransmit_reliable};
use super::voice::NetVoiceRouter;
use super::webrtc::{drain_webrtc_controls, handle_webrtc_packet, poll_webrtc_peers};
use super::ws::{accept_ws_connections, handle_ws_token};

use engine_constants::server::{FAREWELL_COPIES, GC_INTERVAL_MS, MAX_PING_BYTES, PROBE_CHECK_MS, RX_BATCH};

pub enum WebRtcControl {
    Offer {
        peer_id: PeerId,
        sdp: String,
        /// The signaling client's address, which the connection counts against.
        address: Option<std::net::IpAddr>,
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
    push_decoded_input_inner(bus, state, key, player_id, via, raw, None);
}

pub(crate) fn push_decoded_input_bytes(
    bus: &Bus,
    state: &mut NetState,
    key: PeerKey,
    player_id: i64,
    via: Via,
    raw: Bytes,
) {
    if raw.is_empty() {
        return;
    }
    push_decoded_input_inner(bus, state, key, player_id, via, &raw, Some(&raw));
}

fn push_decoded_input_inner(
    bus: &Bus,
    state: &mut NetState,
    key: PeerKey,
    player_id: i64,
    via: Via,
    raw: &[u8],
    owned: Option<&Bytes>,
) {
    let to_bytes = |sub: &[u8]| -> Bytes {
        match owned {
            Some(b) => b.slice_ref(sub),
            None => Bytes::copy_from_slice(sub),
        }
    };
    let mut command = false;
    let (seq, payload) = if let Ok((hdr, body)) = decode_frame(raw) {
        match hdr.opcode() {
            Ok(Opcode::Input) => (hdr.seq, body),
            Ok(Opcode::Command) => {
                command = true;
                (hdr.seq, body)
            }
            Ok(Opcode::Voice) => {
                if allow_voice(state, key) {
                    state.voice_inbox.push((key, hdr.seq, to_bytes(body)));
                }
                return;
            }
            Ok(Opcode::Ping) => {
                if body.len() <= MAX_PING_BYTES
                    && allow_voice(state, key)
                    && let Some(entry) = state.peers.get_mut(key)
                {
                    entry.heartbeats |= matches!(entry.route, PeerRoute::Udp(_) | PeerRoute::Ws)
                        && body == HEARTBEAT_NONCE.to_le_bytes();
                    // A clock ping may add the client's view delay to its nonce.
                    let view_delay = match *body {
                        [a, b, c, d, low, high]
                            if is_clock_nonce(u32::from_le_bytes([a, b, c, d])) =>
                        {
                            Some(u16::from_le_bytes([low, high]))
                        }
                        _ => None,
                    };
                    let echoed = if view_delay.is_some() {
                        &body[..4]
                    } else {
                        body
                    };
                    let mut pong = Vec::with_capacity(9);
                    pong.put_u8(tag::PONG);
                    pong.put_slice(echoed);
                    // A client reads our clock from the answer to a nonce.
                    if echoed.len() == 4 {
                        let now_ms = (mono_ns() / 1_000_000) as u32;
                        pong.put_u32_le(now_ms);
                    }
                    bus.send_delta(OutFrame {
                        peer_id: entry.peer_id.clone(),
                        kind: FrameKind::Unreliable,
                        bytes: Bytes::from(pong),
                    });
                    if let Some(delay_ms) = view_delay {
                        state.report_view_delay(key, delay_ms, bus);
                    }
                }
                return;
            }
            Ok(Opcode::Leave) => {
                if let Some(entry) = state.peers.get_mut(key) {
                    entry.leaving = true;
                    state.departing.push(key);
                }
                return;
            }
            _ => return,
        }
    } else {
        // Direct binary / Colyseus-style 0x02 message input without FrameHeader
        // (e.g. standard WebSocket)
        (0, raw)
    };
    if payload.len() > MAX_INPUT_BYTES {
        debug!(len = payload.len(), "oversized input dropped");
        return;
    }
    bus.inputs.push(InputMsg {
        player_id,
        seq,
        payload: to_bytes(payload),
        arrival_ns: mono_ns(),
        via,
        command,
    });
}

/// Per-peer voice rate limit over one-second windows.
fn allow_voice(state: &mut NetState, key: PeerKey) -> bool {
    let limit = state.options.voice_packets_per_sec;
    let now_ms = mono_ns() / 1_000_000;
    let Some(entry) = state.peers.get_mut(key) else {
        return false;
    };
    if now_ms.saturating_sub(entry.voice_window_start) >= 1_000 {
        entry.voice_window_start = now_ms;
        entry.voice_in_window = 0;
    }
    entry.voice_in_window = entry.voice_in_window.saturating_add(1);
    entry.voice_in_window <= limit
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
    udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
    webrtc_ctrl_rx: Option<std::sync::mpsc::Receiver<WebRtcControl>>,
    ws_listener: Option<MioWsListener>,
    rooms: Option<Arc<RoomRegistry>>,
) {
    run_mio_udp_pump_with_options(
        udp,
        bus,
        default_room,
        shutdown,
        webrtc_ctrl_rx,
        ws_listener,
        rooms,
        PumpOptions::default(),
    );
}

/// Full pump: bridges plus admission rules and limits. Seat tickets can only be
/// checked when `rooms` is provided.
pub fn run_mio_udp_pump_with_options(
    mut udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
    webrtc_ctrl_rx: Option<std::sync::mpsc::Receiver<WebRtcControl>>,
    mut ws_listener: Option<MioWsListener>,
    rooms: Option<Arc<RoomRegistry>>,
    options: PumpOptions,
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

    // Must equal the advertised ICE candidate, also on a wildcard bind.
    let local_addr = candidate_addr(udp.local_addr());
    let start_time = Instant::now();
    let mut quic = QuicEngine::server_self_signed("localhost").ok();
    let mut state = NetState::with_options(options);
    let mut voice_router = NetVoiceRouter::new(Default::default());
    let mut last_gc_ms: u64 = 0;
    let mut last_probe_ms: u64 = 0;
    let mut last_rtx_ms: u64 = 0;

    let mut rx_bufs = vec![[0u8; 2048]; RX_BATCH];
    let mut recv_meta = [RecvMeta::default(); RX_BATCH];
    let mut tx_scratch = BytesMut::with_capacity(MAX_FRAME);
    let mut quic_scratch = BytesMut::with_capacity(2048);
    let mut udp_tx_batch: Vec<(std::net::SocketAddr, Bytes)> = Vec::with_capacity(64);
    let mut tx_seq: u16 = 0;
    let mut msg_id: u16 = 0;
    let mut ready_ws_tokens: SmallVec<[usize; 16]> = SmallVec::new();
    let mut ws_flushing: Vec<PeerKey> = Vec::new();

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

        state.flush_drops(&bus);
        drain_webrtc_controls(
            &mut state,
            &webrtc_ctrl_rx,
            local_addr,
            options.public_ip,
            now_ms,
            &bus,
        );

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
                                rooms.as_deref(),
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
                                rooms.as_deref(),
                                &mut quic,
                                &mut quic_scratch,
                            ),
                        }
                    }
                }
            }
        }

        // 2. Poll active WebRTC peers and QUIC timers; collect bind answers
        poll_webrtc_peers(
            &mut state,
            now,
            now_ms,
            &default_room,
            &udp,
            &bus,
            rooms.as_deref(),
        );
        drive_quic(
            &mut state,
            &mut quic,
            now,
            now_ms,
            &default_room,
            &udp,
            &bus,
            rooms.as_deref(),
        );
        for key in std::mem::take(&mut state.departing) {
            state.evict_peer(key, &bus, Some(&mut poller));
        }
        for key in state.poll_bindings(&bus, now_ms) {
            state.evict_peer(key, &bus, Some(&mut poller));
        }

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
                    let was_pending = ws.has_pending_write();
                    let _ = ws.send_binary(frame.bytes);
                    if ws.has_pending_write() && !was_pending {
                        ws_flushing.push(key);
                    }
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
            // Raw UDP provides reliability here; WebRTC and QUIC have their own.
            let is_raw_reliable = reliable && matches!(route, PeerRoute::Udp(_));
            if is_raw_reliable {
                let _ = state.ensure_reliable_udp(key);
            }
            let Some(entry) = state.peers.get_mut(key) else {
                continue;
            };
            let send_pkts = frame_outbound(
                entry,
                &frame.bytes,
                is_raw_reliable,
                &mut tx_seq,
                &mut msg_id,
                &mut tx_scratch,
            );
            match route {
                PeerRoute::Udp(addr) => {
                    for (seq, pkt) in send_pkts {
                        if is_raw_reliable
                            && let Some(ref mut r_state) = entry.reliable_udp
                            && !r_state.submit(seq, pkt.clone(), now_ms)
                        {
                            continue;
                        }
                        udp_tx_batch.push((addr, pkt));
                    }
                }
                PeerRoute::WebRtc => {
                    if let Some(ref mut rtc) = entry.webrtc {
                        for (_, pkt) in send_pkts {
                            let _ = rtc.send_data(reliable, &pkt);
                        }
                        while let Ok(Str0mOutput::Transmit(t)) = rtc.poll_once() {
                            let _ = udp.try_send_to(t.destination, &t.contents);
                        }
                    }
                }
                PeerRoute::Quic(handle) => {
                    if let Some(ref mut q) = quic {
                        for (_, pkt) in send_pkts {
                            if reliable {
                                let _ = q.send_reliable_stream(handle, &pkt);
                            } else {
                                let _ = q.send_datagram(handle, pkt);
                            }
                        }
                    }
                }
                PeerRoute::Ws => {}
            }
        }
        // Kicks come after the deltas so a farewell message still goes out.
        while let Ok(peer_id) = bus.kicks.rx.try_recv() {
            state.kick(&peer_id, &bus, Some(&mut poller), now_ms);
        }
        // Put queued QUIC output on the wire.
        drive_quic(
            &mut state,
            &mut quic,
            now,
            now_ms,
            &default_room,
            &udp,
            &bus,
            rooms.as_deref(),
        );
        ws_flushing.retain(|&key| {
            let Some(ws) = state.peers.get_mut(key).and_then(|e| e.ws.as_mut()) else {
                return false;
            };
            ws.flush();
            ws.has_pending_write()
        });
        // Encrypted connections' frames are sealed on their way out.
        udp_tx_batch.retain_mut(|(addr, packet)| {
            let Some(&key) = state.addr_peers.get(addr) else {
                return true;
            };
            match state.sealed(key, std::mem::take(packet)) {
                Some(sealed) => {
                    *packet = sealed;
                    true
                }
                None => false,
            }
        });
        if !udp_tx_batch.is_empty() {
            let refs: SmallVec<[(std::net::SocketAddr, &[u8]); 32]> =
                udp_tx_batch.iter().map(|(a, b)| (*a, b.as_ref())).collect();
            let sent = udp.try_send_batch(&refs);
            if sent < refs.len() {
                debug!(sent, total = refs.len(), "mio udp try_send_batch partial");
            }
        }

        send_farewells(&mut state, &udp);

        // 4. Retransmit unacked reliable Raw UDP packets (~10ms cadence)
        if state.reliable_count > 0 && now_ms.saturating_sub(last_rtx_ms) >= 10 {
            last_rtx_ms = now_ms;
            retransmit_reliable(&mut state, now_ms, &udp, &bus);
        }

        if let Some(ref registry) = rooms {
            for room in state.orphaned_reservations.drain(..) {
                registry.release_reservation(&room);
            }
        }

        // Round-trip samples, often enough that a quiet WebSocket peer answers a
        // ping before it idles out
        let probe_ms = state.options.rtt_probe_ms.min(state.options.idle_timeout_ms / 3);
        if now_ms.saturating_sub(last_probe_ms) >= probe_ms.min(PROBE_CHECK_MS) {
            last_probe_ms = now_ms;
            ws_flushing.extend(state.probe_peers(now_ms, probe_ms, &bus, quic.as_mut()));
        }

        // 5. Periodic dead-peer GC (evict crashed/idle UDP/WebRTC/QUIC/WS peers every 5s,
        // or often enough for shorter limits)
        let idle_ms = state.options.idle_timeout_ms;
        let gc_interval_ms = GC_INTERVAL_MS
            .min(state.options.heartbeat_idle_ms / 2)
            .min(idle_ms / 4);
        if now_ms.saturating_sub(last_gc_ms) >= gc_interval_ms {
            last_gc_ms = now_ms;
            state.gc_expired(now_ms, idle_ms, &bus, Some(&mut poller));
        }
    }

    // The server is shutting down.
    let seated: SmallVec<[PeerKey; 16]> = state
        .peers
        .iter()
        .filter(|(_, entry)| entry.bound_player.is_some())
        .map(|(key, _)| key)
        .collect();
    for key in seated {
        state.notify(key, CLOSE_GOING_AWAY);
        if let Some(ws) = state.peers.get_mut(key).and_then(|e| e.ws.as_mut()) {
            ws.close(CLOSE_GOING_AWAY);
        }
    }
    send_farewells(&mut state, &udp);
}

/// Send queued close notices. They cannot be acknowledged, as the peer is gone, so
/// each is repeated to survive loss.
fn send_farewells(state: &mut NetState, udp: &MioUdpTransport) {
    for (addr, notice) in state.farewells.drain(..) {
        for _ in 0..FAREWELL_COPIES {
            let _ = udp.try_send_to(addr, &notice);
        }
    }
}

/// Wrap an outbound payload into `(sequence, frame)` pairs for a datagram route.
fn frame_outbound(
    entry: &mut PeerEntry,
    payload: &[u8],
    reliable: bool,
    tx_seq: &mut u16,
    msg_id: &mut u16,
    scratch: &mut BytesMut,
) -> SmallVec<[(u16, Bytes); 4]> {
    let reliable_state = &mut entry.reliable_udp;
    let mut next_seq = || match reliable_state {
        Some(state) if reliable => state.next_tx_seq(),
        _ => {
            *tx_seq = tx_seq.wrapping_add(1);
            *tx_seq
        }
    };
    if payload.len() + FrameHeader::SIZE <= MAX_FRAME {
        let seq = next_seq();
        let flags = if reliable {
            FrameFlags::RELIABLE.bits()
        } else {
            0
        };
        return smallvec![(
            seq,
            encode_frame(Opcode::Delta, flags, seq, 0, payload, scratch)
        )];
    }
    *msg_id = msg_id.wrapping_add(1);
    match fragment_frames(*msg_id, reliable, payload, next_seq, scratch) {
        Ok(frames) => SmallVec::from_vec(frames),
        Err(err) => {
            warn!(len = payload.len(), %err, "outbound message too large");
            SmallVec::new()
        }
    }
}
