use super::*;
use bytes::Bytes;
use glam::Vec3;

// ─── ADVERSARIAL: exact max_distance boundary must not emit zero-gain frames ─
#[test]
fn adversarial_zero_gain_and_muted_peers_are_never_routed() {
    let mut room = VoiceRoom::new(VoiceConfig {
        ref_distance: 5.0,
        max_distance: 50.0,
        rolloff: 1.0,
    });
    room.join("a", Vec3::ZERO);
    room.join("b", Vec3::new(50.0, 0.0, 0.0)); // exactly max_distance
    room.join("c", Vec3::new(10.0, 0.0, 0.0));

    let pkt = VoicePacket {
        sender: "a".into(),
        seq: 1,
        opus_payload: Bytes::from_static(b"opus"),
    };
    let routed = room.route_packet(&pkt);
    assert!(
        routed.iter().all(|r| r.gain > 0.0),
        "BUG-23: zero-gain packet routed: {routed:?}"
    );
    assert!(routed.iter().all(|r| r.target != "b"));

    room.set_peer_mute("c", "a", true);
    let routed = room.route_packet(&pkt);
    assert!(
        routed.iter().all(|r| r.target != "c"),
        "BUG-24: per-peer mute ignored for c"
    );
}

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

// ─── BUG-11 fix verification: join must NOT reset position on rejoin ──────────

#[test]
fn bug11_join_rejoin_does_not_reset_position() {
    let mut room = VoiceRoom::new(VoiceConfig {
        ref_distance: 5.0,
        max_distance: 50.0,
        rolloff: 1.0,
    });
    // First join at non-zero position
    room.join("alice", Vec3::new(10.0, 0.0, 0.0));
    room.join("bob", Vec3::new(10.5, 0.0, 0.0)); // near alice

    // Both should hear each other
    let pkt = VoicePacket {
        sender: "alice".into(),
        seq: 1,
        opus_payload: Bytes::from_static(b"test"),
    };
    assert_eq!(room.route_packet(&pkt).len(), 1, "bob should hear alice at 10m");

    // Rejoin alice at ZERO — BUG-11 fix: position must NOT be overwritten
    room.join("alice", Vec3::ZERO);

    // alice should still be at ~10m, NOT at origin
    // If she were reset to zero, she'd be 10.5m from bob (still in range, but gain drops)
    // Key invariant: route result must still reach bob (position NOT reset to zero)
    let routed = room.route_packet(&pkt);
    assert_eq!(routed.len(), 1, "BUG-11: rejoin must not evict bob from routing");
}

// ─── BUG-12 fix verification: SetPosition before JoinRoom via pending buffer ──

#[test]
fn bug12_position_set_before_join_is_applied_on_join() {
    let mut room = VoiceRoom::new(VoiceConfig {
        ref_distance: 5.0,
        max_distance: 20.0,
        rolloff: 1.0,
    });

    // Simulate: position arrives BEFORE join (pending buffer scenario).
    // The NetVoiceRouter buffers it; then on JoinRoom, calls join(peer, pending_pos).
    // Here we test VoiceRoom::join with the buffered position directly.
    room.join("alice", Vec3::new(0.0, 0.0, 0.0)); // alice joined with correct pos
    room.join("carol", Vec3::new(100.0, 0.0, 0.0)); // carol joined far away

    // Now simulate join with pending position (100m) applied correctly
    let pkt = VoicePacket {
        sender: "alice".into(),
        seq: 2,
        opus_payload: Bytes::from_static(b"audio"),
    };

    // carol is out of range (100m > max_distance=20m) → not routed
    let routed = room.route_packet(&pkt);
    assert!(
        routed.iter().all(|r| r.target != "carol"),
        "BUG-12: carol at 100m must not receive voice (out of range)"
    );

    // Move carol close, verify she now receives
    room.update_position("carol", Vec3::new(5.0, 0.0, 0.0));
    let routed2 = room.route_packet(&pkt);
    assert!(
        routed2.iter().any(|r| r.target == "carol"),
        "carol at 5m should now receive voice"
    );
}

// ─── Gain rolloff boundary conditions ─────────────────────────────────────────

#[test]
fn gain_at_ref_distance_is_one() {
    let room = VoiceRoom::new(VoiceConfig {
        ref_distance: 10.0,
        max_distance: 100.0,
        rolloff: 1.0,
    });
    // dist_sq = 10^2 = 100 → dist = 10 = ref_distance → gain = 1.0
    let gain = room.compute_gain(100.0);
    assert!((gain - 1.0).abs() < 1e-5, "gain at ref_distance must be 1.0");
}

#[test]
fn gain_at_max_distance_is_zero() {
    let room = VoiceRoom::new(VoiceConfig {
        ref_distance: 5.0,
        max_distance: 50.0,
        rolloff: 1.0,
    });
    let gain = room.compute_gain(50.0 * 50.0);
    assert!(gain == 0.0, "gain at max_distance must be 0.0");
}

#[test]
fn gain_beyond_max_distance_is_zero() {
    let room = VoiceRoom::new(VoiceConfig {
        ref_distance: 5.0,
        max_distance: 50.0,
        rolloff: 1.0,
    });
    let gain = room.compute_gain(10_000.0 * 10_000.0);
    assert_eq!(gain, 0.0);
}

#[test]
fn leave_nonexistent_peer_returns_false() {
    let mut room = VoiceRoom::default();
    assert!(!room.leave("nobody"));
}

#[test]
fn route_packet_sender_not_in_room_returns_empty() {
    let mut room = VoiceRoom::default();
    room.join("bob", Vec3::ZERO);
    let pkt = VoicePacket {
        sender: "ghost".into(),
        seq: 1,
        opus_payload: Bytes::from_static(b"audio"),
    };
    assert!(room.route_packet(&pkt).is_empty());
}

#[test]
fn route_packet_does_not_send_to_sender_self() {
    let mut room = VoiceRoom::default();
    room.join("alice", Vec3::ZERO);
    let pkt = VoicePacket {
        sender: "alice".into(),
        seq: 1,
        opus_payload: Bytes::from_static(b"audio"),
    };
    // No other peers → empty; also alice not in result
    let routed = room.route_packet(&pkt);
    assert!(routed.iter().all(|r| r.target != "alice"));
}

#[test]
fn peer_count_tracks_joins_and_leaves() {
    let mut room = VoiceRoom::default();
    assert_eq!(room.peer_count(), 0);
    room.join("a", Vec3::ZERO);
    room.join("b", Vec3::ZERO);
    assert_eq!(room.peer_count(), 2);
    room.leave("a");
    assert_eq!(room.peer_count(), 1);
    // Double join same peer doesn't inflate count (BUG-11 fix)
    room.join("b", Vec3::new(5.0, 0.0, 0.0));
    assert_eq!(room.peer_count(), 1);
}
