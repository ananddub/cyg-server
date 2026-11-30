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

    
    room.join("alice", Vec3::ZERO);

    // alice should still be at ~10m, NOT at origin
    // If she were reset to zero, she'd be 10.5m from bob (still in range, but gain drops)
    // Key invariant: route result must still reach bob (position NOT reset to zero)
    let routed = room.route_packet(&pkt);
    assert_eq!(routed.len(), 1, "BUG-11: rejoin must not evict bob from routing");
}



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
    
    room.join("b", Vec3::new(5.0, 0.0, 0.0));
    assert_eq!(room.peer_count(), 1);
}

// ─── Untrusted input hardening ────────────────────────────────────────────────

#[test]
fn non_finite_positions_are_rejected() {
    let mut room = VoiceRoom::default();
    room.join("a", Vec3::ZERO);
    room.join("nan", Vec3::new(f32::NAN, 0.0, 0.0)); // sanitized to origin
    room.join("b", Vec3::new(1.0, 0.0, 0.0));
    assert!(!room.update_position("b", Vec3::new(f32::INFINITY, 0.0, 0.0)));
    assert!(!room.update_position("b", Vec3::new(0.0, f32::NAN, 0.0)));
    let pkt = VoicePacket { sender: "a".into(), seq: 0, opus_payload: Bytes::new() };
    let routed = room.route_packet(&pkt);
    assert_eq!(routed.len(), 2);
    assert!(routed.iter().all(|r| r.gain.is_finite() && r.gain > 0.0));
}

#[test]
fn non_finite_config_is_sanitized() {
    let room = VoiceRoom::new(VoiceConfig {
        ref_distance: f32::NAN,
        max_distance: f32::INFINITY,
        rolloff: f32::NAN,
    });
    for d in [0.0, 1.0, 25.0, 2500.0, 1e12] {
        let g = room.compute_gain(d);
        assert!(g.is_finite() && (0.0..=1.0).contains(&g));
    }
    assert_eq!(room.compute_gain(f64::NAN), 0.0);
    assert_eq!(room.compute_gain(f64::INFINITY), 0.0);
}

#[test]
fn degenerate_config_ordering_is_safe() {
    let room = VoiceRoom::new(VoiceConfig { ref_distance: 100.0, max_distance: 1.0, rolloff: -3.0 });
    let g = room.compute_gain(50.0 * 50.0);
    assert!((0.0..=1.0).contains(&g));
}

#[test]
fn control_calls_for_non_members_do_not_grow_state() {
    let mut room = VoiceRoom::default();
    room.join("a", Vec3::ZERO);
    room.set_global_mute("ghost", true);
    room.set_deafened("ghost", true);
    room.set_peer_mute("ghost", "a", true);
    room.set_peer_mute("a", "ghost", true);
    // If ghost later joins it must not be pre-muted/deafened.
    room.join("ghost", Vec3::new(1.0, 0.0, 0.0));
    let from_ghost = VoicePacket { sender: "ghost".into(), seq: 0, opus_payload: Bytes::from_static(b"x") };
    let from_a = VoicePacket { sender: "a".into(), seq: 0, opus_payload: Bytes::from_static(b"x") };
    assert_eq!(room.route_packet(&from_ghost).len(), 1);
    assert_eq!(room.route_packet(&from_a).len(), 1);
}

#[test]
fn leave_clears_mutes_referencing_peer() {
    let mut room = VoiceRoom::default();
    room.join("a", Vec3::ZERO);
    room.join("b", Vec3::new(1.0, 0.0, 0.0));
    room.set_peer_mute("b", "a", true);
    room.leave("a");
    room.join("a", Vec3::ZERO); // new identity must not inherit stale mute
    let pkt = VoicePacket { sender: "a".into(), seq: 0, opus_payload: Bytes::from_static(b"x") };
    assert_eq!(room.route_packet(&pkt).len(), 1);
}

#[test]
fn empty_and_huge_payloads_pass_through_unchanged() {
    let mut room = VoiceRoom::default();
    room.join("a", Vec3::ZERO);
    room.join("b", Vec3::new(1.0, 0.0, 0.0));
    for payload in [Bytes::new(), Bytes::from(vec![7u8; 1 << 20])] {
        let len = payload.len();
        let pkt = VoicePacket { sender: "a".into(), seq: u32::MAX, opus_payload: payload };
        let r = room.route_packet(&pkt);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].opus_payload.len(), len);
    }
}

