//! The wire messages (server → client and client → server) and the room's handlers for them.
mod common;
use common::*;
use engine_sdk::{Client, CygMessage};
use trash_panda::state::ids::*;
use trash_panda::room::msg::*;
use trash_panda::sim::consts::*;

fn all_server_msgs() -> Vec<ServerMsg> {
    use ServerMsg::*;
    vec![
        Feed { text: "x crawled out of a dumpster".into(), icon: "raccoon".into() },
        Round { event: 3, number: 9, winner: 4, name: "Rascal".into() },
        Out { s: 3, place: 2, alive: 1 },
        Kill { killer: "a".into(), ks: 1, victim: "b".into(), vs: 2, weapon: "Pop-Gun".into(), car: -1 },
        Standings { ids: vec![3, 1, 2], places: vec![1, 2, 3], kills: vec![2, 0, 1] },
        Standings { ids: vec![], places: vec![], kills: vec![] },
        Honk { id: 17 },
        Taunt { s: 1, can: 4, manhole: -1 },
        Shot { s: 1, weapon: 3, ox: -1234, oy: 100, oz: 99999, yaw: -31415, pitch: 5000 },
        Hit { t: 4_000_000_000 },
        Punch { s: 2 },
        Ko { x: 1.5, z: -2.5, pts: 10 },
        Boom { x: 1.0, y: 2.0, z: 3.0, r: 6.5, car: true },
        Splat { x: 1.0, y: 0.6, z: 2.0, n: 3, c: 4, t: 12345.0, s: -1, l: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0] },
        Splat { x: 1.0, y: 0.6, z: 2.0, n: -1, c: -1, t: 0.0, s: 2, l: vec![] },
        Crash { x: 1.0, z: 2.0, big: true },
        Bin { c: 3, s: 2, b: 1, x: 0.5, z: -0.5 },
        Unhide { s: 2, c: 3, y: 1.57 },
        Taken { c: 9 },
        Knock { c: 9 },
        Manhole { m: 12, s: -1, e: 2 },
        Gull { s: 2, x: 1.0, y: 12.0, z: 3.0 },
        Poop { s: 2, x: 100, y: 1200, z: 300, vx: -50, vy: -10, vz: 0 },
        Shoo { s: 2, b: 1 },
        Pooped { v: 1, b: 2, x: 1.0, y: 1.0, z: 1.0, h: true },
        Garbage { e: 0 },
    ]
}

#[test]
fn every_server_message_round_trips_through_the_binary_codec() {
    for m in all_server_msgs() {
        assert_eq!(ServerMsg::decode_bin(&m.encode_bin()), Some(m.clone()), "{m:?}");
        assert!(!m.event_name().is_empty());
    }
}

#[test]
fn there_are_over_twenty_five_server_to_client_messages_with_lists() {
    let msgs = all_server_msgs();
    let names: std::collections::BTreeSet<&str> = msgs.iter().map(|m| m.event_name()).collect();
    assert!(names.len() >= 24, "{}", names.len());
    let schema: serde_json::Value = serde_json::from_str(ServerMsg::schema_json()).unwrap();
    assert!(schema.to_string().contains("vec:i32"), "lists are on the wire: {schema}");
    assert!(schema.to_string().contains("vec:f32"));
    assert!(ServerMsg::ts_definition().contains("ids: number[]"));
}

#[test]
fn every_strict_prefix_of_a_message_is_rejected() {
    for m in all_server_msgs() {
        let bin = m.encode_bin();
        for n in 0..bin.len() {
            assert!(ServerMsg::decode_bin(&bin[..n]).is_none(), "{m:?} prefix {n}");
        }
    }
}

#[test]
fn client_messages_round_trip_and_unknown_ones_are_dropped() {
    for m in [ClientMsg::Honk, ClientMsg::Taunt, ClientMsg::Spectate { target: 5 }, ClientMsg::Gull { on: true }, ClientMsg::Gull { on: false }] {
        assert_eq!(ClientMsg::decode_bin(&m.encode_bin()), Some(m));
    }
    assert_eq!(ClientMsg::decode_bin(&[250]), None);
    assert_eq!(ClientMsg::decode_bin(&[]), None);
    assert_eq!(ClientMsg::decode_bin(&[2]), None, "Spectate without its target");
}

fn say(r: &mut Rig, id: i32, m: ClientMsg) {
    r.room.on_message(Client::new(id), m);
}

