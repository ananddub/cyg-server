//! Traffic, townsfolk, trash cans, the sewer, lamp posts, loose loot, gulls and Garbage Day.
mod common;
use common::*;
use trash_panda::state::ids::*;
use trash_panda::room::msg::ServerMsg;
use trash_panda::sim::consts::*;
use trash_panda::sim::step::GrenadeLike;

fn live(n: i32) -> Rig {
    let mut r = Rig::new();
    for id in 1..=n {
        r.join(id);
    }
    r.tick(1);
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE));
    r
}

fn only(r: &mut Rig, ids: &[i32]) {
    // park everyone but `ids` out of the way (and out of the round's way)
    for (&id, p) in r.room.players.iter_mut() {
        if !ids.contains(&id) {
            p.motion.x = PARK_X;
            p.motion.z = PARK_Z;
        }
    }
}

// ---------------------------------------------------------------- traffic
#[test]
fn the_town_is_populated_with_ai_traffic_parked_cars_and_one_truck() {
    let mut r = Rig::warmup();
    r.join(1);
    let cars = &r.room.cars;
    assert_eq!(cars.len(), AI_TRAFFIC + PARKED_CARS + 1);
    for (i, c) in cars.iter().enumerate() {
        assert_eq!(c.id, i as i32 + 1, "car ids are 1-based and dense");
    }
    for c in &cars[..AI_TRAFFIC] {
        assert_eq!(c.driver, NPC_DRIVER);
        let ai = c.ai.as_ref().unwrap();
        assert!(ai.lane < r.room.town.lanes.len() && ai.next < r.room.town.lanes.len());
        assert_eq!(c.state, 0);
    }
    assert_eq!(cars[0].kind, 0);
    assert_eq!(cars[3].kind, 2, "i % 7 == 3: pest control");
    assert_eq!(cars[1].kind, 1, "i % 5 == 1: a taxi");
    for c in &cars[AI_TRAFFIC..AI_TRAFFIC + PARKED_CARS] {
        assert_eq!((c.driver, c.state), (NOBODY, 0));
        assert!(c.ai.is_none());
    }
    let t = cars.last().unwrap();
    assert!(t.truck && t.home && t.kind == CAR_GARBAGE && t.z < -800.0);
    assert_eq!(r.room.garbage.truck, t.id);
}

#[test]
fn ai_cars_drive_their_lanes_without_leaving_the_map_or_stalling_forever() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    let start: Vec<(f64, f64)> = r.room.cars[..AI_TRAFFIC].iter().map(|c| (c.x, c.z)).collect();
    r.tick(300);
    let mut moved = 0;
    for (c, s) in r.room.cars[..AI_TRAFFIC].iter().zip(&start) {
        assert!(c.x.is_finite() && c.z.is_finite() && c.yaw.is_finite());
        assert!(c.x.abs() < MAP_HALF + 5.0 && c.z.abs() < MAP_HALF + 5.0, "{} {}", c.x, c.z);
        if (c.x - s.0).hypot(c.z - s.1) > 20.0 {
            moved += 1;
        }
        assert!(c.vx.hypot(c.vz) <= CAR_TYPES[c.kind].max_speed + 1e-9);
    }
    assert!(moved >= AI_TRAFFIC / 2, "10 s of traffic: {moved} of {AI_TRAFFIC} cars drove 20 m or more");
}

#[test]
fn an_ai_car_stops_and_honks_for_someone_standing_in_its_way() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    let k = (0..AI_TRAFFIC).find(|&i| r.room.cars[i].ai.is_some() && r.room.cars[i].kind == 0).unwrap();
    let id = r.room.cars[k].id;
    r.tick(10);
    let c = r.room.car(id).unwrap().clone();
    let (fx, fz) = (c.yaw.sin(), c.yaw.cos());
    // someone steps out 5 m in front of it
    r.place(1, c.x + fx * 7.0, c.z + fz * 7.0);
    for o in r.room.cars.iter_mut() {
        if o.id != id {
            o.x = 500.0; // everyone else far away
            o.ai = None;
            o.driver = NOBODY;
            o.vx = 0.0;
            o.vz = 0.0;
        }
    }
    r.room.interest_update(1);
    r.host.clear();
    for _ in 0..60 {
        r.tick(1);
        // hold the raccoon where it is, in front of the car
        let c = r.room.car(id).unwrap().clone();
        r.place(1, c.x + c.yaw.sin() * 7.0, c.z + c.yaw.cos() * 7.0);
    }
    let c = r.room.car(id).unwrap();
    assert!(c.ai.as_ref().unwrap().speed < 1.0, "braked to {}", c.ai.as_ref().unwrap().speed);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Honk { id: i } if *i == id)), "honks at the player in its way");
}

