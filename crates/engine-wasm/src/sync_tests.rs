//! State encoding and per-player views, decoded by the real client core.

use cyg_client::{ClientState, Collection, EntityValue};

use crate::sync::{EntityVal, SyncState};

const ALICE: i32 = 1;
const BOB: i32 = 2;
/// Ids: root 1, players map 2, player 3, hand 4, card 5.
const SCHEMA: &str = "0:5:players,1:5:hand,2:1:value,3:4:name,4:4:secret";

fn client() -> ClientState {
    let mut client = ClientState::new();
    let mut schema = vec![0x04];
    schema.extend_from_slice(SCHEMA.as_bytes());
    client.feed_packet(&schema);
    client
}

/// Apply one flush to both players' clients.
fn deliver(state: &mut SyncState, alice: &mut ClientState, bob: &mut ClientState) {
    for frame in state.flush() {
        if frame.player.is_none_or(|p| p == ALICE) {
            alice.feed_packet(&frame.data);
        }
        if frame.player.is_none_or(|p| p == BOB) {
            bob.feed_packet(&frame.data);
        }
    }
}

/// A state with one player (Alice) holding a private hand of one card.
fn table() -> SyncState {
    let mut state = SyncState::default();
    state.set_root(1);
    state.set_field(1, 0, true, false, EntityVal::Ref(2));
    state.declare_map(2);
    state.map_set(2, "1".into(), EntityVal::Ref(3));
    state.set_field(3, 3, true, false, EntityVal::Str("alice".into()));
    state.set_field(3, 4, true, true, EntityVal::Str("s3cret".into()));
    // The card is filled in before it is attached to the private hand.
    state.set_field(5, 2, true, false, EntityVal::I32(42));
    state.set_field(3, 1, true, true, EntityVal::Ref(4));
    state.array_set(4, 0, EntityVal::Ref(5));
    state.view_add(ALICE, 3);
    state
}

#[test]
fn private_subtrees_reach_only_viewers() {
    let mut state = table();
    let (mut alice, mut bob) = (client(), client());
    deliver(&mut state, &mut alice, &mut bob);

    for c in [&alice, &bob] {
        assert_eq!(c.root(), Some(1));
        assert_eq!(c.get_ref(1, "players"), Some(2));
        assert_eq!(c.get_str(3, "name"), Some("alice"));
    }
    assert_eq!(alice.get_str(3, "secret"), Some("s3cret"));
    assert_eq!(alice.get_i32(5, "value"), Some(42));
    assert!(matches!(alice.collection(4), Some(Collection::Array(a)) if a == &[Some(EntityValue::Ref(5))]));

    assert_eq!(bob.get_str(3, "secret"), None);
    assert_eq!(bob.get_i32(5, "value"), None, "nested card leaked");
    assert!(bob.collection(4).is_none(), "private array leaked");

    // A join snapshot respects the same rule.
    let mut late = client();
    for frame in state.snapshot(BOB) {
        late.feed_packet(&frame);
    }
    assert_eq!(late.get_str(3, "name"), Some("alice"));
    assert_eq!(late.get_i32(5, "value"), None);
    assert!(late.collection(4).is_none());
}

#[test]
fn adding_and_removing_a_view_reveals_and_hides() {
    let mut state = table();
    let (mut alice, mut bob) = (client(), client());
    deliver(&mut state, &mut alice, &mut bob);

    state.view_add(BOB, 3);
    deliver(&mut state, &mut alice, &mut bob);
    assert_eq!(bob.get_i32(5, "value"), Some(42));
    assert_eq!(bob.get_str(3, "secret"), Some("s3cret"));

    state.view_remove(BOB, 3);
    deliver(&mut state, &mut alice, &mut bob);
    assert_eq!(bob.get_str(3, "secret"), None);
    assert_eq!(bob.get_i32(5, "value"), None);
    assert!(bob.collection(4).is_none());
    assert_eq!(bob.get_str(3, "name"), Some("alice"), "public data stays");

    // Later changes stay private.
    state.set_field(5, 2, true, false, EntityVal::I32(7));
    deliver(&mut state, &mut alice, &mut bob);
    assert_eq!(alice.get_i32(5, "value"), Some(7));
    assert_eq!(bob.get_i32(5, "value"), None);
}

