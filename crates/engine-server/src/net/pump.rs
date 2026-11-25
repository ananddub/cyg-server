//! Pinned single-thread `mio` UDP <-> (Raw CYG | WebRTC `str0m` | QUIC `quinn-proto`) <-> `engine-bus` pump.

use std::io::IoSliceMut;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, InputMsg, PeerId, SimCommand, Via};
use engine_net::{
    MioPoller, MioUdpTransport, QuicEngine, RecvMeta, ReliableUdpState, WebRtcPeer,
};
use engine_webrtc_protocol::{
    FragmentAssembler, FrameHeader, MAX_FRAME, Opcode, decode_frame, encode_frame, fragment_payload,
};
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use smallvec::{SmallVec, smallvec};
use str0m::Output as Str0mOutput;
use tracing::debug;

use super::demux::{PacketKind, PeerRoute, classify_packet};
use super::quic::handle_quic_packet;
use super::udp::{handle_udp, retransmit_reliable};
use super::webrtc::{drain_webrtc_controls, handle_webrtc_packet, poll_webrtc_peers};

const PEER_IDLE_TIMEOUT_MS: u64 = 30_000;
const GC_INTERVAL_MS: u64 = 5_000;

pub type WsPeers = Arc<scc::HashMap<PeerId, tokio::sync::mpsc::Sender<Bytes>>>;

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

pub(crate) fn push_decoded_input(bus: &Bus, player_id: i64, via: Via, raw: &[u8]) {
    let Ok((hdr, body)) = decode_frame(raw) else {
        return;
    };
    if matches!(hdr.opcode(), Ok(Opcode::Input)) {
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
    }
}

pub fn run_mio_udp_pump(
    udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
) {
    run_mio_udp_pump_with_bridges(udp, bus, default_room, shutdown, None, None);
}