#[test]
fn a_round_reset_puts_traffic_back_and_parked_cars_home_repaired() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(5);
    let home = r.room.town.city.parking[0];
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x += 50.0;
        c.state = 2;
        c.hp = 0.0;
        c.paint = 1;
        c.driver = 1;
    }
    let (ai0, ai0hp) = (r.room.cars[0].id, r.room.cars[0].hp);
    r.room.cars[0].hp = 3.0;
    r.room.cars[0].state = 1;
    r.room.reset_world();
    let c = r.room.car(id).unwrap();
    assert_eq!((c.x, c.z, c.yaw), (home.x, home.z, home.yaw));
    assert_eq!((c.state, c.hp, c.driver), (0, CAR_MAX_HP, NOBODY));
    assert!(CAR_TYPES[c.kind].paint.contains(&c.paint), "a wreck is repainted");
    assert_eq!(r.room.cars[0].id, ai0, "ids stay");
    assert_eq!((r.room.cars[0].hp, r.room.cars[0].state), (ai0hp, 0));
    assert!(r.room.cars[0].ai.is_some());
    assert_eq!(r.room.cars.len(), AI_TRAFFIC + PARKED_CARS + 1);
}

#[test]
fn a_wreck_gets_a_new_life_on_a_lane_once_nobody_is_near() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    r.tick(2);
    let id = (AI_TRAFFIC + 3) as i32;
    let now = r.room.now;
    {
        let c = r.room.car_mut(id).unwrap();
        c.state = 2;
        c.wreck_until = now + 1000.0;
    }
    r.tick(20);
    assert_eq!(r.room.car(id).unwrap().state, 2, "still smouldering");
    r.tick(30);
    let c = r.room.car(id).unwrap();
    assert_eq!((c.state, c.driver), (0, NPC_DRIVER), "back as traffic");
    assert!(c.ai.is_some());
}

#[test]
fn abandoned_cars_are_recycled_into_traffic_when_the_streets_run_thin() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    r.tick(2);
    // two traffic cars are gone (taken), so the road wants another
    r.room.cars[0].ai = None;
    r.room.cars[0].driver = NOBODY;
    r.room.cars[0].x = 10.0;
    r.room.cars[1].ai = None;
    r.room.cars[1].driver = NOBODY;
    let id = (AI_TRAFFIC + 5) as i32;
    r.room.car_mut(id).unwrap().idle_since = r.room.now - 30_000.0;
    r.tick(3);
    assert!(r.room.car(id).unwrap().ai.is_some() || r.room.cars[0].ai.is_some(), "an abandoned car goes back on the road");
}

#[test]
fn a_car_flung_into_a_lamp_post_knocks_it_over_and_a_new_round_stands_it_up() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    r.tick(1);
    let town = r.room.town.clone();
    let id = (AI_TRAFFIC + 1) as i32;
    // drive a free car at 22 m/s into posts until one goes over (a post may stand behind a kerb: try a few)
    let mut knocked = None;
    'posts: for (pi, pole) in town.city.poles.iter().enumerate().take(20) {
        for (dx, dz) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            {
                let c = r.room.car_mut(id).unwrap();
                c.x = pole.x - dx * 6.0;
                c.z = pole.z - dz * 6.0;
                c.y = 0.0;
                c.vx = dx * 22.0;
                c.vz = dz * 22.0;
                c.yaw = f64::atan2(dx, dz);
                c.vy = 0.0;
            }
            r.room.poles.down.clear();
            for _ in 0..30 {
                r.room.free_body(id as usize - 1, DT);
            }
            if r.room.poles.down.contains_key(&(pi as u32)) {
                knocked = Some(pi as u32);
                break 'posts;
            }
        }
    }
    let first = knocked.expect("a speeding car knocks a lamp post over");
    assert!(r.room.pole_down(first));
    r.room.publish();
    assert!(r.room.poles_st.get(pole_eid(first as i32)).is_some());
    // already down: a second knock keeps the first fall
    let fall = r.room.poles.down[&first];
    r.room.poles_knock(first, (fall + 40) & 255);
    assert_eq!(r.room.poles.down[&first], fall);
    r.room.reset_world();
    assert!(r.room.poles.down.is_empty());
    assert!(r.room.poles_st.get(pole_eid(first as i32)).is_none());
}

// ---------------------------------------------------------------- townsfolk
#[test]
fn townsfolk_stroll_the_sidewalks_and_stay_on_the_map() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    let start: Vec<(f64, f64)> = r.room.npcs.iter().map(|n| (n.x, n.z)).collect();
    r.tick(200);
    let moved = r.room.npcs.iter().zip(&start).filter(|(n, s)| (n.x - s.0).hypot(n.z - s.1) > 3.0).count();
    assert!(moved >= NPC_COUNT / 2, "{moved}");
    for n in &r.room.npcs {
        assert!(n.x.abs() < MAP_HALF && n.z.abs() < MAP_HALF && n.x.is_finite());
        assert!(n.state <= npc_state::HIDDEN);
    }
    assert!(r.room.npcs.iter().filter(|n| n.state == npc_state::WALK).count() > NPC_COUNT - 4);
}