#[test]
fn removing_a_private_node_is_announced_only_to_viewers() {
    let mut state = table();
    state.flush();
    let (_, audience) = state.remove(5);
    assert_eq!(audience.as_deref(), Some(&[ALICE][..]));
    let (_, audience) = state.remove(2);
    assert_eq!(audience, None);
}

#[test]
fn map_and_array_edits_converge() {
    let mut state = SyncState::default();
    let (mut a, mut b) = (client(), client());
    state.declare_map(7);
    for key in ["x", "y", "z"] {
        state.map_set(7, key.into(), EntityVal::I32(1));
    }
    state.map_remove(7, "y");
    for i in 0..5 {
        state.array_set(8, i, EntityVal::Bool(true));
    }
    state.array_truncate(8, 2);
    deliver(&mut state, &mut a, &mut b);
    assert!(matches!(a.collection(7), Some(Collection::Map(m)) if m.keys().eq(["x", "z"])));
    assert!(matches!(a.collection(8), Some(Collection::Array(v)) if v.len() == 2));
}

#[test]
fn hostile_sizes_are_refused() {
    let mut state = SyncState::default();
    state.array_set(1, u32::MAX, EntityVal::I32(1));
    state.map_set(2, "k".repeat(10_000), EntityVal::I32(1));
    for frame in state.flush() {
        assert!(frame.data.len() < 64, "oversized operation accepted");
    }
}

#[test]
fn only_real_changes_are_sent() {
    let mut state = SyncState::default();
    state.set_field(1, 0, true, false, EntityVal::I32(5));
    assert_eq!(state.flush().len(), 1);
    // Rewriting the same value, or changing it and back, costs no traffic.
    state.set_field(1, 0, true, false, EntityVal::I32(5));
    assert!(state.flush().is_empty());
    state.set_field(1, 0, true, false, EntityVal::I32(6));
    state.set_field(1, 0, true, false, EntityVal::I32(5));
    assert!(state.flush().is_empty());
}

#[test]
fn unreliable_repeats_are_spread_over_the_period() {
    let mut state = SyncState::default();
    for entity in 1..=600 {
        state.set_field(entity, 0, false, false, EntityVal::I32(entity));
    }
    state.flush();
    // 600 fields over 60 flushes: ten per flush instead of all at once.
    let mut repeated = std::collections::BTreeSet::new();
    for _ in 0..60 {
        let mut client = client();
        for frame in state.flush() {
            assert!(!frame.reliable);
            client.feed_packet(&frame.data);
        }
        let ids = client.entity_ids();
        assert_eq!(ids.len(), 10);
        repeated.extend(ids);
    }
    assert_eq!(repeated.len(), 600, "every field is repeated once per period");
}

#[test]
fn removed_or_reliable_fields_are_no_longer_repeated() {
    let mut state = SyncState::default();
    state.set_field(1, 0, false, false, EntityVal::I32(1));
    state.set_field(2, 0, false, false, EntityVal::I32(2));
    state.flush();
    state.remove(1);
    state.set_field(2, 0, true, false, EntityVal::I32(2));
    for _ in 0..200 {
        assert!(state.flush().is_empty());
    }
}

#[test]
fn node_removed_and_recreated_within_one_flush() {
    let mut state = SyncState::default();
    let mut c = client();
    state.set_field(1, 2, true, false, EntityVal::I32(1));
    state.map_set(7, "old".into(), EntityVal::I32(1));
    state.remove(1);
    state.remove(7);
    state.set_field(1, 2, true, false, EntityVal::I32(9));
    state.map_set(7, "new".into(), EntityVal::I32(2));
    let frames = state.flush();
    // The field is sent once, and only the collection's new contents.
    for frame in &frames {
        c.feed_packet(&frame.data);
    }
    assert_eq!(c.get_i32(1, "value"), Some(9));
    assert!(matches!(c.collection(7), Some(Collection::Map(m)) if m.keys().eq(["new"])));
}

