//! Regression tests for review findings in the Rust guest SDK.

use crate::{GameRoom, MapTracker, RoomContext, StateSync, schema_descriptor};

#[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
pub struct Hero {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
pub struct Door {
    pub open: bool,
    pub x: f32,
}

fn client_with_schema() -> cyg_client::ClientState {
    let mut client = cyg_client::ClientState::new();
    let mut schema = vec![0x04];
    schema.extend_from_slice(schema_descriptor().as_bytes());
    client.feed_packet(&schema);
    client
}

fn feed_state(client: &mut cyg_client::ClientState, ops: &[u8]) {
    let mut packet = vec![0x01];
    packet.extend_from_slice(ops);
    client.feed_packet(&packet);
}

#[test]
fn rust_state_patches_decode_in_cyg_client() {
    let mut heroes = MapTracker::<Hero>::new();
    let mut doors = MapTracker::<Door>::new();
    heroes.insert(
        7,
        Hero {
            hp: 90,
            x: 1.5,
            name: "ana".into(),
        },
    );
    doors.insert(9, Door { open: true, x: 4.0 });
    let hero_add = heroes.take_split().reliable.expect("hero add");
    let door_add = doors.take_split().reliable.expect("door add");

    let mut client = client_with_schema();
    feed_state(&mut client, &hero_add);
    feed_state(&mut client, &door_add);
    assert_eq!(client.get_i32(7, "hp"), Some(90));
    assert_eq!(client.get_f32(7, "x"), Some(1.5));
    assert_eq!(client.get_str(7, "name"), Some("ana"));
    // A second type reusing the field name `x` stays independent.
    assert_eq!(client.get_f32(9, "x"), Some(4.0));
    assert_eq!(client.get_bool(9, "open"), Some(true));

    heroes.get_mut(7).unwrap().x = 2.5;
    let moved = heroes.take_split().unreliable.expect("movement");
    feed_state(&mut client, &moved);
    assert_eq!(client.get_f32(7, "x"), Some(2.5));

    heroes.remove(7);
    let removed = heroes.take_split().reliable.expect("removal");
    feed_state(&mut client, &removed);
    assert_eq!(client.entity_count(), 1);
}

#[test]
fn descriptor_ids_are_unique_across_state_types() {
    Hero::register();
    Door::register();
    let descriptor = schema_descriptor();
    let ids: Vec<&str> = descriptor
        .split(',')
        .map(|part| part.split(':').next().unwrap())
        .collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(ids.len(), unique.len(), "duplicate field id in {descriptor}");
}

#[derive(Default)]
struct DropProbe;

static DROPPED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static RECONNECTED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[crate::game_room]
impl GameRoom for DropProbe {
    fn on_drop(&mut self, _ctx: &RoomContext, client: crate::Client) {
        client.allow_reconnection(15);
        DROPPED.store(client.id(), std::sync::atomic::Ordering::SeqCst);
    }

