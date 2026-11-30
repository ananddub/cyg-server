use std::collections::{BTreeMap, BTreeSet};

use cyg_client::core::{ClientState, TAG_SCHEMA, TAG_STATE};
use crate as engine_sdk;
use crate::abi::{reset_mock_host, with_mock_host};
use crate::state::OP_REMOVE;
use crate::{
    AutoSync, Client, Envelope, MapTracker, Private, RoomContext, StateSync, StateView,
    decode_envelope,
};
use proptest::prelude::*;

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
struct SecretPlayer {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    #[sync(view)]
    pub hand: i32,
    #[sync(view = 1)]
    pub role: i32,
    pub priv_note: Private<i32>,
}

fn client_with_secret_schema() -> ClientState {
    SecretPlayer::register();
    let desc = crate::state::schema_descriptor();
    let mut pkt = Vec::with_capacity(1 + desc.len());
    pkt.push(TAG_SCHEMA);
    pkt.extend_from_slice(desc.as_bytes());
    let mut c = ClientState::new();
    c.feed_packet(&pkt);
    c
}

fn feed_state_bytes(c: &mut ClientState, payload: &[u8]) {
    let mut pkt = Vec::with_capacity(1 + payload.len());
    pkt.push(TAG_STATE);
    pkt.extend_from_slice(payload);
    c.feed_packet(&pkt);
}

