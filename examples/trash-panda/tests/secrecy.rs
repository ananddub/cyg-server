//! Interest management and secrecy: the 64 m / 80 m `StateView`, trash cans and the sewer keep their
//! secrets (not a coordinate of a hider leaves the server), spectators follow whoever they watch.
mod common;
use common::*;
use engine_sdk::{Client, StateSync};
use trash_panda::state::ids::*;
use trash_panda::state::PlayerSt;
use trash_panda::sim::consts::*;

/// Two raccoons at distinctive coordinates far from anything else, `gap` m apart.
fn pair(gap: f64) -> Rig {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.place(1, -50.123_46, 31.337_9);
    r.place(2, -50.123_46 + gap, 31.337_9 + 5.555_5);
    r.tick(1);
    r.room.players.get_mut(&1).unwrap().motion.x = -50.123_46;
    r.room.players.get_mut(&1).unwrap().motion.z = 31.337_9;
    r.room.players.get_mut(&2).unwrap().motion.x = -50.123_46 + gap;
    r.room.players.get_mut(&2).unwrap().motion.z = 31.337_9 + 5.555_5;
    r.room.interest_update(1);
    r.room.interest_update(2);
    r.room.publish();
    r
}

fn coords(r: &Rig, id: i32) -> (f32, f32) {
    (r.motion(id).x as f32, r.motion(id).z as f32)
}

fn leaks(r: &Rig, viewer: i32, of: i32) -> bool {
    let (x, z) = coords(r, of);
    let bytes = r.snapshot_bytes(viewer);
    contains(&bytes, &x.to_le_bytes()) || contains(&bytes, &z.to_le_bytes())
}

/// `id` hides in can `bin` (their position is left where it is: the tests place people themselves).
fn dive(r: &mut Rig, id: i32, bin: usize) {
    let p = r.room.players.get_mut(&id).unwrap();
    p.motion.mode = mode::HIDDEN;
    p.motion.veh = bin as i32;
    r.room.bins_on_hide(id);
}

#[test]
fn near_raccoons_see_each_other_and_snapshots_carry_the_position() {
    let r = pair(10.0);
    assert!(r.visible(1, 2) && r.visible(2, 1));
    assert!(leaks(&r, 1, 2), "a visible raccoon's position is in your snapshot (the check can see it)");
}

#[test]
fn the_interest_radius_enters_at_64_leaves_at_80_with_hysteresis() {
    let mut r = pair(70.0);
    assert!(!r.visible(1, 2), "70 m: out");
    assert!(!leaks(&r, 1, 2));
    // walk in to 60 m: in
    r.room.players.get_mut(&2).unwrap().motion.x = -50.123_46 + 60.0; // (5.6 m to the side: 60.3 m away)
    r.room.interest_update(1);
    assert!(r.visible(1, 2));
    // back out to 70 m: stays (inside 80)
    r.room.players.get_mut(&2).unwrap().motion.x = -50.123_46 + 70.0;
    r.room.interest_update(1);
    assert!(r.visible(1, 2), "hysteresis: only leaves beyond {AOI_OUT}");
    r.room.players.get_mut(&2).unwrap().motion.x = -50.123_46 + 85.0;
    r.room.interest_update(1);
    assert!(!r.visible(1, 2));
    r.room.publish();
    assert!(!leaks(&r, 1, 2), "gone from the snapshot too");
    assert!(r.visible(1, 1), "you always see yourself");
}

#[test]
fn cars_townsfolk_and_grenades_follow_the_same_radius() {
    let mut r = pair(10.0);
    let (x, z) = (r.motion(1).x, r.motion(1).z);
    {
        let c = r.room.car_mut(AI_TRAFFIC as i32 + 1).unwrap();
        c.x = x + 30.0;
        c.z = z;
    }
    {
        let c = r.room.car_mut(AI_TRAFFIC as i32 + 2).unwrap();
        c.x = x + 120.0;
        c.z = z;
    }
    r.room.npcs[0].x = x - 20.0;
    r.room.npcs[0].z = z;
    r.room.npcs[1].x = x - 150.0;
    r.room.npcs[1].z = z;
    r.room.interest_update(1);
    assert!(r.visible(1, car_eid(AI_TRAFFIC as i32 + 1)));
    assert!(!r.visible(1, car_eid(AI_TRAFFIC as i32 + 2)));
    assert!(r.visible(1, npc_eid(0)));
    assert!(!r.visible(1, npc_eid(1)));
}