#[test]
fn a_scare_makes_everyone_nearby_run_for_a_few_seconds_then_calm_down() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    r.tick(2);
    let (x, z) = (r.room.npcs[0].x, r.room.npcs[0].z);
    r.room.peds_scare(x, z, 5.0);
    assert_eq!(r.room.npcs[0].state, npc_state::FLEE);
    assert!(r.room.npcs[0].brain.until > r.room.now + 5000.0 - 1.0);
    r.tick(1);
    let speed = r.room.npcs[0].vx.hypot(r.room.npcs[0].vz);
    assert!((speed - NPC_RUN_SPEED).abs() < 1e-6, "{speed}");
    r.tick(300);
    assert_eq!(r.room.npcs[0].state, npc_state::WALK);
}

#[test]
fn a_launched_townsperson_flies_lies_knocked_out_and_comes_back_later() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    r.tick(2);
    r.room.peds_launch(0, 4.0, 8.0, 0.0);
    assert_eq!(r.room.npcs[0].state, npc_state::FLYING);
    assert!(r.tick_until(200, |r| r.npcs[0].state == npc_state::KO), "lands");
    assert_eq!(r.room.npcs[0].y, r.room.town.ground_height(r.room.npcs[0].x, r.room.npcs[0].z, 5.0));
    assert!(r.tick_until(400, |r| r.npcs[0].state == npc_state::HIDDEN), "gone after a while");
    assert!(r.tick_until(200, |r| r.npcs[0].state == npc_state::WALK), "and back on a sidewalk");
}

#[test]
fn townsfolk_caught_in_the_fumes_flee_and_vanish_after_eight_seconds() {
    let mut r = live(2);
    r.room.skip_zone(70_000.0);
    r.tick(1);
    let z = r.room.round.zs;
    // out past the edge
    let a = (0..16).map(|k| f64::from(k) * std::f64::consts::TAU / 16.0).find(|a| (z.x + a.cos() * (z.r + 20.0)).abs() < 150.0 && (z.z + a.sin() * (z.r + 20.0)).abs() < 150.0).unwrap();
    let (x, zz) = (z.x + a.cos() * (z.r + 20.0), z.z + a.sin() * (z.r + 20.0));
    r.room.npcs[0].x = x;
    r.room.npcs[0].z = zz;
    r.room.npcs[0].state = npc_state::WALK;
    r.tick(1);
    assert_eq!(r.room.npcs[0].state, npc_state::FLEE, "run for the middle");
    // held in place: they're gone after 8 s
    for _ in 0..(9 * 30) {
        let n = &mut r.room.npcs[0];
        n.x = x;
        n.z = zz;
        if n.state == npc_state::HIDDEN {
            break;
        }
        r.tick(1);
    }
    assert_eq!(r.room.npcs[0].state, npc_state::HIDDEN);
}

#[test]
fn the_ai_driver_of_a_stolen_car_tumbles_out() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, PARK_X, PARK_Z);
    r.tick(1);
    r.room.npcs[4].state = npc_state::HIDDEN;
    let (cx, cz) = (r.room.cars[0].x, r.room.cars[0].z);
    r.room.peds_eject_driver(1);
    let n = &r.room.npcs[4];
    assert_eq!(n.state, npc_state::FLYING);
    assert!((n.x - cx).hypot(n.z - cz) < 2.5);
    // nobody hidden to spare: nobody tumbles
    let mut r = Rig::warmup();
    r.join(1);
    for n in r.room.npcs.iter_mut() {
        n.state = npc_state::WALK;
    }
    r.room.peds_eject_driver(1);
    assert!(r.room.npcs.iter().all(|n| n.state == npc_state::WALK));
}

// ---------------------------------------------------------------- trash cans
#[test]
fn a_hit_can_loses_its_lid_for_fifteen_seconds_and_nobody_can_hide_in_it() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    assert!(!r.room.bin_lid_off(3));
    assert_eq!(r.room.bins_hit(3, 1, 1.0, 0.0), NOBODY);
    assert!(r.room.bin_lid_off(3));
    r.room.publish();
    assert!(r.room.bins_st.get(bin_eid(3)).unwrap().lid_off);
    // hitting an open, empty can only clangs
    r.host.clear();
    r.room.bins_hit(3, 1, 1.0, 0.0);
    assert!(r.msgs().is_empty());
    r.advance(BIN_LID_MS - 100.0);
    r.room.bins_step();
    assert!(r.room.bin_lid_off(3));
    r.advance(200.0);
    r.room.bins_step();
    assert!(!r.room.bin_lid_off(3), "lid back on");
}