fn apply_mock_host_to(clients: &mut BTreeMap<i32, ClientState>) {
    with_mock_host(|h| {
        assert!(
            h.broadcasts.is_empty(),
            "secret entity map must never broadcast"
        );
        assert!(
            h.synced_states.is_empty(),
            "secret entity map must never call net.sync / net.sync_reliable"
        );
        for (pid, _rel, frame) in &h.sent_to {
            if let Some(c) = clients.get_mut(pid)
                && let Some(Envelope::State(payload)) = decode_envelope(frame)
            {
                feed_state_bytes(c, payload);
            }
        }
    });
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn state_view_api_visibility_and_grant_cleanup() {
    let mut view = StateView::new();
    let c1 = Client::new(1);
    let c2 = Client::new(2);

    assert!(!view.is_visible(c1, 10));
    assert!(view.show(c1, 10));
    assert!(!view.show(c1, 10));
    assert!(view.is_visible(c1, 10));
    assert!(!view.is_visible(c2, 10));

    // allow() does NOT imply show()
    view.allow(c2, 10);
    assert!(view.has(c2, 10));
    assert!(!view.is_visible(c2, 10));

    // hide() clears tag grants
    view.allow_tag(c1, 10, 1);
    assert!(view.has(c1, 10));
    assert!(view.has_tag(c1, 10, 1));
    assert!(view.hide(c1, 10));
    assert!(!view.is_visible(c1, 10));
    assert!(!view.has(c1, 10));
    assert!(!view.has_tag(c1, 10, 1));

    // show_many / set_visible replaces set and clears grants on exited entities
    view.show(c1, 20);
    view.allow(c1, 20);
    view.show(c1, 30);
    view.allow(c1, 30);
    view.set_visible(c1, &[20, 40]);
    assert!(view.is_visible(c1, 20));
    assert!(view.has(c1, 20));
    assert!(!view.is_visible(c1, 30));
    assert!(!view.has(c1, 30));
    assert!(view.is_visible(c1, 40));

    // revoke_entity alias
    assert!(view.revoke_entity(c1, 40));
    assert!(!view.is_visible(c1, 40));

    // remove_client clears everything
    view.remove_client(c1);
    assert!(!view.is_visible(c1, 20));
    assert!(!view.has(c1, 20));
}

#[test]
#[should_panic(expected = "StateView tag must be < 64")]
fn state_view_tag_64_panics() {
    let mut view = StateView::new();
    view.allow_tag(Client::new(1), 1, 64);
}

#[test]
fn default_deny_hide_reshow_and_byte_scan_leak_check() {
    let ctx = RoomContext;
    let net = ctx.net();
    let c1 = Client::new(1);
    let c2 = Client::new(2);

    let mut map = MapTracker::<SecretPlayer>::new();
    assert!(map.is_secret());
    assert!(SecretPlayer::ENTITY_SECRET);

    let mut view = StateView::new();
    let secret_eid = 0x1234_5678i32;
    let secret_x = 987.6543f32;
    let secret_y = -321.125f32;

    map.insert(
        secret_eid,
        SecretPlayer {
            hp: 100,
            x: secret_x,
            y: secret_y,
            hand: 42,
            role: 7,
            priv_note: Private::new(c1, 999),
        },
    );

    // 1. Default-deny: no show -> 0 bytes to everyone, snapshot_for_client is empty
    reset_mock_host();
    assert!(!map.flush_with_view(&net, &mut view));
    with_mock_host(|h| {
        assert!(h.broadcasts.is_empty());
        assert!(h.synced_states.is_empty());
        assert!(h.sent_to.is_empty());
    });
    assert!(map.snapshot_for_client(&view, 1).is_empty());
    assert!(map.snapshot_for_client(&view, 2).is_empty());

    reset_mock_host();
    map.send_snapshot_with_view(&net, 1, &view);
    map.send_snapshot_with_view(&net, 2, &view);
    with_mock_host(|h| assert!(h.sent_to.is_empty()));

    // 2. Show to c1 + allow hand, c2 remains hidden
    view.show(c1, secret_eid);
    view.allow(c1, secret_eid);
    view.allow(c2, secret_eid); // allow without show must NOT reveal entity to c2

    let mut clients = BTreeMap::new();
    clients.insert(1, client_with_secret_schema());
    clients.insert(2, client_with_secret_schema());

    reset_mock_host();
    assert!(map.flush_with_view(&net, &mut view));
    apply_mock_host_to(&mut clients);
    with_mock_host(|h| {
        for (pid, _, frame) in &h.sent_to {
            if *pid == 2 {
                assert!(!contains_subslice(frame, &secret_eid.to_le_bytes()));
                assert!(!contains_subslice(frame, &secret_x.to_le_bytes()));
                assert!(!contains_subslice(frame, &secret_y.to_le_bytes()));
            }
        }
    });
    assert_eq!(clients[&1].get_i32(secret_eid, "hp"), Some(100));
    assert_eq!(clients[&1].get_f32(secret_eid, "x"), Some(secret_x));
    assert_eq!(clients[&1].get_i32(secret_eid, "hand"), Some(42));
    assert_eq!(clients[&1].get_i32(secret_eid, "role"), None);
    assert_eq!(clients[&1].get_i32(secret_eid, "priv_note"), Some(999));
    assert!(clients[&2].entity_ids().is_empty());

    // 3. Hide from c1 -> c1 gets OP_REMOVE, c2 gets 0 bytes
    view.hide(c1, secret_eid);
    reset_mock_host();
    assert!(map.flush_with_view(&net, &mut view));
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        assert_eq!(h.sent_to[0].0, 1);
        assert!(h.sent_to[0].1); // reliable
        let Some(Envelope::State(payload)) = decode_envelope(&h.sent_to[0].2) else {
            panic!("expected state envelope");
        };
        let mut expected = vec![OP_REMOVE];
        expected.extend_from_slice(&secret_eid.to_le_bytes());
        assert_eq!(payload, expected.as_slice());
    });
    apply_mock_host_to(&mut clients);
    assert!(clients[&1].entity_ids().is_empty());
    assert_eq!(clients[&1].get_i32(secret_eid, "hand"), None);

    // 4. Mutate while hidden from c1, shown to c2 -> c1 gets 0 bytes, c2 gets current values
    view.show(c2, secret_eid);
    {
        let p = map.get_mut(secret_eid).unwrap();
        p.hp = 55;
        p.x = 12.5;
        p.hand = 88;
    }
    reset_mock_host();
    assert!(map.flush_with_view(&net, &mut view));
    with_mock_host(|h| {
        assert!(h.sent_to.iter().all(|(pid, _, _)| *pid != 1));
    });
    apply_mock_host_to(&mut clients);
    assert_eq!(clients[&2].get_i32(secret_eid, "hp"), Some(55));
    assert_eq!(clients[&2].get_f32(secret_eid, "x"), Some(12.5));
    assert_eq!(clients[&2].get_i32(secret_eid, "hand"), Some(88));
}

