//! Direct `cyg-net-mio` 3D spatial proximity voice router (zero tick-loop latency).

use bytes::{BufMut, Bytes, BytesMut};
use engine_bus::{Bus, PeerId, VoiceCommand};
use engine_net::{MioUdpTransport, QuicEngine};
use engine_voice::{RoutedVoicePacket, VoiceConfig, VoicePacket, VoiceRoom};
use engine_webrtc_protocol::{MAX_FRAME, Opcode, encode_frame};
use glam::Vec3;
use rustc_hash::FxHashMap;
use smol_str::SmolStr;
use str0m::Output as Str0mOutput;

use super::demux::PeerRoute;
use super::state::{NetState, PeerKey};

/// Positions kept for peers that have not joined voice yet.
const MAX_PENDING_POSITIONS: usize = 4096;

pub(crate) struct NetVoiceRouter {
    config: VoiceConfig,
    rooms: FxHashMap<SmolStr, VoiceRoom>,
    peer_room: FxHashMap<PeerId, SmolStr>,
    /// Positions received before JoinRoom — applied on join.
    pending_positions: FxHashMap<PeerId, Vec3>,
    routed_buf: Vec<RoutedVoicePacket>,
    payload_scratch: BytesMut,
    frame_scratch: BytesMut,
}

impl NetVoiceRouter {
    pub fn new(config: VoiceConfig) -> Self {
        Self {
            config,
            rooms: FxHashMap::default(),
            peer_room: FxHashMap::default(),
            pending_positions: FxHashMap::default(),
            routed_buf: Vec::with_capacity(16),
            payload_scratch: BytesMut::with_capacity(512),
            frame_scratch: BytesMut::with_capacity(MAX_FRAME),
        }
    }

    pub fn drain_commands(&mut self, bus: &Bus) {
        while let Ok(cmd) = bus.voice_cmds.rx.try_recv() {
            match cmd {
                VoiceCommand::JoinRoom { peer_id, room } => {
                    self.peer_room.insert(peer_id.clone(), room.clone());
                    let vr = self
                        .rooms
                        .entry(room)
                        .or_insert_with(|| VoiceRoom::new(self.config));
                    
                    // VoiceRoom::join already preserves pos for existing peers (uses existing id).
                    // We only override with pending or zero if peer is brand-new.
                    let pos = self
                        .pending_positions
                        .remove(&peer_id)
                        .unwrap_or(Vec3::ZERO);
                    vr.join(peer_id, pos);
                }
                VoiceCommand::LeaveRoom { peer_id, room } => {
                    self.peer_room.remove(&peer_id);
                    self.pending_positions.remove(&peer_id);
                    if let Some(vr) = self.rooms.get_mut(&room) {
                        vr.leave(&peer_id);
                    }
                }
                VoiceCommand::SetPosition { peer_id, pos } => {
                    if let Some(room) = self.peer_room.get(&peer_id)
                        && let Some(vr) = self.rooms.get_mut(room)
                    {
                        vr.update_position(&peer_id, Vec3::from_array(pos));
                    } else if self.pending_positions.len() < MAX_PENDING_POSITIONS {
                        self.pending_positions
                            .insert(peer_id, Vec3::from_array(pos));
                    }
                }
                VoiceCommand::SetGlobalMute { peer_id, muted } => {
                    if let Some(room) = self.peer_room.get(&peer_id)
                        && let Some(vr) = self.rooms.get_mut(room)
                    {
                        vr.set_global_mute(peer_id, muted);
                    }
                }
                VoiceCommand::SetDeafened { peer_id, deafened } => {
                    if let Some(room) = self.peer_room.get(&peer_id)
                        && let Some(vr) = self.rooms.get_mut(room)
                    {
                        vr.set_deafened(peer_id, deafened);
                    }
                }
                VoiceCommand::SetPeerMute {
                    listener,
                    speaker,
                    muted,
                } => {
                    if let Some(room) = self.peer_room.get(&listener)
                        && let Some(vr) = self.rooms.get_mut(room)
                    {
                        vr.set_peer_mute(listener, speaker, muted);
                    }
                }
                VoiceCommand::DropRoom { room } => {
                    self.rooms.remove(&room);
                }
            }
        }
    }

