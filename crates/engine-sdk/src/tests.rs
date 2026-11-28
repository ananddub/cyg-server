use super::*;

// ─── ADVERSARIAL: envelope decoder must never panic on hostile packets ───────
#[test]
fn adversarial_envelope_decoder_fuzz_never_panics() {
    let mut state = 0x0BAD_F00D_1234_5678u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for len in 0..512usize {
        let buf: Vec<u8> = (0..len).map(|_| (next() & 0xFF) as u8).collect();
        let _ = decode_envelope(&buf);
    }
    // Truncated tagged envelopes must return None, never panic.
    for tag in 0u8..=255 {
        let _ = decode_envelope(&[tag]);
        let _ = decode_envelope(&[tag, 0, 0, 0]);
    }
}

#[test]
fn envelope_roundtrips_state_and_named_messages() {
    let state = encode_state(b"pos:1,2");
    assert_eq!(decode_envelope(&state), Some(Envelope::State(b"pos:1,2")));

    let msg = encode_message("hit", b"dmg:25");
    assert_eq!(
        decode_envelope(&msg),
        Some(Envelope::Message {
            msg_type: "hit",
            payload: b"dmg:25",
        })
    );
    assert_eq!(decode_envelope(&[0x99]), None);
}

#[test]
fn plugin_set_dispatches_and_consumes_messages() {
    struct MuteChatPlugin {
        ticks: u32,
    }
    impl RoomPlugin for MuteChatPlugin {
        fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
            self.ticks += 1;
        }
        fn on_message(
            &mut self,
            _ctx: &RoomContext,
            _player_id: i32,
            msg_type: &str,
            _payload: &[u8],
        ) -> bool {
            msg_type == "chat"
        }
    }

    let mut set = PluginSet::new();
    set.add(MuteChatPlugin { ticks: 0 });
    assert_eq!(set.len(), 1);
    let ctx = RoomContext;
    set.dispatch_tick(&ctx, 1, 0.016);
    assert!(set.dispatch_message(&ctx, 1, "chat", b"hi"));
    assert!(!set.dispatch_message(&ctx, 1, "move", b"1,0"));
}

#[test]
fn queue_room_forms_matches_by_size_and_timeout() {
    let mut q = QueueRoom::new(2, 100);
    let ctx = RoomContext;
    q.on_join(&ctx, 1);
    assert!(q.drain_matches().is_empty());

    q.on_join(&ctx, 2);
    let matches = q.drain_matches();
    assert_eq!(matches, vec![vec![1, 2]]);
    assert!(q.queue.is_empty());

    // Single player waiting past max_wait_ticks triggers backfill match
    q.current_tick = 10;
    q.on_join(&ctx, 3);
    q.current_tick = 110;
    assert_eq!(q.drain_matches(), vec![vec![3]]);

    // MMR matching pairs close ratings first, then expands with wait ticks
    let mut mmr = QueueRoom::new(2, 500).with_mmr(100, 10);
    mmr.join_with_rating(10, 1000);
    mmr.join_with_rating(11, 1500);
    assert!(mmr.drain_matches().is_empty());
    mmr.join_with_rating(12, 1050);
    assert_eq!(mmr.drain_matches(), vec![vec![10, 12]]);
}

#[test]
fn lobby_room_upserts_removes_and_encodes_listings() {
    let mut lobby = LobbyRoom::default();
    lobby.upsert_room("arena_1", 3, 10);
    lobby.upsert_room("arena_1", 4, 10);
    lobby.upsert_room("arena_2", 1, 8);
    assert_eq!(lobby.listings.len(), 2);
    assert_eq!(lobby.listings[0].players, 4);

    let encoded = lobby.encode_listings();
    assert!(encoded.len() > 16);
    assert!(lobby.remove_room("arena_1"));
    assert_eq!(lobby.listings.len(), 1);
}

#[test]
fn typed_postcard_and_bytemuck_codecs_roundtrip() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct HitEvent {
        target: i32,
        dmg: u16,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
    struct Vec2Pod {
        x: f32,
        y: f32,
    }

    let encoded = postcard::to_allocvec(&HitEvent { target: 7, dmg: 25 }).unwrap();
    let ctx = RoomContext;
    let decoded: HitEvent = ctx.net().decode(&encoded).unwrap();
    assert_eq!(decoded, HitEvent { target: 7, dmg: 25 });

    let pos = Vec2Pod { x: 3.5, y: -1.25 };
    let raw = bytes_of(&pos);
    assert_eq!(raw.len(), 8);
    assert_eq!(*from_bytes::<Vec2Pod>(raw), pos);
}

#[test]
fn define_state_auto_diffs_reliable_and_unreliable_fields() {
    define_state! {
        pub struct PlayerState {
            pub hp: i32 => reliable,
            pub x: f32 => unreliable,
            pub y: f32 => unreliable,
        }
    }

    assert_eq!(
        PlayerState::descriptor(),
        &[("hp", true), ("x", false), ("y", false)]
    );

    let mut tracker = StateTracker::new(PlayerState {
        hp: 100,
        x: 0.0,
        y: 0.0,
    });
    assert!(tracker.take_split().is_empty());

    // Only unreliable x changes
    tracker.state.x = 12.5;
    let p1 = tracker.take_split();
    assert!(p1.reliable.is_none());
    assert!(p1.unreliable.is_some());

    // Both reliable hp and unreliable y change
    tracker.state.hp = 80;
    tracker.state.y = -4.0;
    let p2 = tracker.take_split();
    assert!(p2.reliable.is_some());
    assert!(p2.unreliable.is_some());

    // Snapshot encodes all 3 fields; TIMED envelope roundtrips
    let snap = tracker.state.snapshot();
    assert!(!snap.is_empty());
    let timed = encode_state_timed(1500, 42, &snap);
    assert_eq!(
        decode_envelope(&timed),
        Some(Envelope::StateTimed {
            s_now_ms: 1500,
            input_seq: 42,
            payload: &snap,
        })
    );
}