#[test]
fn same_tick_hide_show_and_show_hide_and_tracker_remove() {
    let ctx = RoomContext;
    let net = ctx.net();
    let c1 = Client::new(1);
    let _c2 = Client::new(2);

    let mut map = MapTracker::<SecretPlayer>::new();
    let mut view = StateView::new();
    map.insert(
        7,
        SecretPlayer {
            hp: 10,
            ..Default::default()
        },
    );

    // show then hide before first flush (never sent) -> 0 bytes
    view.show(c1, 7);
    view.hide(c1, 7);
    reset_mock_host();
    assert!(!map.flush_with_view(&net, &mut view));
    with_mock_host(|h| assert!(h.sent_to.is_empty()));

    // Show to c1 and flush so c1 holds entity 7
    view.show(c1, 7);
    view.allow(c1, 7);
    map.get_mut(7).unwrap().hand = 33;
    reset_mock_host();
    assert!(map.flush_with_view(&net, &mut view));

    // Same-tick hide then show -> Exit (OP_REMOVE) followed by Enter (fresh snapshot), tag grant cleared
    view.hide(c1, 7);
    view.show(c1, 7);
    map.get_mut(7).unwrap().hp = 77;
    reset_mock_host();
    assert!(map.flush_with_view(&net, &mut view));
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        let Some(Envelope::State(payload)) = decode_envelope(&h.sent_to[0].2) else {
            panic!("expected state envelope");
        };
        assert_eq!(payload[0], OP_REMOVE);
        assert_eq!(&payload[1..5], &7i32.to_le_bytes());
        assert!(payload.len() > 5, "Enter snapshot must follow Exit");
    });

    // Entity removed from MapTracker: OP_REMOVE only to c1 (in sent), 0 bytes to hidden c2
    map.remove(7);
    reset_mock_host();
    assert!(map.flush_with_view(&net, &mut view));
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        assert_eq!(h.sent_to[0].0, 1);
        let Some(Envelope::State(payload)) = decode_envelope(&h.sent_to[0].2) else {
            panic!("expected state envelope");
        };
        let mut expected = vec![OP_REMOVE];
        expected.extend_from_slice(&7i32.to_le_bytes());
        assert_eq!(payload, expected.as_slice());
        assert!(h.sent_to.iter().all(|(pid, _, _)| *pid != 2));
    });
}

#[test]
fn shared_view_force_exit_not_drained_by_other_tracker() {
    let ctx = RoomContext;
    let net = ctx.net();
    let c1 = Client::new(1);
    let mut a = MapTracker::<SecretPlayer>::new();
    let mut b = MapTracker::<SecretPlayer>::new();
    let mut view = StateView::new();
    a.insert(1, SecretPlayer::default());
    b.insert(2, SecretPlayer::default());
    view.show(c1, 1);
    view.show(c1, 2);
    reset_mock_host();
    a.flush_with_view(&net, &mut view);
    b.flush_with_view(&net, &mut view);

    // Same-tick hide+show of entity 2 (owned by `b`); `a` flushes first and must not eat the exit.
    view.hide(c1, 2);
    view.show(c1, 2);
    b.get_mut(2).unwrap().hp = 5;
    reset_mock_host();
    a.flush_with_view(&net, &mut view);
    b.flush_with_view(&net, &mut view);
    with_mock_host(|h| {
        let mut saw_remove = false;
        for (_, _, env) in &h.sent_to {
            if let Some(Envelope::State(p)) = decode_envelope(env)
                && p.first() == Some(&OP_REMOVE)
                && p[1..5] == 2i32.to_le_bytes()
            {
                saw_remove = true;
            }
        }
        assert!(saw_remove, "OP_REMOVE for entity 2 must survive a sibling tracker's flush");
    });
}

#[test]
fn reconnect_snapshot_never_leaks_hidden_entities() {
    #[derive(Default, AutoSync)]
    struct SecretRoom {
        #[sync]
        players: MapTracker<SecretPlayer>,
        #[view]
        view: StateView,
    }

    let mut room = SecretRoom::default();
    let c1 = Client::new(1);
    let c2 = Client::new(2);
    room.players.insert(
        101,
        SecretPlayer {
            hp: 200,
            x: 44.5,
            y: -99.25,
            hand: 11,
            role: 2,
            priv_note: Private::new(c1, 55),
        },
    );
    room.players.insert(
        102,
        SecretPlayer {
            hp: 300,
            x: 777.0,
            y: 888.0,
            hand: 22,
            role: 3,
            priv_note: Private::new(c2, 66),
        },
    );
    room.view.show(c1, 101);
    room.sync_all(&RoomContext);

    // c1 reconnects: snapshot_all sends 101 only, never 102
    reset_mock_host();
    room.snapshot_all(&RoomContext, c1);
    with_mock_host(|h| {
        assert_eq!(h.sent_to.len(), 1);
        let frame = &h.sent_to[0].2;
        assert!(!contains_subslice(frame, &102i32.to_le_bytes()));
        assert!(!contains_subslice(frame, &777.0f32.to_le_bytes()));
        let Some(Envelope::State(payload)) = decode_envelope(frame) else {
            panic!("expected state envelope");
        };
        let mut client = client_with_secret_schema();
        feed_state_bytes(&mut client, payload);
        assert_eq!(client.entity_ids().as_slice(), &[101]);
        assert_eq!(client.get_i32(101, "hp"), Some(200));
        assert_eq!(client.get_i32(101, "priv_note"), Some(55));
    });

    // c2 reconnects while nothing is shown to c2: 0 bytes sent
    reset_mock_host();
    room.snapshot_all(&RoomContext, c2);
    with_mock_host(|h| assert!(h.sent_to.is_empty()));
}