    pub fn route_inbox(
        &mut self,
        state: &mut NetState,
        udp: &MioUdpTransport,
        quic: &mut Option<QuicEngine>,
        udp_tx_batch: &mut Vec<(std::net::SocketAddr, Bytes)>,
    ) {
        if state.voice_inbox.is_empty() {
            return;
        }
        let inbox = std::mem::take(&mut state.voice_inbox);
        for (sender_key, seq, opus_payload) in inbox {
            // Listeners learn the player id only, never the transport identity
            // (which for raw UDP contains the address).
            let Some((sender, Some(player_id))) = state
                .peers
                .get(sender_key)
                .map(|e| (e.peer_id.clone(), e.bound_player))
            else {
                continue;
            };
            self.route_single(
                &sender,
                player_id,
                seq,
                opus_payload,
                state,
                udp,
                quic,
                udp_tx_batch,
            );
        }
    }

    fn route_single(
        &mut self,
        sender: &PeerId,
        player_id: i64,
        seq: u16,
        opus_payload: Bytes,
        state: &mut NetState,
        udp: &MioUdpTransport,
        quic: &mut Option<QuicEngine>,
        udp_tx_batch: &mut Vec<(std::net::SocketAddr, Bytes)>,
    ) {
        let Some(room) = self.peer_room.get(sender) else {
            return;
        };
        let Some(vr) = self.rooms.get(room) else {
            return;
        };

        let pkt = VoicePacket {
            sender: sender.clone(),
            seq: seq as u32,
            opus_payload,
        };
        vr.route_packet_into(&pkt, &mut self.routed_buf);
        let public_id = player_id.to_string();

        for routed in &self.routed_buf {
            let Some(&key) = state.peer_keys.get(&routed.target) else {
                continue;
            };
            let Some(route) = state.peers.get(key).map(|e| e.route) else {
                continue;
            };

            let sender_bytes = public_id.as_bytes();
            let sender_len = sender_bytes.len().min(255);
            self.payload_scratch.clear();
            self.payload_scratch
                .reserve(5 + sender_len + routed.opus_payload.len());
            self.payload_scratch.put_f32_le(routed.gain);
            self.payload_scratch.put_u8(sender_len as u8);
            self.payload_scratch
                .put_slice(&sender_bytes[..sender_len]);
            self.payload_scratch.put_slice(&routed.opus_payload);

            let frame = encode_frame(
                Opcode::Voice,
                0,
                seq,
                0,
                &self.payload_scratch,
                &mut self.frame_scratch,
            );
            if frame.len() > MAX_FRAME {
                continue;
            }

            dispatch_voice_frame(key, route, frame, state, udp, quic, udp_tx_batch);
        }
    }
}

#[inline]
fn dispatch_voice_frame(
    key: PeerKey,
    route: PeerRoute,
    frame: Bytes,
    state: &mut NetState,
    udp: &MioUdpTransport,
    quic: &mut Option<QuicEngine>,
    udp_tx_batch: &mut Vec<(std::net::SocketAddr, Bytes)>,
) {
    match route {
        PeerRoute::Udp(addr) => {
            udp_tx_batch.push((addr, frame));
        }
        PeerRoute::WebRtc => {
            if let Some(entry) = state.peers.get_mut(key)
                && let Some(ref mut rtc) = entry.webrtc
            {
                let _ = rtc.send_data(false, &frame);
                while let Ok(Str0mOutput::Transmit(t)) = rtc.poll_once() {
                    let _ = udp.try_send_to(t.destination, &t.contents);
                }
            }
        }
        PeerRoute::Quic(handle) => {
            if let Some(q) = quic {
                let _ = q.send_datagram(handle, frame);
                while let Some((dest, out_bytes)) = q.poll_outbox() {
                    let _ = udp.try_send_to(dest, &out_bytes);
                }
            }
        }
        PeerRoute::Ws => {
            if let Some(entry) = state.peers.get_mut(key)
                && let Some(ref mut ws) = entry.ws
            {
                let _ = ws.send_binary(frame);
            }
        }
    }
}