#[test]
fn trying_a_can_somebody_hides_in_tells_both_of_you() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.tick(1);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::HIDDEN;
        p.motion.veh = 4;
    }
    assert_eq!(r.room.bin_occupant(4), 2);
    r.room.bins_knock(4, 1);
    assert!(r.host.received(1).contains(&ServerMsg::Taken { c: 4 }));
    assert!(r.host.received(2).contains(&ServerMsg::Knock { c: 4 }));
    // your own can is no business of anyone's
    r.host.clear();
    r.room.bins_knock(4, 2);
    assert!(r.msgs().is_empty());
    assert_eq!(r.room.bin_occupant(5), NOBODY);
}

#[test]
fn a_car_ploughing_into_cans_knocks_the_lids_off() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    let b = r.room.town.city.bins[2];
    r.room.bins_ram(b.x, b.z, 0.0, 1.0, 1.9, NOBODY);
    assert!(r.room.bin_lid_off(2));
    r.room.bins_reset();
    assert!(!r.room.bin_lid_off(2));
}

#[test]
fn getting_hurt_in_a_can_hops_you_out_unhurt_by_the_can_and_a_hit_pops_you_dazed() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.tick(1);
    let b = r.room.town.city.bins[1];
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::HIDDEN;
        p.motion.veh = 1;
        p.motion.x = b.x;
        p.motion.z = b.z;
    }
    r.room.bins_hit(1, 2, 1.0, 0.0);
    assert_eq!(r.motion(1).mode, mode::KNOCKED);
    assert_eq!(r.motion(1).vy, BIN_POP_UP);
    assert_eq!(r.motion(1).timer, ticks(BIN_POP_DAZE));
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::HIDDEN;
        p.motion.veh = 1;
    }
    r.room.damage_player(1, 10.0, Some(2), "zone", -1);
    assert_eq!(r.motion(1).mode, mode::FOOT, "the fumes hop you out");
    assert_eq!(r.room.players[&1].hp, 90);
}

// ---------------------------------------------------------------- sewer
#[test]
fn a_manhole_lid_stays_off_for_eight_seconds_and_is_synced_while_open() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    r.room.sewers_open(4, 1.0);
    assert!(r.room.sewer_is_open(4));
    r.room.publish();
    assert!(r.room.holes_st.get(hole_eid(4)).is_some());
    r.advance(MANHOLE_OPEN_MS - 100.0);
    r.room.sewers_step();
    assert!(r.room.sewer_is_open(4));
    r.advance(200.0);
    r.room.sewers_step();
    assert!(!r.room.sewer_is_open(4));
    assert!(r.room.holes_st.get(hole_eid(4)).is_none());
    // a manhole that doesn't exist opens nothing
    r.room.sewers_open(9999, 0.0);
    assert!(r.room.sewers.open.is_empty());
}

#[test]
fn diving_climbing_and_scurrying_make_noise_for_those_nearby_only() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let m = r.room.town.sewer.manholes[0].clone();
    r.place(1, m.x + 5.0, m.z);
    r.place(2, m.x, m.z + 4.0);
    r.tick(1);
    r.refresh();
    r.room.sewers_on_dive(2, 0);
    assert!(r.host.received(1).contains(&ServerMsg::Manhole { m: 0, s: 2, e: 0 }));
    assert!(!r.host.received(2).contains(&ServerMsg::Manhole { m: 0, s: 2, e: 0 }), "their client did it");
    r.host.clear();
    r.room.sewers_rattle(2, &[0, 1]);
    assert!(r.host.received(1).contains(&ServerMsg::Manhole { m: 0, s: -1, e: 2 }), "the secret has no name on it");
    r.host.clear();
    r.room.players.get_mut(&2).unwrap().motion.vx = 1.0;
    r.room.sewers_on_climb(2, 0);
    assert!(r.room.sewer_is_open(0));
    assert!(r.host.received(1).iter().any(|m| matches!(m, ServerMsg::Manhole { m: 0, s: 2, e: 1 })));
}

#[test]
fn a_stink_bomb_gasses_out_whoever_is_under_a_nearby_manhole() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let m = r.room.town.sewer.manholes[3].clone();
    r.place(1, m.x + 20.0, m.z);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::SEWER;
        p.motion.lz = 3.0;
        p.motion.x = m.x;
        p.motion.z = m.z;
        p.motion.vx = 0.0;
    }
    r.room.sewers_blast(m.x + 1.0, m.z, 1);
    assert_eq!(r.motion(2).mode, mode::KNOCKED);
    assert_eq!(r.motion(2).timer, ticks(0.8));
    assert!(r.room.sewer_is_open(3));
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "p1 gassed p2 out of the sewer!")));
    // someone off down a pipe is out of reach of the blast
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::SEWER;
        p.motion.vx = 2.0;
    }
    r.room.sewers_blast(m.x, m.z, 1);
    assert_eq!(r.motion(2).mode, mode::SEWER);
}