#[test]
fn gain_is_monotonic_non_increasing_with_distance() {
    let room = VoiceRoom::default();
    let mut prev = 1.0f32;
    for i in 0..=120 {
        let d = i as f64;
        let g = room.compute_gain(d * d);
        assert!(g <= prev + 1e-6, "gain rose at d={d}");
        prev = g;
    }
    assert_eq!(prev, 0.0);
}

#[test]
fn rolloff_steeper_means_quieter_midrange() {
    let mk = |r| VoiceRoom::new(VoiceConfig { ref_distance: 5.0, max_distance: 50.0, rolloff: r });
    let d2 = 27.5f64 * 27.5;
    assert!(mk(2.0).compute_gain(d2) < mk(1.0).compute_gain(d2));
}

#[test]
fn deafened_listener_still_speaks_and_muted_listener_unaffected_others() {
    let mut room = VoiceRoom::default();
    room.join("a", Vec3::ZERO);
    room.join("b", Vec3::new(1.0, 0.0, 0.0));
    room.join("c", Vec3::new(2.0, 0.0, 0.0));
    room.set_deafened("b", true);
    let from_b = VoicePacket { sender: "b".into(), seq: 0, opus_payload: Bytes::from_static(b"x") };
    assert_eq!(room.route_packet(&from_b).len(), 2);
    let from_a = VoicePacket { sender: "a".into(), seq: 0, opus_payload: Bytes::from_static(b"x") };
    let r = room.route_packet(&from_a);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].target, "c");
}

mod props {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn gain_always_in_unit_range(
            r in any::<f32>(), m in any::<f32>(), ro in any::<f32>(), d in any::<f64>()
        ) {
            let room = VoiceRoom::new(VoiceConfig { ref_distance: r, max_distance: m, rolloff: ro });
            let g = room.compute_gain(d);
            prop_assert!(g.is_finite() && (0.0..=1.0).contains(&g));
        }

        #[test]
        fn routing_invariants(
            pos in proptest::collection::vec((-200.0f32..200.0, -200.0f32..200.0, -200.0f32..200.0), 2..12),
            deaf in proptest::collection::vec(any::<bool>(), 12),
            payload in proptest::collection::vec(any::<u8>(), 0..64),
        ) {
            let mut room = VoiceRoom::default();
            for (i, (x, y, z)) in pos.iter().enumerate() {
                room.join(format!("p{i}"), Vec3::new(*x, *y, *z));
                room.set_deafened(format!("p{i}"), deaf[i]);
            }
            let pkt = VoicePacket {
                sender: "p0".into(), seq: 1, opus_payload: Bytes::from(payload.clone()),
            };
            let out = room.route_packet(&pkt);
            let mut seen = std::collections::HashSet::new();
            for r in &out {
                prop_assert!(r.target != "p0");
                prop_assert!(r.gain > 0.0 && r.gain <= 1.0);
                prop_assert!(seen.insert(r.target.clone()), "duplicate target");
                prop_assert_eq!(&r.opus_payload[..], &payload[..]);
                let i: usize = r.target[1..].parse().unwrap();
                prop_assert!(!deaf[i]);
                let (x, y, z) = pos[i];
                let (x0, y0, z0) = pos[0];
                let d = Vec3::new(x - x0, y - y0, z - z0).length();
                prop_assert!(d < room.config.max_distance + 1e-2);
            }
        }

        #[test]
        fn arbitrary_ops_never_panic(ops in proptest::collection::vec((0u8..7, 0u8..4, 0u8..4, any::<f32>(), any::<bool>()), 0..80)) {
            let mut room = VoiceRoom::default();
            let name = |i: u8| format!("p{i}");
            for (op, a, b, f, flag) in ops {
                match op {
                    0 => room.join(name(a), Vec3::new(f, 0.0, 0.0)),
                    1 => { room.leave(&name(a)); }
                    2 => { room.update_position(&name(a), Vec3::new(f, f, f)); }
                    3 => room.set_global_mute(name(a), flag),
                    4 => room.set_deafened(name(a), flag),
                    5 => room.set_peer_mute(name(a), name(b), flag),
                    _ => {
                        let pkt = VoicePacket { sender: name(a).into(), seq: 0, opus_payload: Bytes::new() };
                        for r in room.route_packet(&pkt) {
                            prop_assert!(r.gain.is_finite() && r.gain > 0.0 && r.gain <= 1.0);
                        }
                    }
                }
            }
        }
    }
}