#[test]
fn deeply_chained_references_can_be_made_private() {
    let mut state = SyncState::default();
    // Longer than a recursive walk could survive on a small stack.
    for id in 1..50_000 {
        state.set_field(id, 0, true, false, EntityVal::Ref(id + 1));
    }
    state.set_field(100_000, 1, true, true, EntityVal::Ref(1));
    assert!(state.snapshot(BOB).iter().map(Vec::len).sum::<usize>() < 64);
}

// ─── Interest management ─────────────────────────────────────────────────────

/// Root 1 holds a map 2 of players; player `n` is entity `10 + n` with a public
/// `x` (field 2), a private `hand` value (field 3) and a nested public bag.
fn crowd(positions: &[f32]) -> SyncState {
    let mut state = SyncState::default();
    state.set_root(1);
    state.set_field(1, 0, true, false, EntityVal::Ref(2));
    state.declare_map(2);
    for (n, &x) in positions.iter().enumerate() {
        let n = n as i32;
        let entity = 10 + n;
        state.interest_set(entity, x, 0.0);
        state.set_field(entity, 2, true, false, EntityVal::F32(x));
        state.set_field(entity, 4, true, true, EntityVal::I32(1000 + n));
        state.declare_map(100 + n);
        state.map_set(100 + n, "coins".into(), EntityVal::I32(n));
        state.set_field(entity, 1, true, false, EntityVal::Ref(100 + n));
        state.map_set(2, n.to_string(), EntityVal::Ref(entity));
    }
    state
}

/// Apply one flush to `player`'s client.
fn receive(state: &mut SyncState, player: i32, client: &mut ClientState) {
    for frame in state.flush() {
        if frame.player.is_none_or(|p| p == player) {
            client.feed_packet(&frame.data);
        }
    }
}

fn has(client: &ClientState, entity: i32) -> bool {
    client.get_f32(entity, "hand").is_some() || client.collection(100 + entity - 10).is_some()
}

#[test]
fn a_player_receives_only_what_is_near() {
    let mut state = crowd(&[0.0, 50.0, 500.0]);
    let mut alice = client();
    receive(&mut state, ALICE, &mut alice);
    for entity in 10..13 {
        assert!(!has(&alice, entity), "no observer, yet {entity} arrived");
    }

    state.interest_observe(ALICE, 0.0, 0.0, 100.0);
    receive(&mut state, ALICE, &mut alice);
    assert!(has(&alice, 10) && has(&alice, 11));
    assert!(!has(&alice, 12), "far away");
    assert!(alice.collection(102).is_none(), "its bag stays behind too");
    // The map itself is public; the far entry leads nowhere yet.
    assert_eq!(alice.get_ref(1, "players"), Some(2));

    // It comes close, another leaves.
    state.interest_set(12, 80.0, 0.0);
    state.interest_set(11, 400.0, 0.0);
    receive(&mut state, ALICE, &mut alice);
    assert!(has(&alice, 12));
    assert!(!has(&alice, 11) && alice.collection(101).is_none());
}

#[test]
fn an_entity_on_the_edge_does_not_flicker() {
    let mut state = crowd(&[90.0]);
    state.interest_observe(ALICE, 0.0, 0.0, 100.0);
    let mut alice = client();
    receive(&mut state, ALICE, &mut alice);
    assert!(has(&alice, 10));
    // Just outside: kept. Well outside: dropped. Just inside again: not yet
    // outside enough to matter.
    for (x, visible) in [(110.0, true), (130.0, false), (110.0, false), (99.0, true)] {
        state.interest_set(10, x, 0.0);
        receive(&mut state, ALICE, &mut alice);
        assert_eq!(has(&alice, 10), visible, "at {x}");
    }
}