#[test]
fn the_sewer_floods_for_the_showdown_and_washes_everyone_out() {
    let mut r = live(3);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::SEWER;
        p.motion.lz = 1.0;
    }
    assert!(!r.room.is_flooded());
    // down to two with more than two having entered: the showdown
    r.room.damage_player(3, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert!(r.room.is_flooded());
    r.host.clear();
    r.tick(1);
    assert_eq!(r.motion(2).mode, mode::FOOT, "washed out");
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "The sewer is flooding!")));
}

#[test]
fn a_breathless_raccoon_down_there_coughs_through_its_manhole() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let m = r.room.town.sewer.manholes[2].clone();
    r.place(1, m.x + 5.0, m.z);
    r.tick(1);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::SEWER;
        p.motion.lz = 2.0;
        p.motion.x = m.x;
        p.motion.z = m.z;
        p.motion.stench = trash_panda::sim::step::SEWER_AIR - 20;
    }
    r.refresh();
    r.room.sewers_step();
    assert!(r.host.received(1).contains(&ServerMsg::Manhole { m: 2, s: -1, e: 3 }));
    r.host.clear();
    r.room.sewers_step();
    assert!(r.msgs().is_empty(), "every {SEWER_COUGH_MS} ms");
}

#[test]
fn a_round_reset_puts_every_lid_back_on() {
    let mut r = Rig::warmup();
    r.join(1);
    r.room.sewers_open(1, 0.0);
    r.room.bins_hit(0, NOBODY, 1.0, 0.0);
    r.room.publish();
    r.room.reset_world();
    assert!(r.room.sewers.open.is_empty() && !r.room.bin_lid_off(0));
    assert!(r.room.holes_st.get(hole_eid(1)).is_none());
}

// ---------------------------------------------------------------- loose loot
#[test]
fn a_gull_snatches_a_can_empty_carries_it_drops_it_and_someone_grabs_it_once() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    let key = 3u32;
    let kind = r.room.pickups[&key].kind;
    r.room.loot_snatch(1, key);
    assert!(!r.room.pickups[&key].active, "the can is empty until it refills");
    let loose = r.room.loot_carried(1).expect("carrying");
    assert!(loose >= trash_panda::state::model::LOOSE_KEY0);
    assert_eq!(r.room.pickups[&loose].kind, kind);
    assert!(r.room.pickups[&loose].loose && !r.room.pickups[&loose].active);
    // carried loot never goes stale
    assert!(r.room.loot.gone_at[&loose].is_infinite());
    let (gx, gz) = (r.room.pickups[&key].x, r.room.pickups[&key].z);
    r.room.loot_drop(1, GrenadeLike { x: gx, y: 6.0, z: gz, vx: 0.0, vy: 0.0, vz: 0.0 });
    assert_eq!(r.room.loot_carried(1), None);
    let pk = r.room.pickups[&loose].clone();
    assert!(pk.at > r.room.now, "it falls for a moment first");
    assert!(!pk.active);
    r.advance(pk.at - r.room.now + 50.0);
    r.room.loot_step();
    assert!(r.room.pickups[&loose].active, "landed: free to take");
    // taken: gone a moment after
    r.room.loot_take(loose);
    assert!(!r.room.pickups[&loose].active);
    r.room.loot_step();
    assert!(r.room.pickups.contains_key(&loose));
    r.advance(1100.0);
    r.room.loot_step();
    assert!(!r.room.pickups.contains_key(&loose), "never comes back");
    r.room.publish();
    assert!(r.room.pickups_st.get(pickup_eid(loose as i32)).is_none());
    // the can refills later
    r.advance(PICKUP_RESPAWN_MS + 1.0);
    r.tick(1);
    assert!(r.room.pickups[&key].active);
}

#[test]
fn loose_loot_left_lying_goes_stale_and_loot_landing_in_the_fumes_is_gone() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    let a = r.room.loot_add(3, (0.0, 1.0, 0.0), (5.0, 0.0, 5.0), r.room.now + 100.0, NOBODY);
    r.advance(200.0);
    r.room.loot_step();
    assert!(r.room.pickups[&a].active);
    r.advance(LOOSE_TTL_MS);
    r.room.loot_step();
    assert!(!r.room.pickups.contains_key(&a), "lying about too long");
    // loot reset
    let b = r.room.loot_add(3, (0.0, 1.0, 0.0), (5.0, 0.0, 5.0), 0.0, NOBODY);
    r.room.loot_reset();
    assert!(!r.room.pickups.contains_key(&b));
    assert!(r.room.pickups.contains_key(&0), "the cans stay");
}

#[test]
fn cans_dont_refill_in_the_fumes_and_the_fumes_empty_the_ones_they_reach() {
    let mut r = live(2);
    r.room.skip_zone(200_000.0);
    r.tick(2);
    let z = r.room.round.zs;
    let outside: Vec<u32> = r.room.pickups.iter().filter(|(_, p)| !p.loose && (p.x - z.x).hypot(p.z - z.z) > z.r + 5.0).map(|(k, _)| *k).collect();
    assert!(!outside.is_empty());
    assert!(outside.iter().all(|k| !r.room.pickups[k].active), "emptied by the fumes");
    r.advance(PICKUP_RESPAWN_MS * 3.0);
    r.tick(2);
    assert!(outside.iter().all(|k| !r.room.pickups[k].active), "and they stay empty");
}