#[derive(Debug, Clone)]
enum Op {
    Show(i32, i32),
    Hide(i32, i32),
    Mutate(i32, i32, f32),
    Insert(i32, i32),
    Remove(i32),
    Flush,
    Reconnect(i32),
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        (1..=3i32, 1..=5i32).prop_map(|(p, e)| Op::Show(p, e)),
        (1..=3i32, 1..=5i32).prop_map(|(p, e)| Op::Hide(p, e)),
        (1..=5i32, -1000..=1000i32, -500.0f32..500.0f32)
            .prop_map(|(e, hp, x)| Op::Mutate(e, hp, x)),
        (1..=5i32, 1..=500i32).prop_map(|(e, hp)| Op::Insert(e, hp)),
        (1..=5i32).prop_map(Op::Remove),
        Just(Op::Flush),
        (1..=3i32).prop_map(Op::Reconnect),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn proptest_secret_entity_oracle_never_leaks_and_matches_authorized_truth(
        ops in prop::collection::vec(op_strategy(), 1..80)
    ) {
        let ctx = RoomContext;
        let net = ctx.net();
        let mut map = MapTracker::<SecretPlayer>::new();
        let mut view = StateView::new();
        let mut mirrors = BTreeMap::from([
            (1, client_with_secret_schema()),
            (2, client_with_secret_schema()),
            (3, client_with_secret_schema()),
        ]);

        // Track entities that were never shown to each client since last flush/reconnect.
        let mut ever_shown: BTreeMap<i32, BTreeSet<i32>> = BTreeMap::new();

        for op in ops {
            match op {
                Op::Show(p, e) => {
                    view.show(Client::new(p), e);
                    ever_shown.entry(p).or_default().insert(e);
                }
                Op::Hide(p, e) => {
                    view.hide(Client::new(p), e);
                }
                Op::Mutate(e, hp, x) => {
                    if let Some(ent) = map.get_mut(e) {
                        ent.hp = hp;
                        ent.x = x;
                    }
                }
                Op::Insert(e, hp) => {
                    map.insert(e, SecretPlayer { hp, ..Default::default() });
                }
                Op::Remove(e) => {
                    map.remove(e);
                }
                Op::Flush => {
                    reset_mock_host();
                    map.flush_with_view(&net, &mut view);
                    apply_mock_host_to(&mut mirrors);

                    for (&pid, mirror) in &mirrors {
                        let actual_ids: BTreeSet<i32> = mirror.entity_ids().iter().copied().collect();
                        let expected_ids: BTreeSet<i32> = (1..=5i32)
                            .filter(|&e| map.get(e).is_some() && view.is_visible(Client::new(pid), e))
                            .collect();
                        prop_assert_eq!(&actual_ids, &expected_ids);
                        for &e in &actual_ids {
                            let server = map.get(e).unwrap();
                            prop_assert_eq!(mirror.get_i32(e, "hp"), Some(server.hp));
                            prop_assert_eq!(mirror.get_f32(e, "x"), Some(server.x));
                        }
                        if let Some(shown) = ever_shown.get(&pid) {
                            for &e in &actual_ids {
                                prop_assert!(shown.contains(&e));
                            }
                        } else {
                            prop_assert!(actual_ids.is_empty());
                        }
                    }
                }
                Op::Reconnect(p) => {
                    let mut fresh = client_with_secret_schema();
                    reset_mock_host();
                    map.send_snapshot_with_view(&net, p, &view);
                    with_mock_host(|h| {
                        assert!(h.broadcasts.is_empty());
                        for (pid, _, frame) in &h.sent_to {
                            if *pid == p
                                && let Some(Envelope::State(payload)) = decode_envelope(frame)
                            {
                                feed_state_bytes(&mut fresh, payload);
                            }
                        }
                    });
                    mirrors.insert(p, fresh);
                    let actual_ids: BTreeSet<i32> = mirrors[&p].entity_ids().iter().copied().collect();
                    let expected_ids: BTreeSet<i32> = (1..=5i32)
                        .filter(|&e| map.get(e).is_some() && view.is_visible(Client::new(p), e))
                        .collect();
                    prop_assert_eq!(actual_ids, expected_ids);
                }
            }
        }
    }
}

#[test]
fn state_view_accepts_client_or_i32_as_entity_id() {
    let viewer = Client::new(1);
    let target = Client::new(2);
    let mut view = StateView::new();
    assert!(view.show(viewer, target));
    assert!(view.is_visible(viewer, 2));
    assert!(view.is_visible(viewer, &target));
    view.allow_tag(viewer, target, 3);
    assert!(view.has_tag(viewer, 2, 3));
    assert!(view.has(viewer, &target));
    view.revoke_tag(viewer, &target, 3);
    assert!(!view.has(viewer, target));
    assert!(view.hide(viewer, 2));
    assert!(!view.is_visible(viewer, target));
    assert!(view.show(viewer, 5));
    assert!(view.revoke_entity(viewer, 5));
}