    fn on_reconnect(&mut self, _ctx: &RoomContext, client: crate::Client) {
        RECONNECTED.store(client.id(), std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn export_macro_provides_drop_and_reconnect_hooks() {
    on_drop(4);
    on_reconnect(5);
    assert_eq!(DROPPED.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert_eq!(RECONNECTED.load(std::sync::atomic::Ordering::SeqCst), 5);
}

#[test]
fn nested_schema_array_and_map_decode_in_cyg_client() {
    use crate::{ArraySchema, MapSchema, Nested, StateTracker};
    use cyg_client::Collection;

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
    pub struct Stats {
        pub hp: i32,
        pub mana: i32,
    }

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
    pub struct ArenaPlayer {
        pub stats: Nested<Stats>,
        pub scores: ArraySchema<i32>,
    }

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
    pub struct ArenaState {
        pub round: i32,
        pub players: MapSchema<Nested<ArenaPlayer>>,
    }

    let mut initial = ArenaState::default();
    let mut alice = ArenaPlayer::default();
    alice.stats.hp = 100;
    alice.stats.mana = 50;
    alice.scores.push(10);
    alice.scores.push(20);
    let alice_scores_node = alice.scores.node_id();
    let alice_stats_node = alice.stats.node_id();
    let players_map_node = initial.players.node_id();
    initial.round = 1;
    initial.players.insert("alice", Nested::new(alice));

    let mut tracker = StateTracker::new(initial);
    let mut client = client_with_schema();

    // 1. Snapshot
    let snap = tracker.state.snapshot();
    feed_state(&mut client, &snap);
    assert_eq!(client.get_i32(0, "round"), Some(1));
    assert_eq!(client.get_ref(0, "players"), Some(players_map_node));
    assert_eq!(client.get_i32(alice_stats_node, "hp"), Some(100));
    assert_eq!(client.get_i32(alice_stats_node, "mana"), Some(50));
    assert!(matches!(client.collection(alice_scores_node), Some(Collection::Array(a)) if a.len() == 2));
    assert!(matches!(client.collection(players_map_node), Some(Collection::Map(m)) if m.len() == 1));

    // 2. Mutate nested stats, push array element, insert bob
    let p_alice = tracker.state.players.get_mut("alice").unwrap();
    p_alice.stats.hp = 77;
    p_alice.scores.push(99);
    let mut bob = ArenaPlayer::default();
    bob.stats.hp = 120;
    let bob_stats_node = bob.stats.node_id();
    tracker.state.players.insert("bob", Nested::new(bob));

    let patch = tracker.take_split();
    feed_state(&mut client, patch.reliable.as_ref().unwrap());
    assert_eq!(client.get_i32(alice_stats_node, "hp"), Some(77));
    assert!(matches!(client.collection(alice_scores_node), Some(Collection::Array(a)) if a.len() == 3));
    assert!(matches!(client.collection(players_map_node), Some(Collection::Map(m)) if m.len() == 2));
    assert_eq!(client.get_i32(bob_stats_node, "hp"), Some(120));

    // 3. Remove alice
    tracker.state.players.remove("alice");
    let rem_patch = tracker.take_split();
    feed_state(&mut client, rem_patch.reliable.as_ref().unwrap());
    assert!(matches!(client.collection(players_map_node), Some(Collection::Map(m)) if m.len() == 1));
}

#[test]
fn private_field_and_private_map_only_reach_owners() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{AutoSync, Client, Envelope, Private, PrivateMap, decode_envelope};

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
    pub struct CardPlayer {
        pub public_hp: i32,
        pub secret_hand: Private<i32>,
    }

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
    pub struct HandState {
        pub trump_card: i32,
    }

    #[derive(Default, AutoSync)]
    struct PokerRoom {
        #[sync]
        players: MapTracker<CardPlayer>,
        #[sync]
        hands: PrivateMap<HandState>,
    }

    reset_mock_host();
    let ctx = RoomContext;
    let mut room = PokerRoom::default();
    let c1 = Client::new(1);
    let c2 = Client::new(2);

    room.players.insert(
        1,
        CardPlayer {
            public_hp: 100,
            secret_hand: Private::new(c1, 777),
        },
    );
    room.players.insert(
        2,
        CardPlayer {
            public_hp: 90,
            secret_hand: Private::new(c2, 888),
        },
    );
    room.hands.insert(c1, HandState { trump_card: 11 });
    room.hands.insert(c2, HandState { trump_card: 22 });

    room.sync_all(&ctx);

    let (p1_vals, p2_vals, pub_vals) = with_mock_host(|h| {
        let mut s1 = client_with_schema();
        let mut s2 = client_with_schema();
        let mut spub = client_with_schema();

        for (pid, _rel, frame) in &h.sent_to {
            if let Some(Envelope::State(payload)) = decode_envelope(frame) {
                if *pid == 1 {
                    feed_state(&mut s1, payload);
                } else if *pid == 2 {
                    feed_state(&mut s2, payload);
                }
            }
        }
        for (_rel, frame) in &h.synced_states {
            feed_state(&mut spub, frame);
        }
        (
            (
                s1.get_i32(1, "secret_hand"),
                s1.get_i32(2, "secret_hand"),
                s1.get_i32(1, "trump_card"),
                s1.get_i32(2, "trump_card"),
            ),
            (
                s2.get_i32(1, "secret_hand"),
                s2.get_i32(2, "secret_hand"),
                s2.get_i32(1, "trump_card"),
                s2.get_i32(2, "trump_card"),
            ),
            (
                spub.get_i32(1, "public_hp"),
                spub.get_i32(1, "secret_hand"),
                spub.get_i32(2, "public_hp"),
                spub.get_i32(2, "secret_hand"),
                spub.get_i32(1, "trump_card"),
            ),
        )
    });

    assert_eq!(p1_vals, (Some(777), None, Some(11), None));
    assert_eq!(p2_vals, (None, Some(888), None, Some(22)));
    assert_eq!(pub_vals, (Some(100), None, Some(90), None, None));

    // DerefMut update on Private<i32> sends O(1) only to c1
    reset_mock_host();
    *room.players.get_mut(1).unwrap().secret_hand = 999;
    room.sync_all(&ctx);
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        assert_eq!(h.sent_to[0].0, 1);
        assert!(h.synced_states.is_empty());
    });

    // Late joiner snapshot_all(ctx, c1) gives c1 its own Private + PrivateMap + public fields only
    reset_mock_host();
    room.snapshot_all(&ctx, c1);
    let snap_c1 = with_mock_host(|h| {
        let mut s1 = client_with_schema();
        for (pid, _rel, frame) in &h.sent_to {
            assert_eq!(*pid, 1);
            if let Some(Envelope::State(payload)) = decode_envelope(frame) {
                feed_state(&mut s1, payload);
            }
        }
        (
            s1.get_i32(1, "public_hp"),
            s1.get_i32(1, "secret_hand"),
            s1.get_i32(2, "public_hp"),
            s1.get_i32(2, "secret_hand"),
            s1.get_i32(1, "trump_card"),
            s1.get_i32(2, "trump_card"),
        )
    });
    assert_eq!(snap_c1, (Some(100), Some(999), Some(90), None, Some(11), None));
}

#[test]
fn state_view_and_sync_view_tags_control_multi_client_visibility() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{AutoSync, Client, Envelope, StateView, decode_envelope};