// ---------------------------------------------------------------- gulls
fn knocked_out_gull() -> Rig {
    let mut r = live(3);
    r.room.damage_player(3, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert_eq!(r.room.info(3).unwrap().status, player_status::OUT);
    r
}

#[test]
fn a_knocked_out_raccoon_hatches_as_a_gull_after_the_tombstone_moment() {
    let mut r = knocked_out_gull();
    let (dx, dz) = (r.motion(3).x, r.motion(3).z);
    assert_eq!(r.motion(3).mode, mode::DEAD);
    r.host.clear();
    r.advance(GULL_HATCH_MS - 500.0);
    r.tick(1);
    assert_eq!(r.motion(3).mode, mode::DEAD, "not yet");
    r.advance(600.0);
    r.tick(1);
    let s = r.motion(3);
    assert_eq!(s.mode, mode::GULL);
    assert!((s.x - dx).hypot(s.z - dz) < 1.0, "out of its tombstone");
    assert!(s.y > 1.0);
    assert!(r.host.received(3).iter().any(|m| matches!(m, ServerMsg::Gull { s: 3, .. })), "its own client hears of it");
    assert!(r.room.gulls.hatch_at.get(&3).is_none());
    assert_eq!(r.room.round.alive, 2, "a gull counts for nothing");
}

#[test]
fn droppings_splat_on_the_living_score_for_the_gull_and_slide_off_a_just_pooped_one() {
    let mut r = live(3);
    only(&mut r, &[]);
    r.place(1, -60.0, -60.0);
    r.place(2, 100.0, 100.0);
    // 3 is out, hovering above 1
    r.room.damage_player(3, 999.0, Some(2), "x", -1);
    r.tick(1);
    {
        let p = r.room.players.get_mut(&3).unwrap();
        p.motion.mode = mode::GULL;
    }
    r.refresh();
    let score = r.room.info(3).unwrap().score;
    let s1 = r.motion(1);
    r.room.gulls_poop(3, GrenadeLike { x: s1.x, y: s1.y + 1.0, z: s1.z, vx: 0.0, vy: 0.0, vz: 0.0 });
    r.tick(1);
    let hits: Vec<ServerMsg> = r.msgs().into_iter().filter(|m| matches!(m, ServerMsg::Pooped { .. })).collect();
    assert!(hits.iter().any(|m| matches!(m, ServerMsg::Pooped { v: 1, b: 3, h: true, .. })), "{hits:?}");
    assert_eq!(r.room.info(3).unwrap().score, score + 10);
    assert!(r.room.gulls.drops.is_empty());
    // again straight away: it slides off, no score
    r.host.clear();
    let s1 = r.motion(1);
    r.room.gulls_poop(3, GrenadeLike { x: s1.x, y: s1.y + 1.0, z: s1.z, vx: 0.0, vy: 0.0, vz: 0.0 });
    r.tick(1);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Pooped { v: 1, h: false, .. })));
    assert_eq!(r.room.info(3).unwrap().score, score + 10);
}

#[test]
fn a_gull_scores_for_at_most_eight_fresh_splats_a_round() {
    let mut r = live(3);
    r.place(1, -60.0, -60.0);
    r.room.damage_player(3, 999.0, Some(2), "x", -1);
    r.tick(1);
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::GULL;
    let score = r.room.info(3).unwrap().score;
    for _ in 0..12 {
        r.room.gulls.immune_until.clear();
        let s1 = r.motion(1);
        r.room.gulls_poop(3, GrenadeLike { x: s1.x, y: s1.y + 1.0, z: s1.z, vx: 0.0, vy: 0.0, vz: 0.0 });
        r.tick(1);
        r.room.players.get_mut(&1).unwrap().hp = 100;
    }
    assert_eq!(r.room.info(3).unwrap().score, score + 80);
}

#[test]
fn a_dropping_that_misses_lands_and_is_forgotten_and_the_dead_are_not_targets() {
    let mut r = live(3);
    r.room.damage_player(3, 999.0, Some(2), "x", -1);
    r.tick(1);
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::GULL;
    r.room.gulls_poop(3, GrenadeLike { x: 0.0, y: 20.0, z: 0.0, vx: 0.0, vy: 0.0, vz: 0.0 });
    assert_eq!(r.room.gulls.drops.len(), 1);
    r.tick(150);
    assert!(r.room.gulls.drops.is_empty());
    // your own droppings don't hit you
    r.room.gulls_poop(3, GrenadeLike { x: r.motion(3).x, y: r.motion(3).y - 0.2, z: r.motion(3).z, vx: 0.0, vy: 0.0, vz: 0.0 });
    r.tick(60);
    assert_eq!(r.count(|m| matches!(m, ServerMsg::Pooped { v: 3, .. })), 0);
}

