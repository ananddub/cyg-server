use glam::Vec3;

use crate::abi::{voice_set_deafened, voice_set_mute, voice_set_peer_mute, voice_set_position};

#[derive(Debug, Clone, Copy, Default)]
pub struct VoiceCtx;

impl VoiceCtx {
    #[inline]
    pub fn set_position(&self, player_id: i32, pos: Vec3) {
        voice_set_position(player_id, pos.x, pos.y, pos.z);
    }

    #[inline]
    pub fn set_mute(&self, player_id: i32, muted: bool) {
        voice_set_mute(player_id, muted);
    }

    #[inline]
    pub fn set_deafened(&self, player_id: i32, deafened: bool) {
        voice_set_deafened(player_id, deafened);
    }

    #[inline]
    pub fn set_peer_mute(&self, listener_id: i32, speaker_id: i32, muted: bool) {
        voice_set_peer_mute(listener_id, speaker_id, muted);
    }
}