#[test]
fn hiding_in_a_can_is_a_secret_once_the_dive_has_been_seen() {
    let mut r = pair(10.0);
    dive(&mut r, 2, 0);
    r.room.interest_update(1);
    assert!(r.visible(1, 2), "those around get a moment to see the dive");
    r.advance(BIN_REVEAL_MS + 1.0);
    r.room.players.get_mut(&2).unwrap().motion.x = -50.123_46 + 10.0;
    r.room.interest_update(1);
    assert!(!r.visible(1, 2), "now only they know");
    assert!(r.visible(2, 2), "...and they see themselves");
    r.room.publish();
    assert!(!leaks(&r, 1, 2), "not a coordinate of the hider reaches anyone else");
    assert!(leaks(&r, 2, 2));
}

#[test]
fn whoever_spectates_a_hider_still_sees_them() {
    let mut r = pair(10.0);
    r.join(3);
    dive(&mut r, 2, 0);
    r.advance(BIN_REVEAL_MS + 1.0);
    // 3 is out of the round, watching 2
    r.room.roster.get_mut(&3).unwrap().status = player_status::OUT;
    r.room.spectate(3, 2);
    assert_eq!(r.room.watching(3), 2);
    assert!(r.visible(3, 2));
    r.room.interest_update(1);
    assert!(!r.visible(1, 2));
}

#[test]
fn climbing_out_puts_the_raccoon_back_in_every_nearby_view_at_once() {
    // 1 stands by can 0, where 2 hides
    let mut r = pair(10.0);
    let b = r.room.town.city.bins[0];
    for (id, dx, dz) in [(1, 4.0, 3.0), (2, 0.0, 0.0)] {
        let p = &mut r.room.players.get_mut(&id).unwrap().motion;
        p.x = b.x + dx;
        p.z = b.z + dz;
    }
    dive(&mut r, 2, 0);
    r.advance(BIN_REVEAL_MS + 1.0);
    r.room.interest_update(1);
    assert!(!r.visible(1, 2));
    r.room.bins_eject(2, 1.0, 0.0, false);
    assert!(r.visible(1, 2), "back in the moment they're out, not at the next pass");
    assert_eq!(r.motion(2).mode, mode::FOOT);
}

#[test]
fn a_sewer_dweller_is_secret_once_set_off_along_a_pipe_or_after_the_dive_was_seen() {
    let mut r = pair(10.0);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::SEWER;
        p.motion.veh = 0;
        p.motion.lz = 0.0;
    }
    r.room.sewers_on_dive(2, 0);
    r.room.interest_update(1);
    assert!(r.visible(1, 2));
    r.room.players.get_mut(&2).unwrap().motion.vx = 3.0; // set off along a pipe
    r.room.interest_update(1);
    assert!(!r.visible(1, 2), "moving through the pipes is a secret at once");
    r.room.publish();
    assert!(!leaks(&r, 1, 2));
    // standing still down there: a secret once the dive has been seen
    r.room.players.get_mut(&2).unwrap().motion.vx = 0.0;
    r.advance(BIN_REVEAL_MS + 1.0);
    r.room.interest_update(1);
    assert!(!r.visible(1, 2));
    // and out again
    r.room.sewers_eject(2, 0.0, false);
    assert!(r.visible(1, 2) || (r.motion(2).x - r.motion(1).x).hypot(r.motion(2).z - r.motion(1).z) > AOI_IN);
}