#[test]
fn a_shooed_gull_drops_its_loot_and_tumbles() {
    let mut r = knocked_out_gull();
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::GULL;
    r.room.players.get_mut(&3).unwrap().motion.y = 5.0;
    r.room.loot_snatch(3, 2);
    assert!(r.room.loot_carried(3).is_some());
    r.host.clear();
    r.room.gulls_shoo(3, 1, 1.0, 0.0);
    assert_eq!(r.room.loot_carried(3), None, "it lets go");
    assert!(r.motion(3).timer > 0 && r.motion(3).vx > 5.0);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Shoo { s: 3, b: 1 })));
    // and while tumbling a second shoo does nothing new
    r.host.clear();
    r.room.gulls_shoo(3, 1, 1.0, 0.0);
    assert!(r.msgs().is_empty());
}

#[test]
fn landing_and_taking_off_again_with_v_is_no_teleport() {
    let mut r = knocked_out_gull();
    r.advance(GULL_HATCH_MS + 100.0);
    r.tick(1);
    assert_eq!(r.motion(3).mode, mode::GULL);
    let p = r.motion(3);
    r.room.players.get_mut(&3).unwrap().motion.cd = 7;
    r.advance(2000.0);
    assert!(r.room.gulls_toggle(3, false));
    assert_eq!(r.motion(3).mode, mode::DEAD, "landed: parked off the map like any spectator");
    assert!((r.motion(3).x - PARK_X).abs() < 1.0);
    assert!(r.room.gulls_wants_to_watch(3));
    r.advance(2000.0);
    assert!(r.room.gulls_toggle(3, true));
    r.advance(100.0);
    r.tick(2);
    let q = r.motion(3);
    assert_eq!(q.mode, mode::GULL);
    assert!((q.x - p.x).hypot(q.z - p.z) < 3.0, "from where it landed");
    assert_eq!(q.cd, 7, "its dropping isn't a moment readier");
}

#[test]
fn a_late_joiner_hatches_over_whoever_they_watch_never_over_a_hider() {
    let mut r = live(2);
    r.join(3);
    r.place(1, -80.0, -80.0);
    r.room.spectate(3, 1);
    r.advance(1300.0);
    r.tick(1);
    let s = r.motion(3);
    assert_eq!(s.mode, mode::GULL);
    assert!((s.x + 80.0).hypot(s.z + 80.0) < 12.0 && s.y > 10.0, "{s:?}");
    // watching a hider: over the middle of the circle instead
    let mut r = live(2);
    r.join(3);
    r.place(1, -80.0, -80.0);
    r.room.players.get_mut(&1).unwrap().motion.mode = mode::HIDDEN;
    r.room.players.get_mut(&1).unwrap().motion.veh = 0;
    r.room.spectate(3, 1);
    r.advance(1300.0);
    r.tick(1);
    let (zx, zz) = (r.room.round.zs.x, r.room.round.zs.z);
    let s = r.motion(3);
    assert_eq!(s.mode, mode::GULL);
    assert!((s.x - zx).hypot(s.z - zz) < 1.0, "over the circle's middle, not over the hider");
}

// ---------------------------------------------------------------- Garbage Day
#[test]
fn garbage_day_sets_off_a_truck_that_brings_a_golden_dumpster_and_bursts_into_loot() {
    let mut r = live(2);
    only(&mut r, &[]);
    r.host.clear();
    r.room.garbage_start_now();
    assert_eq!(r.room.garbage.phase, garbage_phase::COMING, "a stop was found inside the next circle");
    let t = r.room.cars.iter().find(|c| c.truck).unwrap().clone();
    assert_eq!((t.driver, t.state, t.home, t.siren), (NPC_DRIVER, 0, false, true));
    assert!(t.x.abs().max(t.z.abs()) <= MAP_HALF, "starts at the map's edge");
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text.starts_with("GARBAGE DAY!"))));
    assert!(r.room.garbage_crate().is_none(), "no dumpster yet");
    let (gx, gz) = (r.room.garbage.x, r.room.garbage.z);
    assert!(gx != 0.0 || gz != 0.0, "its spot is announced for the minimap");
    // someone watches from a safe distance (the beep is a local event)
    r.place(1, gx + 25.0, gz + 25.0);
    r.room.interest_update(1);
    // drive in
    let mut phases = vec![garbage_phase::COMING];
    for _ in 0..(120 * 30) {
        for id in [1, 2] {
            r.room.players.get_mut(&id).unwrap().hp = 100;
        }
        r.room.round.zone.stage = 0;
        r.tick(1);
        let p = r.room.garbage.phase;
        if *phases.last().unwrap() != p {
            phases.push(p);
        }
        if p == garbage_phase::OPEN {
            break;
        }
        // keep the round going and the fumes away
        r.room.round.zone.shrink_at = r.room.now + 100_000.0;
        r.room.round.zone.done_at = r.room.now + 130_000.0;
    }
    assert_eq!(phases, vec![garbage_phase::COMING, garbage_phase::LOWERING, garbage_phase::LOCKED, garbage_phase::OPEN], "{phases:?}");
    let crate_ = r.room.garbage_crate().expect("solid once down");
    assert_eq!(crate_.id, trash_panda::sim::step::CRATE_ID);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Garbage { e: 0 })), "the truck beeped");
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "The golden dumpster burst open!")));
    let loose = r.room.pickups.values().filter(|p| p.loose).count();
    assert_eq!(loose, GARBAGE_LOOT.len(), "a fountain of loot");
    // the truck drives off and parks again
    assert!(r.tick_until(60 * 30, |r| r.cars.iter().find(|c| c.truck).unwrap().home), "the truck leaves");
}