pub fn run_mio_udp_pump_with_bridges(
    mut udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
    webrtc_ctrl_rx: Option<std::sync::mpsc::Receiver<WebRtcControl>>,
    ws_peers: Option<WsPeers>,
) {
    let Ok(mut poller) = MioPoller::new(128) else {
        return;
    };
    if poller.register_udp(&mut udp).is_err() {
        return;
    }

    let local_addr = udp.local_addr();
    let start_time = Instant::now();
    let mut quic = QuicEngine::server_self_signed("localhost").ok();
    let mut webrtc_peers: FxHashMap<PeerId, WebRtcPeer> = FxHashMap::default();
    let mut webrtc_addrs: FxHashMap<SocketAddr, PeerId> = FxHashMap::default();
    let mut quic_handles: FxHashMap<ConnectionHandle, PeerId> = FxHashMap::default();
    let mut addr_peers: FxHashMap<SocketAddr, PeerId> = FxHashMap::default();
    let mut bound_players: FxHashMap<PeerId, i64> = FxHashMap::default();
    let mut routes: FxHashMap<PeerId, PeerRoute> = FxHashMap::default();
    let mut reliable_udp: FxHashMap<PeerId, ReliableUdpState> = FxHashMap::default();
    let mut frag_assemblers: FxHashMap<PeerId, FragmentAssembler> = FxHashMap::default();
    let mut last_seen: FxHashMap<PeerId, u64> = FxHashMap::default();
    let mut last_gc_ms: u64 = 0;
    let mut last_rtx_ms: u64 = 0;

    const RX_BATCH: usize = 32;
    let mut rx_bufs = vec![[0u8; 2048]; RX_BATCH];
    let mut recv_meta = [RecvMeta::default(); RX_BATCH];
    let mut tx_scratch = BytesMut::with_capacity(MAX_FRAME);
    let mut tx_seq: u16 = 0;
    let mut msg_id: u16 = 0;

    while !shutdown.load(Ordering::Relaxed) && !bus.is_draining() {
        let _ = poller.poll_readable(Some(Duration::from_millis(1)));
        let now = Instant::now();
        let now_ms = start_time.elapsed().as_millis() as u64;

        drain_webrtc_controls(
            &webrtc_ctrl_rx,
            local_addr,
            now_ms,
            &mut webrtc_peers,
            &mut routes,
            &mut last_seen,
        );

        // 1. Batch-drain inbound UDP datagrams (recvmmsg + GRO) and demux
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
                            pkt,
                            remote,
                            now_ms,
                            &default_room,
                            &udp,
                            &bus,
                            &mut addr_peers,
                            &mut routes,
                            &mut reliable_udp,
                            &mut frag_assemblers,
                            &mut bound_players,
                            &mut last_seen,
                            &mut tx_scratch,
                        ),
                        PacketKind::WebRtc => handle_webrtc_packet(
                            pkt,
                            remote,
                            local_addr,
                            now,
                            now_ms,
                            &mut webrtc_peers,
                            &mut webrtc_addrs,
                            &mut routes,
                            &mut last_seen,
                        ),
                        PacketKind::Quic => handle_quic_packet(
                            pkt,
                            remote,
                            now,
                            now_ms,
                            &default_room,
                            &udp,
                            &bus,
                            &mut quic,
                            &mut quic_handles,
                            &mut routes,
                            &mut bound_players,
                            &mut last_seen,
                        ),
                    }
                }
            }
        }

        // 2. Poll active WebRTC peers
        poll_webrtc_peers(
            now,
            now_ms,
            &default_room,
            &udp,
            &bus,
            &mut webrtc_peers,
            &mut bound_players,
            &mut last_seen,
        );

        // 3. Drain outbound deltas -> Raw UDP | WebRTC | QUIC | WebSocket
        while let Ok(frame) = bus.deltas.rx.try_recv() {
            let Some(route) = routes.get(&frame.peer_id) else {
                if let Some(ref ws_map) = ws_peers
                    && let Some(ws_tx) = ws_map.get_sync(&frame.peer_id)
                {
                    let _ = ws_tx.try_send(frame.bytes);
                }
                continue;
            };
            let reliable = frame.kind == FrameKind::Reliable;
            let is_raw_reliable = reliable && matches!(route, PeerRoute::Udp(_));
            let flags = if is_raw_reliable { 1 } else { 0 };
            let seq = if is_raw_reliable {
                reliable_udp
                    .entry(frame.peer_id.clone())
                    .or_default()
                    .next_tx_seq()
            } else {
                tx_seq = tx_seq.wrapping_add(1);
                tx_seq
            };

            let single_pkt = if frame.bytes.len() + FrameHeader::SIZE <= MAX_FRAME {
                Some(encode_frame(
                    Opcode::Delta,
                    flags,
                    seq,
                    0,
                    &frame.bytes,
                    &mut tx_scratch,
                ))
            } else {
                None
            };
            let send_pkts: SmallVec<[Bytes; 4]> = if let Some(pkt) = single_pkt {
                smallvec![pkt]
            } else {
                msg_id = msg_id.wrapping_add(1);
                fragment_payload(msg_id, &frame.bytes)
                    .map(SmallVec::from_vec)
                    .unwrap_or_default()
            };

            match route {
                PeerRoute::Udp(addr) => {
                    for pkt in send_pkts {
                        if let Err(err) = udp.try_send_to(*addr, &pkt) {
                            debug!(?err, "mio udp try_send_to failed");
                        } else if is_raw_reliable
                            && let Some(r_state) = reliable_udp.get_mut(&frame.peer_id)
                        {
                            r_state.track_sent(seq, pkt, now_ms);
                        }
                    }
                }
                PeerRoute::WebRtc => {
                    if let Some(rtc) = webrtc_peers.get_mut(&frame.peer_id) {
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
                                let _ = q.send_reliable_stream(*handle, &pkt);
                            } else {
                                let _ = q.send_datagram(*handle, pkt);
                            }
                        }
                        while let Some((dest, out_bytes)) = q.poll_outbox() {
                            let _ = udp.try_send_to(dest, &out_bytes);
                        }
                    }
                }
            }
        }

        // 4. Retransmit unacked reliable Raw UDP packets (~10ms cadence)
        if !reliable_udp.is_empty() && now_ms.saturating_sub(last_rtx_ms) >= 10 {
            last_rtx_ms = now_ms;
            retransmit_reliable(now_ms, &udp, &routes, &mut reliable_udp);
        }

        // 5. Periodic dead-peer GC (evict crashed/idle UDP/WebRTC peers every 5s)
        if !last_seen.is_empty() && now_ms.saturating_sub(last_gc_ms) >= GC_INTERVAL_MS {
            last_gc_ms = now_ms;
            let mut expired: SmallVec<[PeerId; 16]> = SmallVec::new();
            last_seen.retain(|peer_id, seen_ms| {
                if now_ms.saturating_sub(*seen_ms) >= PEER_IDLE_TIMEOUT_MS {
                    expired.push(peer_id.clone());
                    false
                } else {
                    true
                }
            });
            for peer_id in expired {
                if let Some(PeerRoute::Udp(addr)) = routes.remove(&peer_id) {
                    addr_peers.remove(&addr);
                }
                reliable_udp.remove(&peer_id);
                frag_assemblers.remove(&peer_id);
                bound_players.remove(&peer_id);
                webrtc_peers.remove(&peer_id);
                if !webrtc_addrs.is_empty() {
                    webrtc_addrs.retain(|_, id| id != &peer_id);
                }
                let _ = bus.commands.tx.try_send(SimCommand::DropPeer { peer_id });
            }
        }
    }
}