#[test]
fn map_tracker_emits_reliable_adds_removes_and_unreliable_updates() {
    define_state! {
        pub struct Unit {
            pub hp: i32 => reliable,
            pub x: f32 => unreliable,
        }
    }

    let mut units = MapTracker::new();
    units.insert(1, Unit { hp: 100, x: 0.0 });
    units.insert(2, Unit { hp: 100, x: 5.0 });
    assert_eq!(units.len(), 2);

    // Initial flush emits reliable Upserts for both new units
    let p1 = units.take_split();
    assert!(p1.reliable.is_some());
    assert!(p1.unreliable.is_none());

    // Only unit 1 moves (unreliable) -> only unreliable patch emitted
    units.get_mut(1).unwrap().x = 9.5;
    let p2 = units.take_split();
    assert!(p2.reliable.is_none());
    assert!(p2.unreliable.is_some());

    // Unit 2 removed + unit 1 hp drops -> reliable patch emitted with OP_REMOVE + OP_UPSERT
    units.remove(2);
    units.get_mut(1).unwrap().hp = 75;
    let p3 = units.take_split();
    let rel = p3.reliable.unwrap();
    assert_eq!(rel[0], OP_REMOVE);
    assert!(p3.unreliable.is_none());
    assert_eq!(units.len(), 1);
    assert!(!units.snapshot().is_empty());
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    define_state! {
        pub struct PropPlayer {
            pub hp: i32 => reliable,
            pub x: f32 => unreliable,
        }
    }

    proptest! {
        #[test]
        fn proptest_envelope_state_and_timed_roundtrip(
            bytes in prop::collection::vec(any::<u8>(), 0..2048),
            now_ms in any::<u32>(),
            seq in any::<u32>(),
        ) {
            let enc = encode_state(&bytes);
            match decode_envelope(&enc) {
                Some(Envelope::State(got)) => prop_assert_eq!(got, bytes.as_slice()),
                other => prop_assert!(false, "expected State envelope, got {:?}", other),
            }

            let enc_timed = encode_state_timed(now_ms, seq, &bytes);
            match decode_envelope(&enc_timed) {
                Some(Envelope::StateTimed { s_now_ms, input_seq, payload: got }) => {
                    prop_assert_eq!(s_now_ms, now_ms);
                    prop_assert_eq!(input_seq, seq);
                    prop_assert_eq!(got, bytes.as_slice());
                }
                other => prop_assert!(false, "expected StateTimed envelope, got {:?}", other),
            }
        }

        #[test]
        fn proptest_envelope_message_roundtrip_arbitrary_utf8(
            msg_type in ".{0,64}",
            payload in prop::collection::vec(any::<u8>(), 0..1024),
        ) {
            let enc = encode_message(&msg_type, &payload);
            match decode_envelope(&enc) {
                Some(Envelope::Message { msg_type: got_type, payload: got_payload }) => {
                    prop_assert_eq!(got_type, msg_type.as_str());
                    prop_assert_eq!(got_payload, payload.as_slice());
                }
                other => prop_assert!(false, "expected Message envelope, got {:?}", other),
            }
        }

        #[test]
        fn proptest_decode_envelope_arbitrary_bytes_never_panics(
            data in prop::collection::vec(any::<u8>(), 0..512)
        ) {
            let _ = decode_envelope(&data);
        }

        #[test]
        fn proptest_state_tracker_and_map_tracker_split_invariants(
            ops in prop::collection::vec((0i32..200, -500.0f32..500.0f32), 1..30)
        ) {
            let mut tracker = StateTracker::new(prop_tests::PropPlayer { hp: 100, x: 0.0 });
            for (new_hp, new_x) in ops {
                let hp_changed = tracker.state.hp != new_hp;
                let x_changed = tracker.state.x != new_x;
                tracker.state.hp = new_hp;
                tracker.state.x = new_x;

                let split = tracker.take_split();
                prop_assert_eq!(split.reliable.is_some(), hp_changed);
                prop_assert_eq!(split.unreliable.is_some(), x_changed);

                // Second take_split with no mutations must ALWAYS be empty
                prop_assert!(tracker.take_split().is_empty());
            }
        }
    }
}

#[test]
fn deterministic_hash_field_id_nan_guard_and_abi_version() {
    assert_eq!(crate::abi_version(), crate::WASM_ABI_VERSION);

    let id_a = crate::state::field_id("det_alpha", crate::state::KIND_I32);
    let id_b = crate::state::field_id("det_beta", crate::state::KIND_F32);
    assert_eq!(id_a, crate::state::field_id("det_alpha", crate::state::KIND_I32));
    assert_ne!(id_a, id_b);
    assert!(crate::schema_descriptor().contains(&format!("{id_a}:{}:det_alpha", crate::state::KIND_I32)));

    // NaN in f32 must not cause infinite delta spam on unchanged ticks
    let mut tracker = StateTracker::new(prop_tests::PropPlayer {
        hp: 100,
        x: f32::NAN,
    });
    let _ = tracker.take_split(); // initial
    tracker.state.x = f32::NAN;
    assert!(tracker.take_split().is_empty(), "unchanged NaN must not emit delta");
    tracker.state.x = 1.5;
    assert!(!tracker.take_split().is_empty(), "NaN -> finite must emit delta");
}