    #[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
    pub struct TeamPlayer {
        pub hp: i32,
        #[sync(view)]
        pub ward_x: i32,
        #[sync(view = 1)]
        pub admin_pin: i32,
    }

    #[derive(Default, AutoSync)]
    struct TeamRoom {
        #[sync]
        players: MapTracker<TeamPlayer>,
        #[view]
        views: StateView,
    }

    reset_mock_host();
    let ctx = RoomContext;
    let mut room = TeamRoom::default();
    let teammate = Client::new(1);
    let admin = Client::new(2);
    let _enemy = Client::new(3);

    room.players.insert(
        7,
        TeamPlayer {
            hp: 100,
            ward_x: 42,
            admin_pin: 999,
        },
    );

    // Teammate gets default view (tag 0), admin gets tag 0 + tag 1, enemy gets nothing.
    room.views.allow(teammate, 7);
    room.views.allow(admin, 7);
    room.views.allow_tag(admin, 7, 1);

    room.sync_all(&ctx);

    let (t_vals, a_vals, e_vals) = with_mock_host(|h| {
        let mut st = client_with_schema();
        let mut sa = client_with_schema();
        let mut se = client_with_schema();
        for (pid, _rel, frame) in &h.sent_to {
            if let Some(Envelope::State(payload)) = decode_envelope(frame) {
                match *pid {
                    1 => feed_state(&mut st, payload),
                    2 => feed_state(&mut sa, payload),
                    3 => feed_state(&mut se, payload),
                    _ => {}
                }
            }
        }
        for (_rel, frame) in &h.synced_states {
            feed_state(&mut st, frame);
            feed_state(&mut sa, frame);
            feed_state(&mut se, frame);
        }
        (
            (st.get_i32(7, "hp"), st.get_i32(7, "ward_x"), st.get_i32(7, "admin_pin")),
            (sa.get_i32(7, "hp"), sa.get_i32(7, "ward_x"), sa.get_i32(7, "admin_pin")),
            (se.get_i32(7, "hp"), se.get_i32(7, "ward_x"), se.get_i32(7, "admin_pin")),
        )
    });

