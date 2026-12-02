//! StateTracker / MapTracker entity-id numbering (audit findings F6, F7).
//!
//! The wire carries one flat `i32` entity-id space; the generated client (`cyg.gen.ts`) splits it into
//! `ENTITY_SPAN`-wide blocks, one per `MapTracker` field in field order, then one id per singleton. A room's
//! `#[sync]` fields are numbered to match automatically (`bind_ids`), so none of these can collide:
//!   * a default `StateTracker` singleton no longer shares id 0 with the first map's block, and
//!   * two `MapTracker`s keyed by the same natural key (e.g. `client.id()`) emit different wire ids.
use engine_sdk::{AutoSync, ENTITY_SPAN, MapTracker, StateSync, StateTracker, SplitPatch};

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
struct World {
    round: i32,
}
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
struct Player {
    x: f32,
}
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
struct Bullet {
    dmg: i32,
}

#[derive(Default, AutoSync)]
struct Room {
    #[sync]
    players: MapTracker<Player>,
    #[sync]
    bullets: MapTracker<Bullet>,
    #[sync]
    world: StateTracker<World>,
    #[sync]
    second: StateTracker<World>,
}

#[derive(Default, AutoSync)]
struct RoomExplicit {
    #[sync]
    players: MapTracker<Player>,
    #[sync]
    world: StateTracker<World>,
}

/// `[OP][entity i32 LE]...`: the entity id of the first op in a patch.
fn first_entity(p: &SplitPatch) -> i32 {
    let b = p.reliable.as_deref().or(p.unreliable.as_deref()).expect("patch has ops");
    i32::from_le_bytes(b[1..5].try_into().unwrap())
}

#[test]
fn default_state_tracker_does_not_collide_with_first_map_block() {
    let mut r = Room::default();
    r.bind_ids();
    r.players.insert(0, Player { x: 1.0 }); // index 0 of block 0
    r.world.state.round = 8;
    assert_eq!(first_entity(&r.players.take_split()), 0);
    // two maps -> the singleton is `2 * SPAN + 0`, exactly what the client's `kindOf`/`ROUND_ID` expects
    assert_eq!(first_entity(&r.world.take_split()), 2 * ENTITY_SPAN);
    r.second.state.round = 1;
    assert_eq!(first_entity(&r.second.take_split()), 2 * ENTITY_SPAN + 1);
}

#[test]
fn two_maps_keyed_by_client_id_get_their_own_block() {
    let mut r = Room::default();
    r.bind_ids();
    r.players.insert(1, Player { x: 10.0 });
    r.bullets.insert(1, Bullet { dmg: 99 }); // "key a bullet by its owner" is the natural thing to write
    assert_eq!(first_entity(&r.players.take_split()), 1);
    assert_eq!(first_entity(&r.bullets.take_split()), ENTITY_SPAN + 1);
    assert_eq!(r.bullets.wire_id(1), ENTITY_SPAN + 1);
    assert_eq!(r.bullets.get(1).unwrap().dmg, 99, "lookups keep using the caller's key");
}

#[test]
fn entities_inserted_before_binding_are_renumbered() {
    let mut r = Room::default();
    r.bullets.insert(5, Bullet { dmg: 1 });
    r.bind_ids();
    assert_eq!(first_entity(&r.bullets.take_split()), ENTITY_SPAN + 5);
    assert!(r.bullets.get(5).is_some());
    r.bind_ids(); // idempotent
    assert!(r.bullets.get(5).is_some());
}

#[test]
fn for_entity_is_never_renumbered() {
    let mut r = RoomExplicit { players: MapTracker::new(), world: StateTracker::for_entity(ENTITY_SPAN * 7, World { round: 7 }) };
    r.bind_ids();
    r.world.state.round = 9;
    assert_eq!(first_entity(&r.world.take_split()), 7 * ENTITY_SPAN);
}

#[test]
fn unbound_trackers_keep_id_zero() {
    let mut world = StateTracker::new(World { round: 7 });
    world.state.round = 8;
    assert_eq!(first_entity(&world.take_split()), 0);
}
