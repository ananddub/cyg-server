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

#[test]
fn mock_host_exercises_all_abi_and_ctx_wrappers() {
    use crate::abi::{OptionScope, reset_mock_host, with_mock_host};
    use crate::{HitShape, Impact, RoomContext};

    reset_mock_host();
    with_mock_host(|h| {
        h.random_u32 = 999;
        h.room_id = "r".repeat(200); // forces >128 byte resize-retry
        h.options.insert((OptionScope::Join as i32, 7, "skin".into()), "v".repeat(300));
        h.spatial_count = 3;
        h.spatial3d_count = 4;
        h.physics_pos = Some([1.5, 2.5]);
        h.physics3d_pos = Some([1.0, 2.0, 3.0]);
        h.physics_hit = Some((12, 4.5));
        h.physics3d_hit = Some((34, 7.25));
        h.nav_path = vec![0, 0, 1, 2];
        h.clock_ticks = 42;
        h.clock_ms = 700.5;
        h.client_rtt = 35.0;
        h.client_jitter = 4.5;
        h.rewind_sample = Some([9.0, 8.0, 7.0]);
        h.rewind_at_rtt = Some([6.0, 5.0, 4.0]);
        h.rewind_hit = Some([11, 2, 3.5f32.to_bits(), 1.0f32.to_bits(), 2.0f32.to_bits(), 3.0f32.to_bits()]);
        h.rewind_sweep = Some((2, [0, 0, 5.0f32.to_bits(), 4.0f32.to_bits(), 5.0f32.to_bits(), 6.0f32.to_bits()]));
        h.rewind_blast = vec![[15, 1, 2.0f32.to_bits(), 0, 0, 0]];
    });

    let ctx = RoomContext;
    assert_eq!(ctx.rand(), 999);
    assert_eq!(ctx.id(), "r".repeat(200));
    assert_eq!(ctx.join_option(7, "skin").as_deref(), Some("v".repeat(300).as_str()));
    assert_eq!(ctx.option("missing"), None);
    assert_eq!(ctx.auth_claim(7, "sub"), None);
    assert_eq!(ctx.clock_ticks(), 42);
    assert_eq!(ctx.clock_ms(), 700.5);
    assert_eq!(ctx.rtt(7), 35.0);
    assert_eq!(ctx.jitter(7), 4.5);
    ctx.set_view_delay(7, 50.0);
    ctx.kick(7);
    ctx.win(7);
    ctx.allow_reconnection(7, 15);
    assert!(ctx.webhook(1, "ev", "{}"));

    // NetCtx
    ctx.net().send(7, b"a");
    ctx.net().send_fast(7, b"a2");
    ctx.net().broadcast(b"b");
    ctx.net().broadcast_fast(b"b2");
    ctx.net().msg(7, "k1", b"c");
    ctx.net().emit("k2", b"d");
    ctx.net().sync(b"e");
    ctx.net().sync_reliable(b"f");
    ctx.net().sync_to(7, true, b"g");
    ctx.net().sync_timed(7, 100, 5, true, b"h");

    // Spatial 2D & 3D
    ctx.s2d().set(1, 1.0, 2.0);
    assert_eq!(ctx.s2d().near(1.0, 2.0, 10.0), 3);
    ctx.s2d().del(1);
    ctx.s3d().set(1, 1.0, 2.0, 3.0);
    assert_eq!(ctx.s3d().near(1.0, 2.0, 3.0, 10.0), 4);
    ctx.s3d().del(1);

    // Physics 2D & 3D
    assert!(ctx.p2d().ball(1, 0, 1.0, 2.0, 0.5));
    ctx.p2d().step(0.016);
    assert_eq!(ctx.p2d().position(1), Some([1.5, 2.5]));
    let hit2 = ctx.p2d().ray(0.0, 0.0, 1.0, 0.0, 10.0);
    assert!(hit2.hit && hit2.entity_id == 12 && (hit2.toi - 4.5).abs() < 1e-6);

    assert!(ctx.p3d().ball(2, 1, 1.0, 2.0, 3.0, 0.5));
    ctx.p3d().step(0.016);
    assert_eq!(ctx.p3d().position(2), Some([1.0, 2.0, 3.0]));
    let hit3 = ctx.p3d().ray(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 20.0);
    assert!(hit3.hit && hit3.entity_id == 34 && (hit3.toi - 7.25).abs() < 1e-6);

    // Nav & Voice
    assert!(ctx.nav().init_grid(16, 16));
    ctx.nav().set_blocked(3, 4, true);
    assert_eq!(ctx.nav().path(0, 0, 1, 2), vec![0, 0, 1, 2]);
    ctx.voice().set_position(7, 1.0, 2.0, 3.0);
    ctx.voice().set_mute(7, true);
    ctx.voice().set_deafened(7, false);
    ctx.voice().set_peer_mute(7, 8, true);

    // Rewind
    ctx.rewind_record(1, 1.0, 2.0, 3.0);
    assert_eq!(ctx.rewind_sample(1, 5.0), Some([9.0, 8.0, 7.0]));
    assert_eq!(ctx.rewind_at_rtt(1, 7, 60.0), Some([6.0, 5.0, 4.0]));
    ctx.rewind_record_pose(1, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    ctx.add_hitbox(1, 1, HitShape::Sphere { center: [0.0; 3], radius: 0.5 });
    ctx.add_hitbox(1, 2, HitShape::Box { center: [0.0; 3], half: [0.5; 3] });
    ctx.add_hitbox(1, 3, HitShape::Capsule { a: [0.0; 3], b: [0.0, 1.0, 0.0], radius: 0.2 });
    ctx.add_wall(HitShape::Sphere { center: [0.0; 3], radius: 1.0 }, [0.0, 0.0, 0.0, 1.0]);
    ctx.add_wall(HitShape::Box { center: [0.0; 3], half: [1.0; 3] }, [0.0, 0.0, 0.0, 1.0]);
    ctx.add_wall(HitShape::Capsule { a: [0.0; 3], b: [0.0, 1.0, 0.0], radius: 0.5 }, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(ctx.rewind_raycast(7, [0.0; 3], [0.0, 0.0, 1.0], 50.0, 7).unwrap().entity_id, 11);
    assert!(matches!(ctx.rewind_sweep(7, [0.0; 3], [0.0, 0.0, 1.0], 50.0, 0.2, 7), Some(Impact::Wall { .. })));
    assert_eq!(ctx.rewind_blast(7, [0.0; 3], 5.0, 7, true).len(), 1);
    ctx.clear_hitboxes(1);
    ctx.clear_walls();
    ctx.rewind_remove(1);

    with_mock_host(|h| {
        assert_eq!(h.kicked, vec![7]);
        assert_eq!(h.winners, vec![7]);
        assert_eq!(h.reconnections, vec![(7, 15)]);
        assert_eq!(h.webhooks, vec![(1, "ev".into(), "{}".into())]);
        assert!(!h.sent_to.is_empty());
        assert!(!h.broadcasts.is_empty());
        assert!(!h.sent_msgs.is_empty());
        assert!(!h.emitted_msgs.is_empty());
        assert!(!h.synced_states.is_empty());
        assert!(!h.synced_timed.is_empty());
        assert!(h.ops.len() >= 15);
    });
}

#[test]
fn plugins_state_flush_envelope_and_game_room_defaults() {
    use std::cell::Cell;
    use std::rc::Rc;
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{
        GameRoom, LobbyRoom, PluginSet, QueueRoom, RelayRoom, RoomContext, RoomPlugin,
        encode_state_timed, decode_envelope, Envelope,
    };

    reset_mock_host();
    let ctx = RoomContext;

    // 1. RelayRoom
    let mut relay = RelayRoom::default();
    assert_eq!(relay.player_count(), 0);
    relay.on_join(&ctx, 1);
    relay.on_join(&ctx, 1); // duplicate ignored
    relay.on_join(&ctx, 2);
    assert_eq!(relay.player_count(), 2);
    relay.on_message(&ctx, 1, "chat", b"hi");
    relay.on_input(&ctx, 1, b"inp");
    relay.on_leave(&ctx, 1);
    assert_eq!(relay.player_count(), 1);
    with_mock_host(|h| {
        assert!(h.emitted_msgs.iter().any(|(kind, _)| kind == "player_joined"));
        assert!(h.sent_msgs.iter().any(|(pid, kind, _)| *pid == 2 && kind == "chat"));
        assert!(h.sent_to.iter().any(|(pid, rel, data)| *pid == 2 && !rel && data == b"inp"));
    });

    // 2. LobbyRoom & QueueRoom
    reset_mock_host();
    let mut lobby = LobbyRoom::default();
    lobby.upsert_room("arena-1", 2, 8);
    lobby.upsert_room("arena-2", 1, 4);
    assert!(lobby.remove_room("arena-2"));
    assert!(!lobby.remove_room("missing"));
    lobby.on_join(&ctx, 10);
    lobby.on_leave(&ctx, 10);
    with_mock_host(|h| {
        assert!(h.sent_msgs.iter().any(|(pid, kind, _)| *pid == 10 && kind == "rooms"));
    });

    reset_mock_host();
    let mut queue = QueueRoom::new(2, 10);
    queue.on_join(&ctx, 1);
    queue.on_join(&ctx, 2);
    queue.on_tick(&ctx, 1, 16.0);
    queue.on_join(&ctx, 3);
    assert_eq!(queue.queue.len(), 1);
    queue.on_leave(&ctx, 3);
    assert_eq!(queue.queue.len(), 0);
    with_mock_host(|h| {
        assert!(h.sent_msgs.iter().any(|(_, kind, _)| kind == "match_ready"));
    });

    // 3. PluginSet lifecycle hooks
    struct CountPlugin(Rc<Cell<u32>>);
    impl RoomPlugin for CountPlugin {
        fn on_create(&mut self, _: &RoomContext) { self.0.set(self.0.get() + 1); }
        fn on_join(&mut self, _: &RoomContext, _: i32) { self.0.set(self.0.get() + 1); }
        fn on_tick(&mut self, _: &RoomContext, _: i32, _: f32) { self.0.set(self.0.get() + 1); }
        fn on_leave(&mut self, _: &RoomContext, _: i32) { self.0.set(self.0.get() + 1); }
        fn on_dispose(&mut self, _: &RoomContext) { self.0.set(self.0.get() + 1); }
    }
    let hits = Rc::new(Cell::new(0));
    let mut pset = PluginSet::new();
    assert!(pset.is_empty());
    assert_eq!(pset.len(), 0);
    pset.add(CountPlugin(hits.clone()));
    assert!(!pset.is_empty());
    assert_eq!(pset.len(), 1);
    pset.dispatch_create(&ctx);
    pset.dispatch_join(&ctx, 1);
    pset.dispatch_tick(&ctx, 1, 0.016);
    pset.dispatch_leave(&ctx, 1);
    pset.dispatch_dispose(&ctx);
    assert_eq!(hits.get(), 5);

    // 4. StateTracker::flush / MapTracker::flush / encode_state_timed / GameRoom defaults
    reset_mock_host();
    let mut st = StateTracker::new(prop_tests::PropPlayer { hp: 50, x: 1.0 });
    assert!(!st.flush(&ctx.net()));
    st.state.hp = 60;
    assert!(st.flush(&ctx.net()));
    assert!(!st.flush(&ctx.net()));
    st.send_snapshot(&ctx.net(), 5);

    let mut mt = MapTracker::<prop_tests::PropPlayer>::new();
    assert!(mt.is_empty());
    mt.insert(1, prop_tests::PropPlayer { hp: 100, x: 2.0 });
    assert_eq!(mt.len(), 1);
    assert!(!mt.is_empty());
    assert!(mt.flush(&ctx.net()));
    assert!(!mt.flush(&ctx.net()));
    mt.send_snapshot(&ctx.net(), 5);

    let timed = encode_state_timed(1234, 9, b"st");
    assert!(matches!(
        decode_envelope(&timed),
        Some(Envelope::StateTimed { s_now_ms: 1234, input_seq: 9, payload: b"st" })
    ));

    #[derive(Default)]
    struct MinimalRoom(u32);
    impl GameRoom for MinimalRoom {
        fn on_input(&mut self, _: &RoomContext, _: i32, payload: &[u8]) {
            self.0 += payload.len() as u32;
        }
    }
    let mut mr = MinimalRoom::default();
    assert!(mr.on_auth(&ctx, 1));
    mr.on_command(&ctx, 1, 1, b"abc");
    assert_eq!(mr.0, 3);
}