    assert_eq!(t_vals, (Some(100), Some(42), None));
    assert_eq!(a_vals, (Some(100), Some(42), Some(999)));
    assert_eq!(e_vals, (Some(100), None, None));

    // Revoke teammate's view and verify subsequent ward_x updates only reach admin.
    room.views.revoke(teammate, 7);
    assert!(!room.views.has(teammate, 7));
    reset_mock_host();
    room.players.get_mut(7).unwrap().ward_x = 55;
    room.sync_all(&ctx);
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        assert_eq!(h.sent_to[0].0, 2);
    });
}

#[test]
fn cyg_message_and_cyg_input_derives_roundtrip_and_gen_ts() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{CygInput, CygMessage, message_descriptor};

    #[derive(CygMessage)]
    enum GameEvent {
        RoundOver { winner: i32 },
        Paused,
    }

    #[derive(Debug, PartialEq, CygInput)]
    enum Input {
        Move { dx: f32, dy: f32 },
        Jump,
        Shoot { target: i32 },
    }

    assert!(Hero::ts_definition().contains("export interface Hero"));
    assert!(Hero::ts_definition().contains("hp: number;"));

    #[derive(Clone, Default, PartialEq, crate::StateSync)]
    struct PlayerViewState {
        hp: i32,
        name: String,
    }

    #[derive(Clone, Default, PartialEq, crate::StateSync)]
    struct ArenaState {
        players: crate::collections::MapSchema<crate::collections::Nested<PlayerViewState>>,
        log: crate::collections::ArraySchema<String>,
        round: i32,
        secret: crate::Private<i32>,
    }

    let arena_ts = ArenaState::ts_definition();
    assert!(arena_ts.contains("export interface ArenaState"), "got: {arena_ts}");
    assert!(arena_ts.contains("players: MapView<PlayerViewState>;"), "got: {arena_ts}");
    assert!(arena_ts.contains("log: ArrayView<string>;"), "got: {arena_ts}");
    assert!(arena_ts.contains("round: number;"), "got: {arena_ts}");
    assert!(arena_ts.contains("secret: number;"), "got: {arena_ts}");
    assert!(GameEvent::ts_definition().contains("export type GameEvent ="));
    assert!(GameEvent::ts_definition().contains("{ type: \"RoundOver\"; winner: number }"));
    let bin = GameEvent::RoundOver { winner: 42 }.encode_bin();
    assert_eq!(bin, vec![0u8, 42, 0, 0, 0]);
    assert!(matches!(GameEvent::decode_bin(&bin), Some(GameEvent::RoundOver { winner: 42 })));
    assert!(matches!(GameEvent::decode_bin(&[1u8]), Some(GameEvent::Paused)));
    assert!(GameEvent::decode_bin(&[99u8]).is_none());
    assert_eq!(
        GameEvent::schema_json(),
        r#"[["RoundOver",[["winner","i32"]]],["Paused",[]]]"#
    );
    assert!(Input::ts_definition().contains("export type Input ="));
    assert!(Input::ts_definition().contains("{ type: \"Shoot\"; target: number }"));
    assert_eq!(
        Input::schema_json(),
        r#"[["Move",[["dx","f32"],["dy","f32"]]],["Jump",[]],["Shoot",[["target","i32"]]]]"#
    );
    let dts_path = std::env::temp_dir().join("cyg_test_game.d.ts");
    crate::write_dts(
        &dts_path,
        &[Hero::ts_definition(), GameEvent::ts_definition(), Input::ts_definition()],
    )
    .unwrap();
    let dts = std::fs::read_to_string(&dts_path).unwrap();
    assert!(dts.contains("export interface Hero"));
    assert!(dts.contains("export type GameEvent"));
    assert!(dts.contains("export type Input"));
    let _ = std::fs::remove_file(&dts_path);

    let view_ts = Hero::ts_view_class();
    assert!(view_ts.contains("export class HeroView"));
    assert!(view_ts.contains("get hp(): number { return this.raw.hp ?? 0; }"), "got: {view_ts}");
    assert!(!view_ts.contains("getI32"), "EntityView has no getI32 method: {view_ts}");
    assert!(view_ts.contains("listen<K extends keyof Hero & string>"));
    assert!(view_ts.contains("): () => void"));
    let views_path = std::env::temp_dir().join("cyg_test_views.ts");
    crate::write_state_views_ts(&views_path, &[Hero::ts_definition(), Hero::ts_view_class()]).unwrap();
    let views_file = std::fs::read_to_string(&views_path).unwrap();
    assert!(views_file.contains("export interface CygEntityViewLike"));
    assert!(views_file.contains("export class HeroView"));
    assert!(!views_file.contains("getI32"));
    // Hero has no collection fields, so no import is needed.
    assert!(!views_file.contains("import type"));

    let coll_path = std::env::temp_dir().join("cyg_test_coll.d.ts");
    crate::write_dts(&coll_path, &[arena_ts]).unwrap();
    let coll = std::fs::read_to_string(&coll_path).unwrap();
    assert!(coll.contains("import type { MapView, ArrayView } from \"./cyg.js\";"), "got: {coll}");
    let _ = std::fs::remove_file(&coll_path);
    let _ = std::fs::remove_file(&views_path);

    reset_mock_host();
    let ctx = RoomContext;
    ctx.emit(&GameEvent::RoundOver { winner: 1 });
    ctx.net().send_event(crate::Client::new(7), &GameEvent::Paused);

    assert!(message_descriptor().contains("RoundOver:"));
    assert!(message_descriptor().contains("Paused:"));

    with_mock_host(|h| {
        assert_eq!(h.emitted_msgs.len(), 1);
        assert_eq!(h.emitted_msgs[0].0, "RoundOver");
        assert_eq!(h.emitted_msgs[0].1, br#"{"winner":1}"#);
        assert_eq!(h.sent_msgs.len(), 1);
        assert_eq!(h.sent_msgs[0].0, 7);
        assert_eq!(h.sent_msgs[0].1, "Paused");
        assert_eq!(h.sent_msgs[0].2, b"{}");
    });

    let encoded = Input::Move { dx: 1.5, dy: -2.0 }.encode_input();
    assert_eq!(Input::decode_input(&encoded), Some(Input::Move { dx: 1.5, dy: -2.0 }));
    assert_eq!(Input::decode_input(&Input::Jump.encode_input()), Some(Input::Jump));
    assert_eq!(
        Input::decode_input(&Input::Shoot { target: 42 }.encode_input()),
        Some(Input::Shoot { target: 42 })
    );
    // NaN float in wire packet is sanitized to 0.0
    let mut nan_pkt = vec![0u8];
    nan_pkt.extend_from_slice(&f32::NAN.to_le_bytes());
    nan_pkt.extend_from_slice(&1.0f32.to_le_bytes());
    assert_eq!(Input::decode_input(&nan_pkt), Some(Input::Move { dx: 0.0, dy: 1.0 }));
}