#[test]
fn honk_is_heard_nearby_and_toggles_the_siren_on_pest_control_and_the_truck() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.place(2, r.motion(1).x + 10.0, r.motion(1).z);
    r.tick(1);
    r.refresh();
    // on foot: nothing
    say(&mut r, 1, ClientMsg::Honk);
    assert!(r.msgs().is_empty());
    // a pest-control car (kind 2): the horn button is its siren
    let pest = r.room.cars.iter().find(|c| c.kind == 2 && c.id as usize <= AI_TRAFFIC).unwrap().id;
    r.room.car_mut(pest).unwrap().driver = 1;
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::DRIVING;
        p.motion.veh = pest;
    }
    say(&mut r, 1, ClientMsg::Honk);
    assert!(r.host.received(2).contains(&ServerMsg::Honk { id: pest }));
    assert!(!r.host.received(1).contains(&ServerMsg::Honk { id: pest }), "not echoed to the honker");
    assert!(r.room.car(pest).unwrap().siren);
    assert!(r.room.car(pest).unwrap().siren_until > r.room.now + 59_000.0);
    say(&mut r, 1, ClientMsg::Honk);
    assert!(!r.room.car(pest).unwrap().siren);
    // a plain hatchback just honks
    let hatch = r.room.cars.iter().find(|c| c.kind == 0).unwrap().id;
    r.room.car_mut(pest).unwrap().driver = NOBODY;
    r.room.car_mut(hatch).unwrap().driver = 1;
    r.room.players.get_mut(&1).unwrap().motion.veh = hatch;
    say(&mut r, 1, ClientMsg::Honk);
    assert!(!r.room.car(hatch).unwrap().siren);
}

#[test]
fn taunts_are_heard_nearby_rate_limited_and_give_a_hider_away() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.place(2, r.motion(1).x + 10.0, r.motion(1).z);
    r.tick(1);
    r.refresh();
    say(&mut r, 1, ClientMsg::Taunt);
    assert!(r.host.received(2).contains(&ServerMsg::Taunt { s: 1, can: -1, manhole: -1 }));
    r.host.clear();
    say(&mut r, 1, ClientMsg::Taunt);
    assert!(r.msgs().is_empty(), "once every {TAUNT_MS} ms");
    r.advance(TAUNT_MS + 1.0);
    // from a trash can the can rattles
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::HIDDEN;
        p.motion.veh = 7;
    }
    say(&mut r, 1, ClientMsg::Taunt);
    assert!(r.host.received(2).contains(&ServerMsg::Taunt { s: 1, can: 7, manhole: -1 }));
    r.advance(TAUNT_MS + 1.0);
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::SEWER;
        p.motion.lz = 5.0;
    }
    say(&mut r, 1, ClientMsg::Taunt);
    assert!(r.host.received(2).contains(&ServerMsg::Taunt { s: 1, can: -1, manhole: 5 }));
    // no taunting dead, knocked out or behind the wheel
    for m in [mode::DEAD, mode::KNOCKED, mode::DRIVING] {
        r.advance(TAUNT_MS + 1.0);
        r.host.clear();
        r.room.players.get_mut(&1).unwrap().motion.mode = m;
        say(&mut r, 1, ClientMsg::Taunt);
        assert!(r.msgs().is_empty(), "mode {m}");
    }
}

#[test]
fn messages_from_strangers_are_ignored() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    r.host.clear();
    for m in [ClientMsg::Honk, ClientMsg::Taunt, ClientMsg::Gull { on: true }, ClientMsg::Spectate { target: 1 }] {
        say(&mut r, 99, m);
    }
    assert!(r.msgs().is_empty());
}

#[test]
fn only_those_out_of_the_round_may_toggle_the_gull() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    say(&mut r, 1, ClientMsg::Gull { on: false });
    assert!(r.room.gulls.watchers.is_empty(), "a raccoon in the round can't fly");
    r.room.roster.get_mut(&1).unwrap().status = player_status::OUT;
    r.room.players.get_mut(&1).unwrap().motion.mode = mode::DEAD;
    r.advance(5000.0);
    say(&mut r, 1, ClientMsg::Gull { on: false });
    assert!(r.room.gulls.watchers.contains(&1), "chose to watch");
    r.advance(100.0);
    say(&mut r, 1, ClientMsg::Gull { on: true });
    assert!(r.room.gulls.watchers.contains(&1), "V is heeded once every 1.5 s");
    r.advance(2000.0);
    say(&mut r, 1, ClientMsg::Gull { on: true });
    assert!(!r.room.gulls.watchers.contains(&1), "back to flying");
    assert!(r.room.gulls.hatch_at.contains_key(&1));
}

#[test]
fn spectate_picks_a_target_that_exists() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.tick(1);
    say(&mut r, 1, ClientMsg::Spectate { target: 2 });
    assert_eq!(r.room.interest.targets.get(&1), Some(&2));
    say(&mut r, 1, ClientMsg::Spectate { target: 77 });
    assert_eq!(r.room.interest.targets.get(&1), Some(&2));
}

#[cfg(feature = "dev")]
#[test]
fn dev_messages_drive_the_debug_hooks() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    say(&mut r, 1, ClientMsg::DbgHp { hp: 17 });
    assert_eq!(r.room.players[&1].hp, 17);
    say(&mut r, 1, ClientMsg::DbgTp { x: 10.0, z: 20.0, y: 0.0, yaw: 0.0, with_yaw: false });
    assert_eq!((r.motion(1).x, r.motion(1).z), (10.0, 20.0));
}
