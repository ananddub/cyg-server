//! Live async UDP <-> `engine-webrtc-protocol` <-> `engine-bus` netcode packet pump.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::BytesMut;
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, InputMsg, PeerId, SimCommand, Via};
use engine_config::Lane;
use engine_net::{PeerRegistry, UdpTransport};
use engine_webrtc_protocol::{
    MAX_FRAME, Opcode, decode_frame, encode_frame, fragment_payload,
};
use rustc_hash::FxHashMap;
use tracing::debug;

/// Runs the bidirectional UDP netcode loop:
/// - Inbound UDP -> `decode_frame` -> auto-`BindPeer` -> `Bus::inputs.push`
/// - Outbound `Bus::deltas.rx` -> `encode_frame` (+ MTU fragment) -> `UdpTransport::send_to`
pub async fn run_udp_pump(
    udp: Arc<UdpTransport>,
    bus: Arc<Bus>,
    peers: Arc<PeerRegistry>,
    default_room: String,
    shutdown: Arc<AtomicBool>,
) {
    let mut rx_buf = [0u8; MAX_FRAME];
    let mut tx_scratch = BytesMut::with_capacity(MAX_FRAME);
    let mut addr_players: FxHashMap<SocketAddr, (PeerId, i64)> = FxHashMap::default();
    let mut tx_seq: u16 = 0;
    let mut msg_id: u16 = 0;
    let mut drain_tick = tokio::time::interval(Duration::from_millis(2));

    while !shutdown.load(Ordering::Relaxed) && !bus.is_draining() {
        tokio::select! {
            recv = udp.recv_from(&mut rx_buf) => {
                let Ok((n, remote)) = recv else { continue; };
                let Ok((hdr, body)) = decode_frame(&rx_buf[..n]) else { continue; };
                let now_ms = mono_ns() / 1_000_000;

                // Auto-bind new UDP peer via SimCommand::BindPeer
                let player_id = if let Some((peer_id, pid)) = addr_players.get(&remote) {
                    peers.touch(peer_id.as_str(), now_ms).await;
                    *pid
                } else {
                    let peer_id = PeerId::from(format!("udp_{}", remote.port()));
                    let (reply_tx, reply_rx) = oneshot::channel();
                    if bus.commands.tx.try_send(SimCommand::BindPeer {
                        peer_id: peer_id.clone(),
                        room: default_room.as_str().into(),
                        reply: reply_tx,
                    }).is_err() {
                        continue;
                    }
                    let Ok(pid) = reply_rx.await else { continue; };
                    if pid < 0 { continue; }
                    peers.upsert(peer_id.clone(), remote, Lane::Udp, now_ms).await;
                    addr_players.insert(remote, (peer_id, pid));
                    pid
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
                        via: Via::NativeUdp,
                    });
                }
            }

            _ = drain_tick.tick() => {
                while let Ok(frame) = bus.deltas.rx.try_recv() {
                    let Some(peer) = peers.get(frame.peer_id.as_str()).await else {
                        continue;
                    };
                    tx_seq = tx_seq.wrapping_add(1);
                    if frame.bytes.len() + engine_webrtc_protocol::FrameHeader::SIZE <= MAX_FRAME {
                        let pkt = encode_frame(
                            Opcode::Delta,
                            0,
                            tx_seq,
                            0,
                            &frame.bytes,
                            &mut tx_scratch,
                        );
                        if let Err(err) = udp.send_to(peer.addr, &pkt).await {
                            debug!(?err, "udp send_to failed");
                        }
                    } else {
                        msg_id = msg_id.wrapping_add(1);
                        if let Ok(frags) = fragment_payload(msg_id, &frame.bytes) {
                            for frag in frags {
                                let _ = udp.send_to(peer.addr, &frag).await;
                            }
                        }
                    }
                }
            }
        }
    }
}