#[test]
fn owner_only_fields_never_reach_anyone_else() {
    let mut r = pair(10.0);
    r.room.players.get_mut(&1).unwrap().motion.stench = 0xBEEF;
    r.room.publish();
    let mine = r.room.players_st.snapshot_for_client(&r.room.view, 1);
    let theirs = r.room.players_st.snapshot_for_client(&r.room.view, 2);
    let pat = 0xBEEFi32.to_le_bytes();
    assert!(contains(&mine, &pat), "the owner is sent its breath");
    assert!(!contains(&theirs, &pat), "the others are not");
    assert!(PlayerSt::ENTITY_SECRET, "players are whole-entity secret");
}

#[test]
fn a_spectator_is_sent_the_surroundings_of_whoever_they_watch() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE));
    r.join(3);
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::DEAD; // parked
    r.room.gulls.watchers.insert(3); // (would rather watch than hatch)
    r.place(1, -100.0, -100.0);
    r.place(2, 100.0, 100.0);
    r.room.spectate(3, 2);
    assert_eq!(r.room.watching(3), 2);
    assert!(r.visible(3, 2));
    assert!(!r.visible(3, 1), "1 is 280 m from what 3 watches");
    r.room.spectate(3, 1);
    assert!(r.visible(3, 1) && !r.visible(3, 2), "the view moves with the target");
    assert_eq!(r.room.players[&3].aoi, 1, "the client is told whose view it has (the minimap's rings)");
    // a bogus target changes nothing
    r.room.spectate(3, 999);
    assert_eq!(r.room.watching(3), 1);
    // without a pick: anyone still in
    r.room.interest.targets.clear();
    assert!([1, 2].contains(&r.room.watching(3)));
}

#[test]
fn everyone_watches_the_winner_during_the_victory_lap() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE));
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    assert_eq!(r.room.watching(2), 1);
    assert_eq!(r.room.watching(1), 1);
}

#[test]
fn a_gull_is_sent_its_own_surroundings() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE));
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    r.room.round.opts.enabled = false;
    r.join(3);
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::GULL;
    assert_eq!(r.room.watching(3), 3);
    // and one about to hatch stays where it fell
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::DEAD;
    r.room.gulls.hatch_at.insert(3, 1e12);
    assert_eq!(r.room.watching(3), 3);
}

#[test]
fn positional_events_only_reach_clients_looking_from_nearby() {
    use trash_panda::room::msg::ServerMsg;
    let mut r = pair(10.0);
    r.join(3);
    r.place(3, 140.0, -140.0);
    r.room.interest_update(3);
    r.host.clear();
    r.room.broadcast_near(&ServerMsg::Honk { id: 5 }, r.motion(1).x, r.motion(1).z, NEAR_EVENTS, Some(1));
    assert!(r.host.received(2).contains(&ServerMsg::Honk { id: 5 }));
    assert!(r.host.received(1).is_empty(), "not the one who made it");
    assert!(r.host.received(3).is_empty(), "300 m away");
    // a client that hasn't been placed yet is sent rather than dropped
    r.room.interest.centres.remove(&3);
    r.room.broadcast_near(&ServerMsg::Honk { id: 6 }, 0.0, 0.0, 1.0, None);
    assert!(r.host.received(3).contains(&ServerMsg::Honk { id: 6 }));
    // and a dropped client is not
    r.host.clear();
    r.room.drop_client(2);
    r.room.broadcast_near(&ServerMsg::Honk { id: 7 }, 0.0, 0.0, 1e9, None);
    assert!(r.host.received(2).is_empty());
}

#[test]
fn the_view_forgets_a_client_that_leaves_and_never_shows_a_stranger() {
    let mut r = pair(10.0);
    r.room.leave(2);
    assert!(!r.visible(2, 2) && !r.visible(1, 2), "not even a stale entry for the next joiner to inherit");
    // an id that was never a player is never visible
    assert!(!r.room.view.is_visible(Client::new(1), 12345));
    assert!(r.room.players_st.snapshot_for_client(&r.room.view, 99).is_empty(), "a stranger's snapshot has no secret entities");
}
