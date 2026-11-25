//! Pinned single-thread `mio` UDP <-> (Raw CYG | WebRTC `str0m` | QUIC `quinn-proto`) <-> `engine-bus` demuxing pump.
//! Zero Tokio scheduler overhead and zero cross-thread locks on the hot packet path.

use std::io::IoSliceMut;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, InputMsg, PeerId, SimCommand, Via};
use engine_net::{
    MioPoller, MioUdpTransport, QuicEngine, QuicEvent, RecvMeta, ReliableUdpState, WebRtcPeer,
};
use engine_webrtc_protocol::{
    AckFrame, DeltaFragHeader, FragmentAssembler, FrameHeader, MAX_FRAME, Opcode, decode_frame,
    encode_frame, fragment_payload,
};
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use smallvec::{SmallVec, smallvec};
use str0m::{Event as Str0mEvent, Output as Str0mOutput};
use tracing::{debug, info, trace, warn};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketKind {
    RawCyg,
    WebRtc,
    Quic,
}

/// RFC 5764 / RFC 7983 + QUIC long-header demuxing based on leading bytes.
#[inline]
pub fn classify_packet(pkt: &[u8]) -> PacketKind {
    if pkt.is_empty() {
        return PacketKind::RawCyg;
    }
    // STUN magic cookie 0x2112A442 at bytes 4..8, or DTLS content types 20..=63
    let is_stun = pkt.len() >= 20 && pkt[4..8] == [0x21, 0x12, 0xA4, 0x42];
    let is_dtls = (20..=63).contains(&pkt[0]);
    if is_stun || is_dtls {
        return PacketKind::WebRtc;
    }
    // CYG Raw Wire Opcode 1..=7
    if pkt.len() >= FrameHeader::SIZE && (1..=7).contains(&pkt[0]) {
        return PacketKind::RawCyg;
    }
    PacketKind::Quic
}

enum PeerRoute {
    Udp(SocketAddr),
    WebRtc,
    Quic(ConnectionHandle),
}

fn ensure_bound(
    bus: &Bus,
    peer_id: &PeerId,
    room: &str,
    bound: &mut FxHashMap<PeerId, i64>,
) -> Option<i64> {
    if let Some(&pid) = bound.get(peer_id) {
        return Some(pid);
    }
    let (reply_tx, reply_rx) = oneshot::channel();
    bus.commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: peer_id.clone(),
            room: room.into(),
            reply: reply_tx,
        })
        .ok()?;
    let pid = reply_rx.recv_timeout(Duration::from_millis(200)).ok()?;
    if pid < 0 {
        return None;
    }
    bound.insert(peer_id.clone(), pid);
    Some(pid)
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

/// Runs on a pinned OS thread (`spawn_pinned`):
/// Demuxes Raw UDP, WebRTC (`str0m`), and QUIC (`quinn-proto`) on a single `mio::Poll` loop.
pub fn run_mio_udp_pump(
    udp: MioUdpTransport,
    bus: Arc<Bus>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
) {
    run_mio_udp_pump_with_bridges(udp, bus, default_room, shutdown, None, None);
}

