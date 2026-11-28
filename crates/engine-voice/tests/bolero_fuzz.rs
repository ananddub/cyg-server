//! Bolero fuzzing & property harnesses for `engine-voice` 3D proximity voice routing.

use bytes::Bytes;
use engine_voice::{RoutedVoicePacket, VoiceConfig, VoicePacket, VoiceRoom};
use glam::Vec3;

#[test]
fn fuzz_voice_room_routing_and_gain_bounds() {
    let mut room = VoiceRoom::new(VoiceConfig::default());
    room.join("p1", Vec3::ZERO);
    room.join("p2", Vec3::new(5.0, 0.0, 0.0));
    room.join("p3", Vec3::new(1000.0, 0.0, 0.0));

    let mut out: Vec<RoutedVoicePacket> = Vec::with_capacity(8);

    bolero::check!()
        .with_type::<([f32; 3], u32, bool)>()
        .for_each(|&(pos, seq, muted)| {
            let p = Vec3::from_array(pos);
            if p.is_finite() {
                let _ = room.update_position("p2", p);
            }
            room.set_global_mute("p1", muted);

            let pkt = VoicePacket {
                sender: "p1".into(),
                seq,
                opus_payload: Bytes::from_static(b"opus-frame"),
            };
            room.route_packet_into(&pkt, &mut out);
            for routed in &out {
                assert_ne!(routed.target.as_str(), "p1");
                assert!(routed.gain.is_finite() && (0.0..=1.0).contains(&routed.gain));
            }
        });
}
