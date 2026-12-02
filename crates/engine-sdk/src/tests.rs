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
            _client: crate::Client,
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
    assert!(set.dispatch_message(&ctx, 1.into(), "chat", b"hi"));
    assert!(!set.dispatch_message(&ctx, 1.into(), "move", b"1,0"));
}

#[test]
fn queue_room_forms_matches_by_size_and_timeout() {
    let mut q = QueueRoom::new(2, 100);
    let ctx = RoomContext;
    q.on_join(&ctx, 1.into(), Default::default());
    assert!(q.drain_matches().is_empty());

    q.on_join(&ctx, 2.into(), Default::default());
    let matches = q.drain_matches();
    assert_eq!(matches, vec![vec![1, 2]]);
    assert!(q.queue.is_empty());

    // Single player waiting past max_wait_ticks triggers backfill match
    q.current_tick = 10;
    q.on_join(&ctx, 3.into(), Default::default());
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
    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, crate::StateSync)]
    pub struct PlayerState {
        pub hp: i32,
        #[sync(unreliable)]
        pub x: f32,
        #[sync(unreliable)]
        pub y: f32,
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
    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, crate::StateSync)]
    pub struct Unit {
        pub hp: i32,
        #[sync(unreliable)]
        pub x: f32,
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

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, crate::StateSync)]
    pub struct PropPlayer {
        pub hp: i32,
        #[sync(unreliable)]
        pub x: f32,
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
    ctx.net().set_state_stamp(false);
    assert!(!with_mock_host(|h| h.state_stamp));
    ctx.net().set_state_stamp(true);
    assert!(with_mock_host(|h| h.state_stamp));

    use crate::{Quat, Vec2, Vec3};

    // Spatial 2D & 3D
    ctx.s2d().set(1, Vec2::new(1.0, 2.0));
    assert_eq!(ctx.s2d().near(Vec2::new(1.0, 2.0), 10.0), 3);
    ctx.s2d().del(1);
    ctx.s3d().set(1, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(ctx.s3d().near(Vec3::new(1.0, 2.0, 3.0), 10.0), 4);
    ctx.s3d().del(1);

    // Physics 2D & 3D
    assert!(ctx.p2d().ball(1, 0, Vec2::new(1.0, 2.0), 0.5));
    ctx.p2d().step(0.016);
    assert_eq!(ctx.p2d().position(1), Some(Vec2::new(1.5, 2.5)));
    let hit2 = ctx.p2d().ray(Vec2::ZERO, Vec2::X, 10.0);
    assert!(hit2.hit && hit2.entity_id == 12 && (hit2.toi - 4.5).abs() < 1e-6);

    assert!(ctx.p3d().ball(2, 1, Vec3::new(1.0, 2.0, 3.0), 0.5));
    ctx.p3d().step(0.016);
    assert_eq!(ctx.p3d().position(2), Some(Vec3::new(1.0, 2.0, 3.0)));
    let hit3 = ctx.p3d().ray(Vec3::ZERO, Vec3::X, 20.0);
    assert!(hit3.hit && hit3.entity_id == 34 && (hit3.toi - 7.25).abs() < 1e-6);

    // Nav & Voice
    assert!(ctx.nav().init_grid(16, 16));
    ctx.nav().set_blocked(3, 4, true);
    assert_eq!(ctx.nav().path(0, 0, 1, 2), vec![0, 0, 1, 2]);
    ctx.voice().set_position(7, Vec3::new(1.0, 2.0, 3.0));
    ctx.voice().set_mute(7, true);
    ctx.voice().set_deafened(7, false);
    ctx.voice().set_peer_mute(7, 8, true);

    // Rewind
    ctx.rewind_record(1, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(ctx.rewind_sample(1, 5.0), Some(Vec3::new(9.0, 8.0, 7.0)));
    assert_eq!(ctx.rewind_at_rtt(1, 7, 60.0), Some(Vec3::new(6.0, 5.0, 4.0)));
    ctx.rewind_record_pose(1, Vec3::ZERO, Quat::IDENTITY);
    ctx.add_hitbox(1, 1, HitShape::Sphere { center: Vec3::ZERO, radius: 0.5 });
    ctx.add_hitbox(1, 2, HitShape::Box { center: Vec3::ZERO, half: Vec3::splat(0.5) });
    ctx.add_hitbox(1, 3, HitShape::Capsule { a: Vec3::ZERO, b: Vec3::Y, radius: 0.2 });
    ctx.add_wall(HitShape::Sphere { center: Vec3::ZERO, radius: 1.0 }, Quat::IDENTITY);
    ctx.add_wall(HitShape::Box { center: Vec3::ZERO, half: Vec3::ONE }, Quat::IDENTITY);
    ctx.add_wall(HitShape::Capsule { a: Vec3::ZERO, b: Vec3::Y, radius: 0.5 }, Quat::IDENTITY);
    assert_eq!(ctx.rewind_raycast(7, Vec3::ZERO, Vec3::Z, 50.0, 7).unwrap().entity_id, 11);
    assert!(matches!(ctx.rewind_sweep(7, Vec3::ZERO, Vec3::Z, 50.0, 0.2, 7), Some(Impact::Wall { .. })));
    assert_eq!(ctx.rewind_blast(7, Vec3::ZERO, 5.0, 7, true).len(), 1);
    ctx.clear_hitboxes(1);
    ctx.clear_walls();
    ctx.rewind_remove(1);

    ctx.interest().set(1, Vec2::new(10.0, 20.0));
    ctx.interest().observe(Client::new(7), Vec2::new(10.0, 20.0), 150.0);
    ctx.interest().budget(600);
    ctx.view_add(Client::new(7), 99);
    assert!(ctx.view_has(Client::new(7), 99));
    ctx.view_remove(Client::new(7), 99);
    assert!(!ctx.view_has(Client::new(7), 99));

    with_mock_host(|h| {
        assert_eq!(h.kicked, vec![7]);
        assert_eq!(h.winners, vec![7]);
        assert_eq!(h.reconnections, vec![(7, 15)]);
        assert_eq!(h.webhooks, vec![(1, "ev".into(), "{}".into())]);
        assert!(!h.sent_to.is_empty());
        assert!(!h.broadcasts.is_empty());
        assert_eq!(
            crate::decode_envelope(&h.broadcasts[0].1),
            Some(crate::Envelope::Message {
                msg_type: "broadcast",
                payload: b"b",
            })
        );
        assert!(!h.sent_msgs.is_empty());
        assert!(!h.emitted_msgs.is_empty());
        assert!(!h.synced_states.is_empty());
        assert!(!h.synced_timed.is_empty());
        assert!(h.ops.iter().any(|i: &String| i == "interest_set:1:10:20"));
        assert!(h.ops.iter().any(|i: &String| i == "interest_observe:7:10:20:150"));
        assert!(h.ops.iter().any(|i: &String| i == "interest_budget:600"));
        assert!(h.ops.len() >= 18);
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
    relay.on_join(&ctx, 1.into(), Default::default());
    relay.on_join(&ctx, 1.into(), Default::default()); // duplicate ignored
    relay.on_join(&ctx, 2.into(), Default::default());
    assert_eq!(relay.player_count(), 2);
    relay.on_message(&ctx, 1.into(), "chat", b"hi");
    relay.on_input(&ctx, 1.into(), b"inp");
    relay.on_leave(&ctx, 1.into(), true);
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
    lobby.on_join(&ctx, 10.into(), Default::default());
    lobby.on_leave(&ctx, 10.into(), true);
    with_mock_host(|h| {
        assert!(h.sent_msgs.iter().any(|(pid, kind, _)| *pid == 10 && kind == "rooms"));
    });

    reset_mock_host();
    let mut queue = QueueRoom::new(2, 10);
    queue.on_join(&ctx, 1.into(), Default::default());
    queue.on_join(&ctx, 2.into(), Default::default());
    queue.on_tick(&ctx, 1, 16.0);
    queue.on_join(&ctx, 3.into(), Default::default());
    assert_eq!(queue.queue.len(), 1);
    queue.on_leave(&ctx, 3.into(), true);
    assert_eq!(queue.queue.len(), 0);
    with_mock_host(|h| {
        assert!(h.sent_msgs.iter().any(|(_, kind, _)| kind == "match_ready"));
    });

    // 3. PluginSet lifecycle hooks
    struct CountPlugin(Rc<Cell<u32>>);
    impl RoomPlugin for CountPlugin {
        fn on_create(&mut self, _: &RoomContext) { self.0.set(self.0.get() + 1); }
        fn on_join(&mut self, _: &RoomContext, _: crate::Client) { self.0.set(self.0.get() + 1); }
        fn on_tick(&mut self, _: &RoomContext, _: i32, _: f32) { self.0.set(self.0.get() + 1); }
        fn on_leave(&mut self, _: &RoomContext, _: crate::Client) { self.0.set(self.0.get() + 1); }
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
    pset.dispatch_join(&ctx, 1.into());
    pset.dispatch_tick(&ctx, 1, 0.016);
    pset.dispatch_leave(&ctx, 1.into());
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
        type Options = ();
        fn on_input(&mut self, _: &RoomContext, _: crate::Client, payload: &[u8]) {
            self.0 += payload.len() as u32;
        }
    }
    let mut mr = MinimalRoom::default();
    assert!(mr.on_auth(&ctx, 1.into(), &()).is_ok());
    mr.on_command(&ctx, 1.into(), 1, b"abc");
    assert_eq!(mr.0, 3);
}

#[test]
fn room_clock_and_dispatch_msg_macro() {
    use crate::{RoomClock, RoomContext};

    #[derive(Default)]
    struct State {
        timeouts: u32,
        intervals: u32,
        dispatched: i32,
    }

    let ctx = RoomContext;
    let mut state = State::default();
    let mut clock = RoomClock::<State>::new();
    assert!(clock.is_empty());

    let t1 = clock.set_timeout(50.0, |s, _| s.timeouts += 1);
    let t_cancel = clock.set_timeout(20.0, |s, _| s.timeouts += 100);
    assert!(clock.cancel(t_cancel));
    assert!(!clock.cancel(t_cancel)); // double cancel returns false
    let _i1 = clock.set_interval(30.0, |s, _| s.intervals += 1);
    assert_eq!(clock.len(), 2);

    clock.tick(&mut state, &ctx, 25.0);
    assert_eq!(state.timeouts, 0);
    assert_eq!(state.intervals, 0);

    clock.tick(&mut state, &ctx, 35.0); // elapsed=60ms -> t1 fired, i1 fired twice (30 & 60)
    assert_eq!(state.timeouts, 1);
    assert_eq!(state.intervals, 2);
    assert_eq!(clock.elapsed_ms(), 60.0);
    assert!(!clock.cancel(t1)); // one-shot already fired & removed
    assert_eq!(clock.len(), 1);

    clock.clear();
    assert!(clock.is_empty());

    // Typed enum message send/emit/decode
    #[derive(Debug, PartialEq, crate::Serialize, crate::Deserialize)]
    enum ClientMsg {
        Add(i32),
    }
    let bytes = postcard::to_allocvec(&ClientMsg::Add(42)).unwrap();
    if let Some(ClientMsg::Add(val)) = ctx.net().decode::<ClientMsg>(&bytes) {
        state.dispatched += val;
    }
    ctx.net().emit_enum(&ClientMsg::Add(1));
    assert_eq!(state.dispatched, 42);
}

#[test]
fn zero_copy_pod_and_auto_sync_macro() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{AutoSync, Pod, RoomContext, Syncable, Zeroable};

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
    struct InputCmd {
        dx: f32,
        dy: f32,
        buttons: u32,
    }

    #[derive(Default, AutoSync)]
    struct SyncRoom {
        #[sync]
        st: StateTracker<prop_tests::PropPlayer>,
        #[sync]
        mt: MapTracker<prop_tests::PropPlayer>,
        _other: i32,
    }

    reset_mock_host();
    let ctx = RoomContext;
    let cmd = InputCmd {
        dx: 1.5,
        dy: -0.5,
        buttons: 3,
    };
    ctx.net().send_pod(7, false, &cmd);
    ctx.net().broadcast_pod(true, &cmd);

    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        assert_eq!(ctx.net().decode_pod::<InputCmd>(&h.sent_to[0].2), Some(cmd));
        assert_eq!(ctx.net().decode_pod::<InputCmd>(&[1, 2]), None);
        assert_eq!(h.broadcasts.len(), 1);
    });

    let mut room = SyncRoom {
        st: StateTracker::new(prop_tests::PropPlayer { hp: 10, x: 0.0 }),
        mt: MapTracker::new(),
        _other: 99,
    };
    room.mt.insert(1, prop_tests::PropPlayer { hp: 20, x: 1.0 });
    room.st.state.hp = 15;
    room.sync_all(&ctx);
    room.snapshot_all(&ctx, crate::Client::new(7));
    assert!(!room.st.flush_to(&ctx.net()));
    assert!(!room.mt.flush_to(&ctx.net()));
}

#[test]
fn client_handle_exposes_jwt_auth_options_rtt_and_messaging() {
    use crate::abi::{OptionScope, reset_mock_host, with_mock_host};
    use crate::{Client, Deserialize, JoinOptions, RoomContext};

    #[derive(Debug, Default, PartialEq, Deserialize)]
    struct MyJoin {
        skin: String,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct MyClaims {
        sub: String,
        role: String,
    }

    reset_mock_host();
    with_mock_host(|h| {
        h.options.insert((OptionScope::Auth as i32, 9, "sub".into()), "user_123".into());
        h.options.insert((OptionScope::Auth as i32, 9, "".into()), r#"{"sub":"user_123","role":"vip"}"#.into());
        h.options.insert((OptionScope::Join as i32, 9, "skin".into()), "cyber".into());
        h.options.insert((OptionScope::Join as i32, 9, "team".into()), "2".into());
        h.options.insert((OptionScope::Auth as i32, 9, "level".into()), "15".into());
        h.options.insert((OptionScope::Join as i32, 9, "".into()), r#"{"skin":"cyber"}"#.into());
        h.client_rtt = 28.0;
        h.client_jitter = 3.5;
    });

    let ctx = RoomContext;
    let c: Client = ctx.client(9);
    assert_eq!(c.id(), 9);
    assert_eq!(c.auth("sub").as_deref(), Some("user_123"));
    assert_eq!(
        c.auth_claims::<MyClaims>(),
        Some(MyClaims { sub: "user_123".into(), role: "vip".into() })
    );
    let opts = JoinOptions::from_client(c);
    assert_eq!(opts.parse::<MyJoin>(), MyJoin { skin: "cyber".into() });
    assert_eq!(c.join_option("skin").as_deref(), Some("cyber"));
    assert_eq!(c.join_option_as::<u32>("team"), Some(2));
    assert_eq!(c.auth_as::<i32>("level"), Some(15));
    assert_eq!(c.join_options_json().as_deref(), Some(r#"{"skin":"cyber"}"#));
    assert_eq!(c.rtt(), 28.0);
    assert_eq!(c.jitter(), 3.5);
    c.set_view_delay(60.0);
    c.send_raw("hi", b"yo");
    c.send_typed("num", &77i32);
    c.send_raw_bytes(false, b"raw");
    c.allow_reconnection(12);
    c.kick();

    with_mock_host(|h| {
        assert_eq!(h.kicked, vec![9]);
        assert_eq!(h.reconnections, vec![(9, 12)]);
        assert_eq!(h.sent_msgs.len(), 2);
        assert_eq!(h.sent_to, vec![(9, false, b"raw".to_vec())]);
    });
}

#[test]
fn map_schema_insertion_order_independence() {
    use crate::collections::MapSchema;
    use crate::state::SyncField;

    let mut a = MapSchema::<i32>::new();
    let mut b = a.clone(); // identical node_id

    for (k, v) in [("zeta", 4), ("alpha", 1), ("mu", 3), ("beta", 2)] {
        a.insert(k, v);
    }
    for (k, v) in [("beta", 2), ("mu", 3), ("alpha", 1), ("zeta", 4)] {
        b.insert(k, v);
    }

    let mut snap_a = Vec::new();
    let mut snap_b = Vec::new();
    a.encode_children_snapshot(&mut snap_a);
    b.encode_children_snapshot(&mut snap_b);
    assert_eq!(snap_a, snap_b, "MapSchema snapshot must be insertion-order independent");

    // Keys must appear in ascending lexicographical order ("alpha", "beta", "mu", "zeta")
    let pos_alpha = snap_a.windows(5).position(|w| w == b"alpha").unwrap();
    let pos_beta = snap_a.windows(4).position(|w| w == b"beta").unwrap();
    let pos_mu = snap_a.windows(2).position(|w| w == b"mu").unwrap();
    let pos_zeta = snap_a.windows(4).position(|w| w == b"zeta").unwrap();
    assert!(pos_alpha < pos_beta && pos_beta < pos_mu && pos_mu < pos_zeta);

    // Diff with removals + additions in same tick must also be byte-identical
    let mut prev_a = a.clone();
    let mut prev_b = b.clone();
    a.remove("zeta");
    a.remove("alpha");
    a.insert("omega", 9);
    a.insert("aardvark", 0);

    b.remove("alpha");
    b.remove("zeta");
    b.insert("aardvark", 0);
    b.insert("omega", 9);

    let (mut rel_a, mut unrel_a) = (Vec::new(), Vec::new());
    let (mut rel_b, mut unrel_b) = (Vec::new(), Vec::new());
    a.diff_children(&mut prev_a, &mut rel_a, &mut unrel_a);
    b.diff_children(&mut prev_b, &mut rel_b, &mut unrel_b);
    assert_eq!(rel_a, rel_b, "MapSchema diff reliable bytes must match");
    assert_eq!(unrel_a, unrel_b, "MapSchema diff unreliable bytes must match");
}

#[test]
fn map_tracker_insertion_order_and_removes_deterministic() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::RoomContext;

    let mut a = MapTracker::new();
    let mut b = MapTracker::new();

    for id in [5, 1, 9, 3] {
        a.insert(id, prop_tests::PropPlayer { hp: id * 10, x: id as f32 });
    }
    for id in [3, 9, 1, 5] {
        b.insert(id, prop_tests::PropPlayer { hp: id * 10, x: id as f32 });
    }

    assert_eq!(a.snapshot(), b.snapshot(), "MapTracker snapshot must be insertion-order independent");
    assert_eq!(a.take_split(), b.take_split(), "MapTracker initial take_split must match");

    // Mutate and remove subsets in different orders
    a.remove(9);
    a.remove(1);
    a.get_mut(5).unwrap().x = 55.0;
    a.get_mut(3).unwrap().hp = 333;

    b.remove(1);
    b.remove(9);
    b.get_mut(3).unwrap().hp = 333;
    b.get_mut(5).unwrap().x = 55.0;

    assert_eq!(a.take_split(), b.take_split(), "MapTracker delta + removes must match");

    // Also verify flush(&net) emits identical bytes
    reset_mock_host();
    a.insert(7, prop_tests::PropPlayer { hp: 70, x: 7.0 });
    a.remove(5);
    let ctx = RoomContext;
    assert!(a.flush(&ctx.net()));
    let flushed_a = with_mock_host(|h| h.synced_states.clone());

    reset_mock_host();
    b.remove(5);
    b.insert(7, prop_tests::PropPlayer { hp: 70, x: 7.0 });
    assert!(b.flush(&ctx.net()));
    let flushed_b = with_mock_host(|h| h.synced_states.clone());

    assert_eq!(flushed_a, flushed_b, "MapTracker::flush must emit identical bytes");
}

#[test]
fn sdk_5a_send_and_broadcast_consolidation() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{Client, CygMessage, RoomContext};

    #[derive(CygMessage)]
    enum Ev {
        Ping { seq: i32 },
    }

    reset_mock_host();
    let ctx = RoomContext;
    let c = Client::new(42);
    c.send(&Ev::Ping { seq: 1 });
    c.send_event(&Ev::Ping { seq: 2 });
    c.send_raw("custom", b"payload");
    ctx.broadcast(&Ev::Ping { seq: 3 });
    ctx.broadcast_except(c, &Ev::Ping { seq: 4 });

    with_mock_host(|h| {
        // The server schema is announced lazily, right before the first `__bin` message.
        assert_eq!(h.sent_msgs.len(), 4);
        assert_eq!(h.sent_msgs[0].1, "__server_schema");
        assert_eq!(h.sent_msgs[1].1, crate::messages::BIN_MSG_KIND);
        assert_eq!(h.sent_msgs[2].1, "Ping");
        assert_eq!(h.sent_msgs[2].2, br#"{"seq":2}"#);
        assert_eq!(h.sent_msgs[3], (42, "custom".to_string(), b"payload".to_vec()));
        assert_eq!(h.emitted_msgs.len(), 1);
        assert_eq!(h.emitted_msgs[0].0, "Ping");
        assert_eq!(h.emitted_msgs[0].1, br#"{"seq":3}"#);
        assert_eq!(h.emitted_msgs_except.len(), 1);
        assert_eq!(h.emitted_msgs_except[0].0, 42);
        assert_eq!(h.emitted_msgs_except[0].1, "Ping");
        assert_eq!(h.emitted_msgs_except[0].2, br#"{"seq":4}"#);
    });
}

#[test]
fn sdk_5b_typed_options_and_rejectable_on_auth() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::client::parse_join_options;
    use crate::{AuthError, Client, Deserialize, GameRoom, RoomContext};

    #[derive(Default, Debug, PartialEq, Deserialize)]
    #[serde(crate = "crate::serde")]
    struct CustomOpts {
        #[serde(default)]
        level: u32,
    }

    #[derive(Default)]
    struct AuthRoom {
        joined_level: u32,
    }

    impl GameRoom for AuthRoom {
        type Options = CustomOpts;
        fn on_auth(
            &mut self,
            _ctx: &RoomContext,
            _client: Client,
            options: &CustomOpts,
        ) -> Result<(), AuthError> {
            if options.level < 5 {
                return Err(AuthError::with_code(4003, "level too low"));
            }
            Ok(())
        }
        fn on_join(&mut self, _ctx: &RoomContext, _client: Client, options: CustomOpts) {
            self.joined_level = options.level;
        }
    }

    reset_mock_host();
    with_mock_host(|h| {
        h.options.insert((1, 1, String::new()), r#"{"level":"not_a_number"}"#.into());
        h.options.insert((1, 2, String::new()), r#"{"level":2}"#.into());
        h.options.insert((1, 3, String::new()), r#"{"level":10}"#.into());
    });

    // Invalid JSON/schema must return Err, not silently fall back to Default
    assert!(parse_join_options::<CustomOpts>(Client::new(1)).is_err());

    let mut room = AuthRoom::default();
    let opts2 = parse_join_options::<CustomOpts>(Client::new(2)).unwrap();
    let err = room.on_auth(&RoomContext, Client::new(2), &opts2).unwrap_err();
    assert_eq!(err.code, 4003);
    assert_eq!(err.message, "level too low");

    let opts3 = parse_join_options::<CustomOpts>(Client::new(3)).unwrap();
    assert!(room.on_auth(&RoomContext, Client::new(3), &opts3).is_ok());
    room.on_join(&RoomContext, Client::new(3), opts3);
    assert_eq!(room.joined_level, 10);
}

#[test]
fn sdk_5c_new_sync_fields_array_ops_and_unified_map_schema() {
    use crate::{ArraySchema, MapSchema, StateSync, StateTracker, SyncField, Vec2, Vec3};

    #[derive(Debug, Clone, PartialEq, Default, StateSync)]
    struct Unit {
        hp: i32,
        pos2: Vec2,
    }

    #[derive(Debug, Clone, PartialEq, Default, StateSync)]
    struct RichState {
        big_i: i64,
        big_u: u64,
        precise: f64,
        p2: Vec2,
        p3: Vec3,
        arr: ArraySchema<i32>,
        str_map: MapSchema<i32>,
        id_map: MapSchema<Unit, i32>,
    }

    // Verify SyncField::KIND and NaN bitwise equality
    assert_eq!(<i64 as SyncField>::KIND, crate::state::KIND_I64);
    assert_eq!(<u64 as SyncField>::KIND, crate::state::KIND_U64);
    assert_eq!(<f64 as SyncField>::KIND, crate::state::KIND_F64);
    assert_eq!(<Vec2 as SyncField>::KIND, crate::state::KIND_VEC2);
    assert_eq!(<Vec3 as SyncField>::KIND, crate::state::KIND_VEC3);
    assert!(f64::NAN.field_eq(&f64::NAN));
    assert!(Vec2::new(f32::NAN, 1.0).field_eq(&Vec2::new(f32::NAN, 1.0)));
    assert!(Vec3::new(1.0, f32::NAN, 2.0).field_eq(&Vec3::new(1.0, f32::NAN, 2.0)));

    // Verify ts_definition() and ts_view_class()
    let ts = RichState::ts_definition();
    assert!(ts.contains("big_i: bigint;"));
    assert!(ts.contains("big_u: bigint;"));
    assert!(ts.contains("precise: number;"));
    assert!(ts.contains("p2: { x: number; y: number };"));
    assert!(ts.contains("p3: { x: number; y: number; z: number };"));
    assert!(ts.contains("arr: ArrayView<number>;"));
    assert!(ts.contains("str_map: MapView<number>;"));
    assert!(ts.contains("id_map: MapView<Unit>;"));
    let view_ts = RichState::ts_view_class();
    assert!(view_ts.contains("get big_i(): bigint"));
    assert!(view_ts.contains("get p2(): { x: number; y: number }"));
    assert!(view_ts.contains("get p3(): { x: number; y: number; z: number }"));

    let mut tracker = StateTracker::new(RichState::default());
    tracker.state.big_i = -9_000_000_000;
    tracker.state.big_u = 18_000_000_000;
    tracker.state.precise = 3.141592653589793;
    tracker.state.p2 = Vec2::new(1.5, -2.5);
    tracker.state.p3 = Vec3::new(1.0, 2.0, 3.0);
    tracker.state.arr.push(10);
    tracker.state.arr.push(30);
    tracker.state.arr.insert(1, 20);
    for x in tracker.state.arr.iter_mut() {
        *x += 1;
    }
    assert_eq!(tracker.state.arr.remove(0), 11);
    assert_eq!(&*tracker.state.arr, &[21, 31]);

    tracker.state.str_map.insert("gold", 500);
    tracker.state.id_map.insert(7, Unit { hp: 80, pos2: Vec2::new(4.0, 5.0) });
    for (_, u) in tracker.state.id_map.iter_mut() {
        u.hp += 20;
    }
    assert_eq!(tracker.state.id_map.get(&7).unwrap().hp, 100);

    // Encode snapshot and decode with cyg_client::ClientState
    RichState::register();
    let snap = tracker.state.snapshot();
    let mut cs = cyg_client::ClientState::new();
    let desc = crate::schema_descriptor();
    let mut schema_pkt = Vec::with_capacity(1 + desc.len());
    schema_pkt.push(engine_webrtc_protocol::state::tag::SCHEMA);
    schema_pkt.extend_from_slice(desc.as_bytes());
    cs.feed_packet(&schema_pkt);

    let mut framed = Vec::with_capacity(1 + snap.len());
    framed.push(engine_webrtc_protocol::state::tag::STATE);
    framed.extend_from_slice(&snap);
    cs.feed_packet(&framed);
    assert_eq!(cs.get_field(0, "big_i"), Some(&cyg_client::EntityValue::I64(-9_000_000_000)));
    assert_eq!(cs.get_field(0, "big_u"), Some(&cyg_client::EntityValue::U64(18_000_000_000)));
    assert_eq!(cs.get_field(0, "p2"), Some(&cyg_client::EntityValue::Vec2([1.5, -2.5])));
    assert_eq!(cs.get_field(0, "p3"), Some(&cyg_client::EntityValue::Vec3([1.0, 2.0, 3.0])));

    // Diff mutation and removal on unified MapSchema
    tracker.state.id_map.get_mut(&7).unwrap().hp = 55;
    let patch = tracker.take_split();
    assert!(patch.reliable.is_some());
    let rel = patch.reliable.unwrap();
    let mut framed_rel = vec![engine_webrtc_protocol::state::tag::STATE];
    framed_rel.extend_from_slice(&rel);
    cs.feed_packet(&framed_rel);
    let map_id = tracker.state.id_map.node_id();
    let unit_ref = match cs.collection(map_id) {
        Some(cyg_client::Collection::Map(m)) => match m.get("7") {
            Some(cyg_client::EntityValue::Ref(id)) => *id,
            other => panic!("integer key `7` must map to a nested entity, got {other:?}"),
        },
        other => panic!("id_map collection missing: {other:?}"),
    };
    assert_eq!(cs.get_i32(unit_ref, "hp"), Some(55), "diffed nested value reaches the client");
    match cs.collection(tracker.state.str_map.node_id()) {
        Some(cyg_client::Collection::Map(m)) => {
            assert_eq!(m.get("gold"), Some(&cyg_client::EntityValue::I32(500)));
        }
        other => panic!("str_map collection missing: {other:?}"),
    }

    // Removal must reach the client too.
    assert_eq!(tracker.state.id_map.remove(&7).unwrap().hp, 55);
    let patch = tracker.take_split();
    let mut framed_rel = vec![engine_webrtc_protocol::state::tag::STATE];
    framed_rel.extend_from_slice(&patch.reliable.expect("map removal is reliable"));
    cs.feed_packet(&framed_rel);
    match cs.collection(map_id) {
        Some(cyg_client::Collection::Map(m)) => assert!(m.get("7").is_none()),
        other => panic!("id_map collection missing: {other:?}"),
    }
    assert!(!cs.entity_ids().contains(&unit_ref), "removed map value's entity is dropped");
}

#[test]
fn sdk_5d_clock_ctx_and_aliases_and_consented_leave() {
    use crate::{Client, GameRoom, RoomContext, TimerId};
    use std::cell::Cell;
    use std::rc::Rc;

    crate::clock::reset_room_clock();
    let ctx = RoomContext;
    let _p2 = ctx.physics2d();
    let _p3 = ctx.physics3d();
    let _s2 = ctx.spatial2d();
    let _s3 = ctx.spatial3d();

    let hits = Rc::new(Cell::new(0u32));
    let hits_cb = hits.clone();
    let _cb_id = ctx.clock().set_timeout(50.0, move |_| {
        hits_cb.set(hits_cb.get() + 1);
    });
    let t_after = ctx.clock().after(100.0);
    let t_every = ctx.clock().every(40.0);
    let t_cancel = ctx.clock().after(10.0);
    assert!(ctx.clock().cancel(t_cancel));

    let mut fired = Vec::<TimerId>::new();
    crate::clock::tick_room_clock(60.0, |id| fired.push(id));
    assert_eq!(hits.get(), 1);
    assert_eq!(fired, vec![t_every]);
    fired.clear();
    crate::clock::tick_room_clock(40.0, |id| fired.push(id));
    assert_eq!(fired.len(), 2);
    assert!(fired.contains(&t_after));
    assert!(fired.contains(&t_every));

    #[derive(Default)]
    struct LeaveProbe(Option<bool>);
    impl GameRoom for LeaveProbe {
        type Options = ();
        fn on_leave(&mut self, _ctx: &RoomContext, _client: Client, consented: bool) {
            self.0 = Some(consented);
        }
    }
    let mut lp = LeaveProbe::default();
    lp.on_leave(&ctx, Client::new(1), false);
    assert_eq!(lp.0, Some(false));
    lp.on_leave(&ctx, Client::new(1), true);
    assert_eq!(lp.0, Some(true));
}

#[test]
fn sdk_5c_array_insert_remove_diffs_reach_client() {
    use crate::{ArraySchema, Nested, StateSync, StateTracker};
    use cyg_client::{ClientState, Collection, EntityValue};
    use engine_webrtc_protocol::state::tag;

    #[derive(Debug, Clone, PartialEq, Default, StateSync)]
    struct Item {
        hp: i32,
    }

    #[derive(Debug, Clone, PartialEq, Default, StateSync)]
    struct Bag {
        nums: ArraySchema<i32>,
        items: ArraySchema<Nested<Item>>,
    }

    fn feed(cs: &mut ClientState, body: &[u8]) {
        let mut framed = Vec::with_capacity(1 + body.len());
        framed.push(tag::STATE);
        framed.extend_from_slice(body);
        cs.feed_packet(&framed);
    }

    let mut tracker = StateTracker::new(Bag::default());
    for n in [1, 2, 3] {
        tracker.state.nums.push(n);
        tracker.state.items.push(Nested::new(Item { hp: n * 10 }));
    }
    let ids: Vec<i32> = tracker.state.items.iter().map(Nested::node_id).collect();
    let (nums_id, items_id) = (tracker.state.nums.node_id(), tracker.state.items.node_id());

    // Advance `prev` to the populated state so later patches are true deltas.
    let _ = tracker.take_split();
    Bag::register();
    let mut cs = ClientState::new();
    let desc = crate::schema_descriptor();
    let mut schema_pkt = vec![tag::SCHEMA];
    schema_pkt.extend_from_slice(desc.as_bytes());
    cs.feed_packet(&schema_pkt);
    feed(&mut cs, &tracker.state.snapshot());

    let nums = |cs: &ClientState| match cs.collection(nums_id) {
        Some(Collection::Array(a)) => a.iter().flatten().cloned().collect::<Vec<_>>(),
        other => panic!("nums collection missing: {other:?}"),
    };
    let refs = |cs: &ClientState| match cs.collection(items_id) {
        Some(Collection::Array(a)) => a.iter().flatten().cloned().collect::<Vec<_>>(),
        other => panic!("items collection missing: {other:?}"),
    };
    assert_eq!(
        nums(&cs),
        [1, 2, 3].map(EntityValue::I32),
        "initial primitive array"
    );
    assert_eq!(refs(&cs), ids.iter().map(|&i| EntityValue::Ref(i)).collect::<Vec<_>>());
    for id in &ids {
        assert!(cs.entity_ids().contains(id), "entity {id} created by snapshot");
    }

    // Middle insert on a primitive array and front removal on a nested array.
    tracker.state.nums.insert(1, 9);
    let removed = tracker.state.items.remove(0);
    assert_eq!(removed.inner.hp, 10);
    let patch = tracker.take_split();
    feed(&mut cs, patch.reliable.as_deref().expect("array edits are reliable"));

    assert_eq!(nums(&cs), [1, 9, 2, 3].map(EntityValue::I32));
    assert_eq!(
        refs(&cs),
        vec![EntityValue::Ref(ids[1]), EntityValue::Ref(ids[2])],
        "surviving nodes shift down"
    );
    let live = cs.entity_ids();
    assert!(!live.contains(&ids[0]), "removed element's entity must be dropped, not leaked");
    assert!(live.contains(&ids[1]) && live.contains(&ids[2]), "shifted survivors stay alive");
    assert_eq!(cs.get_i32(ids[1], "hp"), Some(20));
    assert_eq!(cs.get_i32(ids[2], "hp"), Some(30));

    // Shrinking from the middle and iter_mut edits also converge.
    tracker.state.nums.remove(1);
    for item in tracker.state.items.iter_mut() {
        item.inner.hp += 1;
    }
    let patch = tracker.take_split();
    feed(&mut cs, patch.reliable.as_deref().unwrap());
    assert_eq!(nums(&cs), [1, 2, 3].map(EntityValue::I32));
    assert_eq!(cs.get_i32(ids[1], "hp"), Some(21));
    assert_eq!(cs.get_i32(ids[2], "hp"), Some(31));
}

#[test]
fn cyg_backend_derive_and_mock_host() {
    use crate::{CygBackend, Deserialize, EmitError, RoomContext, Serialize};

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(crate = "crate::serde")]
    struct AnnounceBody {
        text: String,
    }

    #[derive(Debug, PartialEq, CygBackend)]
    enum BackendMsg {
        BanPlayer {
            player_id: u32,
            reason: Option<String>,
        },
        #[event("config.reload")]
        Reload,
        Announce(AnnounceBody),
        Empty {},
    }

    assert_eq!(
        BackendMsg::EVENTS,
        &["ban_player", "config.reload", "announce", "empty"]
    );
    assert_eq!(
        BackendMsg::Empty {}.encode_backend().unwrap(),
        ("empty", b"{}".to_vec())
    );
    assert_eq!(
        BackendMsg::decode_backend("empty", b"{}"),
        Some(BackendMsg::Empty {})
    );

    // Roundtrip unit
    let (ev, bytes) = BackendMsg::Reload.encode_backend().unwrap();
    assert_eq!(ev, "config.reload");
    assert_eq!(bytes, b"{}");
    assert_eq!(
        BackendMsg::decode_backend("config.reload", b"{\"ignored\":1}"),
        Some(BackendMsg::Reload)
    );

    // Roundtrip named + missing Option + extra fields ignored
    let msg = BackendMsg::BanPlayer {
        player_id: 42,
        reason: Some("cheat".into()),
    };
    let (ev, bytes) = msg.encode_backend().unwrap();
    assert_eq!(ev, "ban_player");
    assert_eq!(BackendMsg::decode_backend(ev, &bytes), Some(msg));
    assert_eq!(
        BackendMsg::decode_backend("ban_player", br#"{"player_id":7,"extra":true}"#),
        Some(BackendMsg::BanPlayer {
            player_id: 7,
            reason: None
        })
    );
    // Missing required field -> None
    assert_eq!(
        BackendMsg::decode_backend("ban_player", br#"{"reason":"x"}"#),
        None
    );

    // Roundtrip newtype
    let ann = BackendMsg::Announce(AnnounceBody {
        text: "hi".into(),
    });
    let (ev, bytes) = ann.encode_backend().unwrap();
    assert_eq!(ev, "announce");
    assert_eq!(BackendMsg::decode_backend(ev, &bytes), Some(ann));

    // Unknown event -> None
    assert_eq!(BackendMsg::decode_backend("unknown", b"{}"), None);

    // MockHost capture & error mapping
    crate::abi::with_mock_host(|h| {
        *h = Default::default();
    });
    let ctx = RoomContext;
    assert!(ctx.backend().connected());
    ctx.backend().send(&BackendMsg::Reload).unwrap();
    ctx.backend().emit("telemetry", &vec![1u32, 2]).unwrap();
    ctx.backend().emit_raw("raw_ev", r#"{"ok":true}"#).unwrap();

    crate::abi::with_mock_host(|h| {
        assert_eq!(h.backend_emits.len(), 3);
        assert_eq!(h.backend_emits[0], ("config.reload".into(), b"{}".to_vec()));
        assert_eq!(h.backend_emits[1], ("telemetry".into(), b"[1,2]".to_vec()));
        assert_eq!(
            h.backend_emits[2],
            ("raw_ev".into(), br#"{"ok":true}"#.to_vec())
        );

        h.backend_enabled = false;
    });
    assert_eq!(
        ctx.backend().emit_raw("ev", "{}"),
        Err(EmitError::Disabled)
    );

    crate::abi::with_mock_host(|h| {
        h.backend_enabled = true;
        h.backend_rc = Some(-2);
    });
    assert_eq!(
        ctx.backend().emit_raw("ev", "{}"),
        Err(EmitError::QueueFull)
    );

    crate::abi::with_mock_host(|h| {
        h.backend_rc = Some(-3);
    });
    assert_eq!(
        ctx.backend().emit_raw("ev", "{}"),
        Err(EmitError::TooLarge)
    );

    crate::abi::with_mock_host(|h| {
        h.backend_rc = None;
        h.backend_connected = false;
    });
    assert!(!ctx.backend().connected());
    assert_eq!(
        ctx.backend().emit_raw("room.reserved", "{}"),
        Err(EmitError::BadEvent)
    );
}

#[test]
fn server_schema_announced_once_per_session() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{Client, CygMessage, schema_registry};

    #[derive(CygMessage)]
    enum Out {
        Hi { n: i32 },
    }

    reset_mock_host();
    schema_registry::reset();
    let c = Client::new(7);
    schema_registry::on_client_join(7);
    c.send(&Out::Hi { n: 1 });
    c.send(&Out::Hi { n: 2 });
    with_mock_host(|h| assert_eq!(h.sent_msgs.iter().filter(|m| m.1 == "__server_schema").count(), 1));
    // Reconnect: new session needs the schema again.
    schema_registry::on_client_join(7);
    c.send(&Out::Hi { n: 3 });
    with_mock_host(|h| assert_eq!(h.sent_msgs.iter().filter(|m| m.1 == "__server_schema").count(), 2));
    schema_registry::on_client_gone(7);
}