#[test]
fn cyg_message_bin_handles_shadowing_names_and_utf8_edges() {
    use crate::{CygMessage, Vec2};

    #[derive(CygMessage, Debug, PartialEq)]
    enum Shadow {
        A { x: Vec2, y: Vec2, len: String, out: i32, cur: u8, tag: i64 },
        B { s: String },
    }

    let m = Shadow::A {
        x: Vec2::new(1.0, 2.0),
        y: Vec2::new(3.0, 4.0),
        len: "héy".into(),
        out: -7,
        cur: 9,
        tag: -1,
    };
    let bin = m.encode_bin();
    assert_eq!(Shadow::decode_bin(&bin), Some(m));
    // every strict prefix is rejected, never panics
    for n in 0..bin.len() {
        assert!(Shadow::decode_bin(&bin[..n]).is_none(), "prefix {n}");
    }
    // oversize multi-byte string truncates on a char boundary and still decodes
    let long = "é".repeat(200);
    let bin = Shadow::B { s: long }.encode_bin();
    assert_eq!(bin[1], 254);
    assert_eq!(Shadow::decode_bin(&bin), Some(Shadow::B { s: "é".repeat(127) }));
    // invalid UTF-8 is rejected
    assert!(Shadow::decode_bin(&[1, 1, 0xff]).is_none());
}