#[test]
fn being_near_does_not_reveal_private_data() {
    let mut state = crowd(&[0.0, 10.0]);
    state.view_add(ALICE, 10);
    state.interest_observe(ALICE, 0.0, 0.0, 100.0);
    state.interest_observe(BOB, 10.0, 0.0, 100.0);
    let (mut alice, mut bob) = (client(), client());
    for frame in state.flush() {
        if frame.player.is_none_or(|p| p == ALICE) {
            alice.feed_packet(&frame.data);
        }
        if frame.player.is_none_or(|p| p == BOB) {
            bob.feed_packet(&frame.data);
        }
    }
    // Field 4 is `secret` in the schema.
    assert!(alice.get_i32(10, "secret").is_some(), "her own");
    assert!(alice.get_i32(11, "secret").is_none(), "nearby, not hers");
    assert!(bob.get_i32(10, "secret").is_none());
    assert!(has(&bob, 10));

    // Nor does a view grant reach beyond the radius.
    state.view_add(BOB, 10);
    state.interest_set(10, 900.0, 0.0);
    receive(&mut state, BOB, &mut bob);
    assert!(!has(&bob, 10) && bob.get_i32(10, "secret").is_none());
    state.interest_set(10, 0.0, 0.0);
    receive(&mut state, BOB, &mut bob);
    assert_eq!(bob.get_i32(10, "secret"), Some(1000));
}

#[test]
fn join_snapshots_and_removals_respect_interest() {
    let mut state = crowd(&[0.0, 900.0]);
    state.flush();
    state.interest_observe(ALICE, 0.0, 0.0, 100.0);
    state.update_interest(ALICE);
    let mut alice = client();
    for frame in state.snapshot(ALICE) {
        alice.feed_packet(&frame);
    }
    assert!(has(&alice, 10));
    assert!(!has(&alice, 11));
    let (frame, audience) = state.remove(11);
    assert_eq!(audience.as_deref(), Some(&[][..]), "{frame:?} for nobody");
    let (_, audience) = state.remove(10);
    assert_eq!(audience.as_deref(), Some(&[ALICE][..]));
    // The player goes; nothing more is queued for them.
    state.forget_player(ALICE);
    assert!(state.flush().iter().all(|f| f.player != Some(ALICE)));
}

#[test]
fn an_entity_placed_late_is_withdrawn_from_those_far_away() {
    let mut state = SyncState::default();
    state.set_field(10, 2, true, false, EntityVal::F32(1.0));
    let (mut alice, mut bob) = (client(), client());
    deliver(&mut state, &mut alice, &mut bob);
    assert!(bob.get_f32(10, "hand").is_none() && bob.entity_count() == 1);

    state.interest_set(10, 0.0, 0.0);
    state.interest_observe(ALICE, 0.0, 0.0, 10.0);
    state.interest_observe(BOB, 500.0, 0.0, 10.0);
    deliver(&mut state, &mut alice, &mut bob);
    assert_eq!(bob.entity_count(), 0);
    assert_eq!(alice.entity_count(), 1);
}

#[test]
fn unusable_placements_are_ignored() {
    let mut state = crowd(&[0.0]);
    state.interest_set(-5, 0.0, 0.0);
    state.interest_set(10, f32::NAN, 0.0);
    state.interest_observe(ALICE, f32::INFINITY, 0.0, 10.0);
    // A radius far beyond the grid's cells is still quick.
    state.interest_observe(BOB, 0.0, 0.0, 1.0e6);
    let mut bob = client();
    receive(&mut state, BOB, &mut bob);
    assert!(has(&bob, 10));
}

/// `count` entities in a line, 1 apart, each with an unreliable `x` (field 2).
fn line(count: i32, budget: usize) -> SyncState {
    let mut state = SyncState::default();
    state.interest_budget(budget);
    state.interest_observe(ALICE, 0.0, 0.0, 100.0);
    for n in 0..count {
        state.interest_set(10 + n, n as f32, 0.0);
        state.set_field(10 + n, 2, false, false, EntityVal::F32(0.0));
        state.set_field(10 + n, 3, true, false, EntityVal::I32(0));
    }
    state
}

