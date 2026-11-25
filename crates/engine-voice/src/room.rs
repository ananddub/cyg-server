//! 3D proximity voice room backed by `engine-spatial` KD-Tree and `FxHashMap`.

use engine_spatial::SpatialIndex3D;
use glam::Vec3;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::types::{RoutedVoicePacket, VoiceConfig, VoicePeerId, VoicePacket};

pub struct VoiceRoom {
    pub config: VoiceConfig,
    spatial: SpatialIndex3D,
    next_id: u32,
    peer_to_id: FxHashMap<VoicePeerId, u32>,
    id_to_peer: FxHashMap<u32, VoicePeerId>,
    muted_by: FxHashMap<VoicePeerId, FxHashSet<VoicePeerId>>,
    deafened: FxHashSet<VoicePeerId>,
    global_muted: FxHashSet<VoicePeerId>,
}

impl Default for VoiceRoom {
    fn default() -> Self {
        Self::new(VoiceConfig::default())
    }
}

impl VoiceRoom {
    pub fn new(config: VoiceConfig) -> Self {
        Self {
            config,
            spatial: SpatialIndex3D::new(),
            next_id: 1,
            peer_to_id: FxHashMap::default(),
            id_to_peer: FxHashMap::default(),
            muted_by: FxHashMap::default(),
            deafened: FxHashSet::default(),
            global_muted: FxHashSet::default(),
        }
    }

    pub fn join(&mut self, peer: impl Into<VoicePeerId>, pos: Vec3) {
        let peer = peer.into();
        if let Some(&existing) = self.peer_to_id.get(&peer) {
            // BUG-11 fix: peer already joined — do NOT reset their position.
            // Position is updated via update_position / SetPosition commands.
            let _ = existing;
            return;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.peer_to_id.insert(peer.clone(), id);
        self.id_to_peer.insert(id, peer);
        self.spatial
            .upsert(id, [pos.x as f64, pos.y as f64, pos.z as f64]);
    }

    pub fn leave(&mut self, peer: &str) -> bool {
        let Some(id) = self.peer_to_id.remove(peer) else {
            return false;
        };
        self.id_to_peer.remove(&id);
        self.spatial.remove(id);
        self.muted_by.remove(peer);
        self.deafened.remove(peer);
        self.global_muted.remove(peer);
        true
    }

    pub fn update_position(&mut self, peer: &str, pos: Vec3) -> bool {
        let Some(&id) = self.peer_to_id.get(peer) else {
            return false;
        };
        self.spatial
            .upsert(id, [pos.x as f64, pos.y as f64, pos.z as f64]);
        true
    }

    pub fn set_global_mute(&mut self, peer: impl Into<VoicePeerId>, muted: bool) {
        let peer = peer.into();
        if muted {
            self.global_muted.insert(peer);
        } else {
            self.global_muted.remove(&peer);
        }
    }

    pub fn set_deafened(&mut self, listener: impl Into<VoicePeerId>, deafened: bool) {
        let listener = listener.into();
        if deafened {
            self.deafened.insert(listener);
        } else {
            self.deafened.remove(&listener);
        }
    }

    pub fn set_peer_mute(
        &mut self,
        listener: impl Into<VoicePeerId>,
        speaker: impl Into<VoicePeerId>,
        muted: bool,
    ) {
        let listener = listener.into();
        let speaker = speaker.into();
        if muted {
            self.muted_by.entry(listener).or_default().insert(speaker);
        } else if let Some(set) = self.muted_by.get_mut(&listener) {
            set.remove(&speaker);
        }
    }

    #[inline]
    pub fn compute_gain(&self, dist_sq: f64) -> f32 {
        let dist = (dist_sq as f32).sqrt();
        let ref_d = self.config.ref_distance.max(0.1);
        let max_d = self.config.max_distance.max(ref_d + 0.1);
        if dist <= ref_d {
            return 1.0;
        }
        if dist >= max_d {
            return 0.0;
        }
        let norm = 1.0 - (dist - ref_d) / (max_d - ref_d);
        norm.powf(self.config.rolloff.max(0.1)).clamp(0.0, 1.0)
    }

    /// Route an incoming voice packet to all nearby unmuted listeners into a reusable buffer.
    pub fn route_packet_into(&self, pkt: &VoicePacket, out: &mut Vec<RoutedVoicePacket>) {
        out.clear();
        if self.global_muted.contains(&pkt.sender) {
            return;
        }
        let Some(&sender_id) = self.peer_to_id.get(&pkt.sender) else {
            return;
        };
        let Some(sender_pos) = self.spatial.position(sender_id) else {
            return;
        };

        self.spatial
            .for_each_within(sender_pos, self.config.max_distance as f64, |target_id, dist_sq| {
                if target_id == sender_id {
                    return;
                }
                let Some(target) = self.id_to_peer.get(&target_id) else {
                    return;
                };
                if self.deafened.contains(target) {
                    return;
                }
                if self
                    .muted_by
                    .get(target)
                    .is_some_and(|set| set.contains(&pkt.sender))
                {
                    return;
                }
                let gain = self.compute_gain(dist_sq);
                if gain > 0.0 {
                    out.push(RoutedVoicePacket {
                        target: target.clone(),
                        sender: pkt.sender.clone(),
                        gain,
                        opus_payload: pkt.opus_payload.clone(),
                    });
                }
            });
    }

    pub fn route_packet(&self, pkt: &VoicePacket) -> Vec<RoutedVoicePacket> {
        let mut out = Vec::new();
        self.route_packet_into(pkt, &mut out);
        out
    }

    pub fn peer_count(&self) -> usize {
        self.peer_to_id.len()
    }
}