#[test]
fn non_auto_sync_game_room_compiles_and_runs_unchanged() {
    // DropProbe has #[crate::game_room] without #[derive(AutoSync)]: the
    // autoref fallback must be a pure no-op (nothing sent to the host).
    crate::abi::reset_mock_host();
    on_join(1);
    on_tick(1, 0.016);
    on_reconnect(1);
    crate::abi::with_mock_host(|h| {
        assert!(h.sent_to.is_empty());
        assert!(h.broadcasts.is_empty());
        assert!(h.synced_states.is_empty());
    });
}

#[test]
fn auto_sync_room_trait_preserves_state_view_filtering() {
    use crate::abi::{reset_mock_host, with_mock_host};
    use crate::{AutoSync, AutoSyncRoom, Client, MapTracker, RoomContext, StateSync, StateView};

    #[derive(Debug, Clone, PartialEq, Default, StateSync)]
    struct ViewHero {
        pub hp: i32,
        #[sync(view)]
        pub hand: i32,
    }

    #[derive(Default, AutoSync)]
    struct RoomWithView {
        #[sync]
        heroes: MapTracker<ViewHero>,
        #[view]
        view: StateView,
    }

    let mut room = RoomWithView::default();
    room.heroes.insert(1, ViewHero { hp: 100, hand: 42 });
    room.view.allow(Client::new(1), 1);

    reset_mock_host();
    room.__cyg_auto_snapshot(&RoomContext, Client::new(1));
    room.__cyg_auto_snapshot(&RoomContext, Client::new(2));
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 2);
        let Some(crate::Envelope::State(p1)) = crate::decode_envelope(&h.sent_to[0].2) else {
            panic!("expected state envelope for client 1");
        };
        let mut c1 = client_with_schema();
        feed_state(&mut c1, p1);
        assert_eq!(c1.get_i32(1, "hp"), Some(100));
        assert_eq!(c1.get_i32(1, "hand"), Some(42));

        let Some(crate::Envelope::State(p2)) = crate::decode_envelope(&h.sent_to[1].2) else {
            panic!("expected state envelope for client 2");
        };
        let mut c2 = client_with_schema();
        feed_state(&mut c2, p2);
        assert_eq!(c2.get_i32(1, "hp"), Some(100));
        assert_eq!(c2.get_i32(1, "hand"), None);
    });

    room.heroes.get_mut(1).unwrap().hand = 77;
    reset_mock_host();
    room.__cyg_auto_sync(&RoomContext);
    with_mock_host(|h| {
        assert!(h.broadcasts.is_empty(), "view-only change should not broadcast");
        assert_eq!(h.sent_to.len(), 1);
        assert_eq!(h.sent_to[0].0, 1);
    });
}

/// Struct-level `default = "unreliable"`: only `#[sync(reliable)]` fields ride the reliable channel.
#[derive(Debug, Clone, PartialEq, Default, crate::Serialize, crate::Deserialize, StateSync)]
#[sync(default = "unreliable")]
pub struct Drifter {
    pub x: f32,
    pub z: f32,
    #[sync(reliable)]
    pub kind: u8,
}

#[test]
fn struct_level_default_unreliable_splits_channels() {
    let mut t = MapTracker::<Drifter>::new();
    t.insert(1, Drifter { x: 1.0, z: 2.0, kind: 3 });
    let _ = t.take_split();
    t.get_mut(1).unwrap().x = 5.0;
    let s = t.take_split();
    assert!(s.reliable.is_none(), "x moved on the unreliable channel only");
    assert!(s.unreliable.is_some());
    t.get_mut(1).unwrap().kind = 4;
    let s = t.take_split();
    assert!(s.reliable.is_some(), "explicit #[sync(reliable)] stays reliable");
}