#[test]
fn the_dumpster_is_a_solid_box_cars_are_pushed_out_of_and_traffic_waits_behind() {
    let mut r = live(2);
    r.room.garbage.phase = garbage_phase::LOCKED;
    r.room.garbage.x = -30.0;
    r.room.garbage.z = 10.0;
    r.room.garbage.yaw = 0.0;
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = -30.0;
        c.z = 10.0;
        c.y = 0.0;
        c.yaw = 0.0;
        c.vx = 0.0;
        c.vz = 0.0;
    }
    r.room.garbage_push_out(id as usize - 1);
    let c = r.room.car(id).unwrap();
    assert!((c.x + 30.0).hypot(c.z - 10.0) > 0.4, "shoved out of it");
    // 3.5 m in front of a car, it is in the way
    assert!(r.room.garbage_in_the_way(-30.0 - 4.0, 10.0, std::f64::consts::FRAC_PI_2, 1.9));
    assert!(!r.room.garbage_in_the_way(-30.0 - 4.0, 10.0, -std::f64::consts::FRAC_PI_2, 1.9));
    r.room.garbage_reset();
    assert!(r.room.garbage_crate().is_none());
    assert!(!r.room.garbage_in_the_way(-34.0, 10.0, std::f64::consts::FRAC_PI_2, 1.9));
}

#[test]
fn a_stolen_garbage_truck_tips_the_dumpster_off_right_there() {
    let mut r = live(2);
    only(&mut r, &[]);
    r.room.garbage_start_now();
    assert_eq!(r.room.garbage.phase, garbage_phase::COMING);
    r.tick(60);
    let tid = r.room.garbage.truck;
    r.room.car_mut(tid).unwrap().driver = 1; // someone took the wheel
    r.room.round.zone.shrink_at = r.room.now + 100_000.0;
    r.room.round.zone.done_at = r.room.now + 130_000.0;
    r.tick(1);
    assert_eq!(r.room.garbage.phase, garbage_phase::LOWERING);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "The golden dumpster fell off the truck!")));
    let t = r.room.car(tid).unwrap();
    assert!((r.room.garbage.x - t.x).hypot(r.room.garbage.z - t.z) < 6.0, "next to where it was");
}

#[test]
fn garbage_day_waits_for_its_time_in_the_round_and_each_round_resets_it() {
    let mut r = live(2);
    assert!(r.room.garbage.start_at > r.room.round.go_at);
    assert!((r.room.garbage.start_at - (r.room.round.go_at + GARBAGE_AT_S * 1000.0 / r.room.round.pace)).abs() < 1.0);
    r.room.round.zone.shrink_at = 1e12;
    r.room.round.zone.done_at = 1e12 + 1.0;
    r.advance(GARBAGE_AT_S * 1000.0 / r.room.round.pace + 100.0);
    for id in [1, 2] {
        r.room.players.get_mut(&id).unwrap().hp = 100;
    }
    r.tick(1);
    assert_eq!(r.room.garbage.phase, garbage_phase::COMING, "on its own, ten seconds in");
    r.room.garbage_reset();
    assert_eq!(r.room.garbage.phase, garbage_phase::NONE);
    assert!(r.room.cars.iter().find(|c| c.truck).unwrap().home);
    assert_eq!(r.room.garbage.start_at, 0.0);
    r.room.garbage_start_now();
    r.room.garbage_start_now();
    assert_eq!(r.room.garbage.phase, garbage_phase::COMING, "starting twice changes nothing");
}

#[test]
fn whoever_rides_or_drives_the_truck_is_put_off_when_it_goes_home() {
    let mut r = live(2);
    let tid = r.room.garbage.truck;
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::ROOF;
        p.motion.veh = tid;
    }
    let life = r.room.players[&1].life;
    r.room.garbage_reset();
    assert_eq!(r.motion(1).mode, mode::FOOT);
    assert_eq!(r.motion(1).veh, -1);
    assert_ne!(r.room.players[&1].life, life, "the client resets its prediction");
}