#[test]
fn a_budget_sends_the_near_more_often_and_starves_nobody() {
    // One unreliable float is 11 bytes: room for five entities a flush.
    let mut state = line(50, 55);
    state.flush();
    let mut updates = [0u32; 50];
    let mut alice = client();
    for tick in 1..=200 {
        for n in 0..50 {
            state.set_field(10 + n, 2, false, false, EntityVal::F32(tick as f32));
            state.set_field(10 + n, 3, true, false, EntityVal::I32(tick));
        }
        let mut unreliable = 0;
        for frame in state.flush() {
            alice.feed_packet(&frame.data);
            if !frame.reliable && frame.player == Some(ALICE) {
                unreliable += frame.data.len() - 1;
                for operation in frame.data[1..].chunks(11) {
                    let entity = i32::from_le_bytes(operation[1..5].try_into().unwrap());
                    updates[(entity - 10) as usize] += 1;
                }
            }
        }
        // The budget, plus the rotating repeat of one field in sixty.
        assert!(unreliable <= 55 + 2 * 11, "{unreliable} bytes in flush {tick}");
        // Reliable fields (field 3, `name`) are never held back.
        for n in 0..50 {
            assert_eq!(alice.get_i32(10 + n, "name"), Some(tick));
        }
    }
    let near: u32 = updates[..10].iter().sum();
    let far: u32 = updates[40..].iter().sum();
    assert!(near > far * 2, "near {near}, far {far}");
    assert!(updates.iter().all(|&n| n >= 5), "starved: {updates:?}");
}

#[test]
fn without_a_budget_every_change_is_sent() {
    let mut state = line(20, 0);
    state.flush();
    state.set_field(29, 2, false, false, EntityVal::F32(7.0));
    let mut alice = client();
    receive(&mut state, ALICE, &mut alice);
    // Field 2 is `value` in the schema.
    assert_eq!(alice.get_f32(29, "value"), Some(7.0));
}

/// Private collections nested in placed entities, attached before and after
/// the entity is placed.
#[test]
fn nearness_does_not_reveal_private_collections() {
    for placed_first in [true, false] {
        let mut state = SyncState::default();
        state.set_root(1);
        if placed_first {
            state.interest_set(10, 0.0, 0.0);
        }
        // Field 5 is behind `.view()`, field 1 is public.
        state.map_set(20, "secret".into(), EntityVal::I32(1));
        state.set_field(10, 5, true, true, EntityVal::Ref(20));
        state.map_set(30, "shown".into(), EntityVal::I32(2));
        state.set_field(10, 1, true, false, EntityVal::Ref(30));
        state.interest_set(10, 0.0, 0.0);
        state.view_add(ALICE, 10);
        state.interest_observe(ALICE, 0.0, 0.0, 50.0);
        state.interest_observe(BOB, 0.0, 0.0, 50.0);
        let (mut alice, mut bob) = (client(), client());
        for frame in state.flush() {
            if frame.player.is_none_or(|p| p == ALICE) {
                alice.feed_packet(&frame.data);
            }
            if frame.player.is_none_or(|p| p == BOB) {
                bob.feed_packet(&frame.data);
            }
        }
        assert!(alice.collection(20).is_some(), "placed first: {placed_first}");
        assert!(alice.collection(30).is_some() && bob.collection(30).is_some());
        assert!(
            bob.collection(20).is_none(),
            "leaked, placed first: {placed_first}"
        );
        for frame in state.snapshot(BOB) {
            bob.feed_packet(&frame);
        }
        assert!(bob.collection(20).is_none(), "leaked in a snapshot");
    }
}

#[test]
fn a_budgeted_update_holds_only_what_changed() {
    let mut state = line(1, 1_000);
    // A second unreliable field that never changes.
    state.set_field(10, 4, false, false, EntityVal::Str("steady".into()));
    for _ in 0..3 {
        state.flush();
    }
    let mut sizes = Vec::new();
    for tick in 1..=30 {
        state.set_field(10, 2, false, false, EntityVal::F32(tick as f32));
        let bytes: usize = state
            .flush()
            .iter()
            .filter(|f| !f.reliable && f.player == Some(ALICE))
            .map(|f| f.data.len() - 1)
            .sum();
        sizes.push(bytes);
    }
    // 11 bytes for the float; the string only on its occasional repeat.
    sizes.sort_unstable();
    assert_eq!(sizes[sizes.len() / 2], 11, "{sizes:?}");
}
