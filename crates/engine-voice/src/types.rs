//! Voice configuration, packet envelopes, and attenuation settings.

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

pub type VoicePeerId = SmolStr;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoiceConfig {
    /// Distance within which voice is heard at full gain (`1.0`).
    pub ref_distance: f32,
    /// Maximum hearing distance; peers beyond this receive no audio packets.
    pub max_distance: f32,
    /// Attenuation curve steepness (`1.0` = linear/inverse natural falloff).
    pub rolloff: f32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            ref_distance: 5.0,
            max_distance: 50.0,
            rolloff: 1.0,
        }
    }
}

/// Incoming Opus/encoded voice frame from a speaking peer.
#[derive(Debug, Clone)]
pub struct VoicePacket {
    pub sender: VoicePeerId,
    pub seq: u32,
    pub opus_payload: Bytes,
}

/// Outbound spatialized voice packet ready for `engine-net` fanout (zero-copy `Bytes`).
#[derive(Debug, Clone)]
pub struct RoutedVoicePacket {
    pub target: VoicePeerId,
    pub sender: VoicePeerId,
    pub gain: f32,
    pub opus_payload: Bytes,
}