/// Pinned `mio` UDP pump with optional WebRTC signaling control channel and WebSocket fallback registry.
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

        // 0. Drain WebRTC signaling handoffs (Offer / ICE from SignalHub)
        if let Some(ref ctrl_rx) = webrtc_ctrl_rx {
            while let Ok(ctrl) = ctrl_rx.try_recv() {
                match ctrl {
                    WebRtcControl::Offer {
                        peer_id,
                        sdp,
                        reply,
                    } => match WebRtcPeer::from_offer(&sdp, &[local_addr]) {
                        Ok((rtc, answer_sdp)) => {
                            webrtc_peers.insert(peer_id.clone(), rtc);
                            routes.insert(peer_id, PeerRoute::WebRtc);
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

        // 1. Drain inbound UDP datagrams in batches (recvmmsg + GRO) and demux RawCyg / WebRtc / Quic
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
                        PacketKind::RawCyg => {
                            let peer_id = addr_peers
                                .entry(remote)
                                .or_insert_with(|| {
                                    let id = PeerId::from(format!("udp_{}", remote.port()));
                                    info!(peer_id = %id, %remote, "Raw UDP peer connected");
                                    id
                                })
                                .clone();
                            routes
                                .entry(peer_id.clone())
                                .or_insert(PeerRoute::Udp(remote));
                            if let Ok((hdr, payload)) = decode_frame(pkt) {
                                if hdr.opcode == Opcode::Ack as u8 {
                                    if payload.len() >= AckFrame::SIZE
                                        && let Ok(ack) =
                                            AckFrame::from_bytes(&payload[..AckFrame::SIZE])
                                    {
                                        reliable_udp
                                            .entry(peer_id)
                                            .or_default()
                                            .on_ack_at(ack.ack_seq, ack.ack_bitfield, now_ms);
                                    }
                                    continue;
                                }
                                if (hdr.flags & 1) != 0 {
                                    let (is_new, ack) = reliable_udp
                                        .entry(peer_id.clone())
                                        .or_default()
                                        .on_receive(hdr.seq);
                                    let ack_pkt = encode_frame(
                                        Opcode::Ack,
                                        0,
                                        hdr.seq,
                                        0,
                                        ack.as_bytes(),
                                        &mut tx_scratch,
                                    );
                                    let _ = udp.try_send_to(remote, &ack_pkt);
                                    if !is_new {
                                        continue;
                                    }
                                }
                                if hdr.opcode == Opcode::Delta as u8
                                    && hdr.flags == 0
                                    && pkt.len() >= DeltaFragHeader::SIZE
                                {
                                    let asm = frag_assemblers.entry(peer_id.clone()).or_default();
                                    asm.prune_expired(now_ms);
                                    if let Ok(Some(full)) = asm.push(pkt, now_ms)
                                        && let Some(pid) = ensure_bound(
                                            &bus,
                                            &peer_id,
                                            &default_room,
                                            &mut bound_players,
                                        )
                                    {
                                        push_decoded_input(&bus, pid, Via::NativeUdp, &full);
                                    }
                                    continue;
                                }
                            }
                            if let Some(pid) =
                                ensure_bound(&bus, &peer_id, &default_room, &mut bound_players)
                            {
                                push_decoded_input(&bus, pid, Via::NativeUdp, pkt);
                            }
                        }
                        PacketKind::WebRtc => {
                            if let Some(peer_id) = webrtc_addrs.get(&remote).cloned()
                                && let Some(rtc) = webrtc_peers.get_mut(&peer_id)
                            {
                                let _ = rtc.accepts_and_handle(remote, local_addr, pkt, now);
                            } else {
                                for (peer_id, rtc) in &mut webrtc_peers {
                                    if rtc
                                        .accepts_and_handle(remote, local_addr, pkt, now)
                                        .unwrap_or(false)
                                    {
                                        webrtc_addrs.insert(remote, peer_id.clone());
                                        routes.insert(peer_id.clone(), PeerRoute::WebRtc);
                                        break;
                                    }
                                }
                            }
                        }
                        PacketKind::Quic => {
                            if let Some(ref mut q) = quic {
                                let events = q.handle_datagram(remote, BytesMut::from(pkt), now);
                                for ev in events {
                                    match ev {
                                        QuicEvent::Connected(handle) => {
                                            let peer_id = PeerId::from(format!("quic_{}", handle.0));
                                            info!(%peer_id, ?handle, %remote, "QUIC peer connected");
                                            quic_handles.insert(handle, peer_id.clone());
                                            routes.insert(peer_id, PeerRoute::Quic(handle));
                                        }
                                        QuicEvent::Lost(handle, reason) => {
                                            warn!(?handle, ?reason, "QUIC peer connection lost");
                                        }
                                        QuicEvent::Datagram { handle, bytes }
                                        | QuicEvent::StreamData { handle, bytes, .. } => {
                                            if let Some(peer_id) = quic_handles.get(&handle)
                                                && let Some(pid) = ensure_bound(
                                                    &bus,
                                                    peer_id,
                                                    &default_room,
                                                    &mut bound_players,
                                                )
                                            {
                                                push_decoded_input(
                                                    &bus,
                                                    pid,
                                                    Via::NativeUdp,
                                                    &bytes,
                                                );
                                            }
                                        }
                                    }
                                }
                                while let Some((dest, out_bytes)) = q.poll_outbox() {
                                    let _ = udp.try_send_to(dest, &out_bytes);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Poll active WebRTC peers for DataChannel inputs & outbound ICE/DTLS transmits
        for (peer_id, rtc) in &mut webrtc_peers {
            let _ = rtc.handle_timeout(now);
            while let Ok(out) = rtc.poll_once() {
                match out {
                    Str0mOutput::Transmit(t) => {
                        let _ = udp.try_send_to(t.destination, &t.contents);
                    }
                    Str0mOutput::Event(Str0mEvent::ChannelData(data)) => {
                        if let Some(pid) =
                            ensure_bound(&bus, peer_id, &default_room, &mut bound_players)
                        {
                            push_decoded_input(&bus, pid, Via::Browser, &data.data);
                        }
                    }
                    Str0mOutput::Timeout(_) => break,
                    _ => {}
                }
            }
        }

        // 3. Drain outbound deltas from Sim -> Bus -> (Raw UDP | WebRTC | QUIC | WebSocket)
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

            let packets: SmallVec<[Bytes; 4]> = if frame.bytes.len() + FrameHeader::SIZE <= MAX_FRAME
            {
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

            match route {
                PeerRoute::Udp(addr) => {
                    for pkt in packets {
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
                        for pkt in packets {
                            let _ = rtc.send_data(reliable, &pkt);
                        }
                        while let Ok(Str0mOutput::Transmit(t)) = rtc.poll_once() {
                            let _ = udp.try_send_to(t.destination, &t.contents);
                        }
                    }
                }
                PeerRoute::Quic(handle) => {
                    if let Some(ref mut q) = quic {
                        for pkt in packets {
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

        // 4. Retransmit unacked reliable Raw UDP packets (adaptive SRTT-based RTO, max 8 retries)
        for (peer_id, r_state) in &mut reliable_udp {
            if let Some(PeerRoute::Udp(addr)) = routes.get(peer_id) {
                let rto = r_state.rto_ms();
                let resends = r_state.collect_retransmits(now_ms, rto, 8);
                if !resends.is_empty() {
                    trace!(%peer_id, count = resends.len(), rto_ms = rto, "Reliable UDP RTO retransmit");
                }
                for pkt in resends {
                    let _ = udp.try_send_to(*addr, &pkt);
                }
            }
        }
    }
}
