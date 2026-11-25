use super::*;
use bytes::Bytes;
use glam::Vec3;

#[test]
fn proximity_voice_routes_nearby_and_zero_copy_bytes() {
    let mut room = VoiceRoom::new(VoiceConfig {
        ref_distance: 5.0,
        max_distance: 50.0,
        rolloff: 1.0,
    });

    room.join("alice", Vec3::new(0.0, 0.0, 0.0));
    room.join("bob", Vec3::new(3.0, 0.0, 0.0));     // within ref_distance -> gain = 1.0
    room.join("charlie", Vec3::new(27.5, 0.0, 0.0)); // halfway -> gain = 0.5
    room.join("dave", Vec3::new(100.0, 0.0, 0.0));  // out of range -> dropped

    let opus = Bytes::from_static(b"opus-audio-frame");
    let ptr = opus.as_ptr();
    let pkt = VoicePacket {
        sender: "alice".into(),
        seq: 1,
        opus_payload: opus,
    };

    let routed = room.route_packet(&pkt);
    assert_eq!(routed.len(), 2);

    let bob_pkt = routed.iter().find(|r| r.target == "bob").unwrap();
    let charlie_pkt = routed.iter().find(|r| r.target == "charlie").unwrap();
    assert!((bob_pkt.gain - 1.0).abs() < 1e-4);
    assert!((charlie_pkt.gain - 0.5).abs() < 1e-4);
    // Zero-copy Bytes verification
    assert_eq!(bob_pkt.opus_payload.as_ptr(), ptr);
    assert_eq!(charlie_pkt.opus_payload.as_ptr(), ptr);
}

#[test]
fn mute_deafen_global_mute_and_leave() {
    let mut room = VoiceRoom::default();
    room.join("alice", Vec3::ZERO);
    room.join("bob", Vec3::new(2.0, 0.0, 0.0));
    room.join("eve", Vec3::new(4.0, 0.0, 0.0));

    let pkt = VoicePacket {
        sender: "alice".into(),
        seq: 1,
        opus_payload: Bytes::from_static(b"hi"),
    };

    // Bob mutes Alice; Eve deafens self
    room.set_peer_mute("bob", "alice", true);
    room.set_deafened("eve", true);
    assert!(room.route_packet(&pkt).is_empty());

    // Unmute & undeafen, then global mute Alice
    room.set_peer_mute("bob", "alice", false);
    room.set_deafened("eve", false);
    assert_eq!(room.route_packet(&pkt).len(), 2);

    room.set_global_mute("alice", true);
    assert!(room.route_packet(&pkt).is_empty());

    assert!(room.leave("eve"));
    assert_eq!(room.peer_count(), 2);
}
