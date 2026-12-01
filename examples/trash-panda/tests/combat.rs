//! Hitscan, punches, damage, explosions, run-overs and car collisions, with lag compensation.
mod common;
use common::*;
use engine_sdk::Client;
use trash_panda::state::ids::*;
use trash_panda::state::model::GrenadeRt;
use trash_panda::room::msg::ServerMsg;
use trash_panda::sim::consts::*;
use trash_panda::sim::step::GrenadeLike;

/// An open stretch of street: (x, z, yaw) with `len` m of clear line of sight at shooting height.
fn open_lane(r: &Rig, len: f64) -> (f64, f64, f64) {
    let town = &r.room.town;
    for n in &town.city.nav {
        for k in 0..8 {
            let yaw = f64::from(k) * std::f64::consts::FRAC_PI_4;
            let (dx, dz) = (yaw.sin(), yaw.cos());
            let clear = |h: f64| town.ray_static([n.x, h, n.z], [dx, 0.0, dz], len) >= len - 1e-9;
            if clear(0.5) && clear(1.0) && clear(1.8) && (n.x + dx * len).abs() < 150.0 && (n.z + dz * len).abs() < 150.0 && town.ground_height(n.x, n.z, 0.0).abs() < 0.01 {
                return (n.x, n.z, yaw);
            }
        }
    }
    panic!("no open lane");
}

/// Two raccoons in a warmup, `gap` m apart along an open lane: 1 shoots toward 2.
fn duel(gap: f64) -> (Rig, f64) {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.room.round.opts.enabled = false;
    let (x, z, yaw) = open_lane(&r, gap + 10.0);
    // keep the townsfolk out of the line of fire
    for n in r.room.npcs.iter_mut() {
        n.state = npc_state::HIDDEN;
        n.brain.until = 1e12;
    }
    r.place(1, x, z);
    r.place(2, x + yaw.sin() * gap, z + yaw.cos() * gap);
    for id in [1, 2] {
        r.room.players.get_mut(&id).unwrap().motion.yaw = yaw;
    }
    r.tick(1);
    r.place(1, x, z);
    r.place(2, x + yaw.sin() * gap, z + yaw.cos() * gap);
    r.refresh();
    (r, yaw)
}

fn hp(r: &Rig, id: i32) -> i32 {
    r.room.players[&id].hp
}

#[test]
fn a_pistol_shot_hits_for_its_damage_tells_the_shooter_and_those_nearby() {
    let (mut r, yaw) = duel(12.0);
    r.room.fire(1, yaw, 0.0, false, 1000.0, 7);
    assert_eq!(hp(&r, 2), 100 - 22);
    let to1 = r.host.received(1);
    assert!(to1.contains(&ServerMsg::Hit { t: 7 }), "the shooter hears its hit: {to1:?}");
    let to2 = r.host.received(2);
    assert!(to2.iter().any(|m| matches!(m, ServerMsg::Shot { s: 1, weapon: 1, .. })), "the target sees the shot");
    assert!(!to1.iter().any(|m| matches!(m, ServerMsg::Shot { .. })), "not echoed to the shooter");
    assert!(!to2.contains(&ServerMsg::Hit { t: 7 }), "only the shooter gets the hit");
}

#[test]
fn the_shot_message_carries_the_aim_for_everyone_to_trace() {
    let (mut r, yaw) = duel(12.0);
    r.room.fire(1, yaw, 0.1, false, 1000.0, 3);
    let shot = r.host.received(2).into_iter().find_map(|m| if let ServerMsg::Shot { ox, oz, yaw: y, pitch, .. } = m { Some((ox, oz, y, pitch)) } else { None }).unwrap();
    let s = r.motion(1);
    assert_eq!(shot.0, (s.x * 100.0).round() as i32);
    assert_eq!(shot.1, (s.z * 100.0).round() as i32);
    assert!(((f64::from(shot.2) / 10000.0) - yaw).abs() < 1e-3);
    assert_eq!(shot.3, 1000);
}

#[test]
fn a_shot_off_target_misses_and_the_shooter_hears_nothing() {
    let (mut r, yaw) = duel(12.0);
    r.room.fire(1, yaw + std::f64::consts::FRAC_PI_2, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 100);
    assert!(!r.host.received(1).iter().any(|m| matches!(m, ServerMsg::Hit { .. })));
    // still audible to the world
    assert!(r.host.received(2).iter().any(|m| matches!(m, ServerMsg::Shot { .. })));
}

#[test]
fn the_shot_is_judged_where_the_shooter_saw_the_target_not_where_it_is() {
    let (mut r, yaw) = duel(12.0);
    // the target is in line now, but on the shooter's screen it was 6 m to the side
    let s2 = r.motion(2);
    r.host.script_rewind(2, 1, v3((s2.x + yaw.cos() * 6.0) as f32, 0.0, (s2.z - yaw.sin() * 6.0) as f32));
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 100, "it had already moved: a miss");
    assert!(r.host.0.borrow().rewind_queries.contains(&(2, 1)), "the rewind was asked about the target for the shooter");

    // and the other way round: off to the side now, but in line when the shooter fired
    let (mut r, yaw) = duel(12.0);
    let s = r.motion(2);
    r.place(2, s.x + yaw.cos() * 6.0, s.z - yaw.sin() * 6.0);
    r.room.interest_update(1);
    r.host.script_rewind(2, 1, v3(s.x as f32, 0.0, s.z as f32));
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 100 - 22, "a hit on what it saw");
}

#[test]
fn a_host_without_lag_compensation_falls_back_to_where_things_are() {
    let (mut r, yaw) = duel(12.0);
    r.host.0.borrow_mut().no_rewind = true;
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 78);
}

#[test]
fn poses_are_recorded_every_tick_for_players_cars_and_townsfolk() {
    let (mut r, _) = duel(12.0);
    r.host.0.borrow_mut().poses.clear();
    r.tick(1);
    let poses = r.host.0.borrow().poses.clone();
    assert!(poses.contains_key(&1) && poses.contains_key(&2));
    assert!(poses.contains_key(&car_eid(1)) && poses.contains_key(&npc_eid(0)));
    let (p, _) = poses[&1];
    assert!((f64::from(p.x) - r.motion(1).x).abs() < 1e-3);
}

#[test]
fn only_what_the_shooters_client_was_sent_can_be_hit() {
    let (mut r, yaw) = duel(12.0);
    r.room.view.hide(Client::new(1), 2);
    assert!(!r.visible(1, 2));
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 100, "a gun outreaches the interest radius; it must not reach what the client wasn't sent");
}

#[test]
fn drivers_hiders_and_sewer_dwellers_are_no_targets_for_a_bullet() {
    for m in [mode::DRIVING, mode::HIDDEN, mode::SEWER] {
        let (mut r, yaw) = duel(12.0);
        r.room.players.get_mut(&2).unwrap().motion.mode = m;
        r.room.players.get_mut(&2).unwrap().motion.veh = 3;
        r.room.view.show(Client::new(1), 2);
        r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
        assert_eq!(hp(&r, 2), 100, "mode {m}");
    }
}

#[test]
fn the_dead_cant_be_shot_and_you_cant_shoot_yourself() {
    let (mut r, yaw) = duel(12.0);
    r.room.players.get_mut(&2).unwrap().motion.mode = mode::DEAD;
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 100);
    assert_eq!(hp(&r, 1), 100);
}

#[test]
fn a_shotgun_blast_adds_up_its_pellets_and_knocks_you_down() {
    let (mut r, yaw) = duel(3.0);
    r.room.players.get_mut(&1).unwrap().motion.weapon = weapon::SHOTGUN;
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    let lost = 100 - hp(&r, 2);
    assert!(lost > 22 && lost <= 7 * 11, "close range: most pellets: {lost}");
    assert_eq!(r.motion(2).mode, mode::KNOCKED, "most of a blast in you knocks you off your feet");
    assert!(r.motion(2).timer > 0);
}

#[test]
fn a_single_pellet_only_nudges_a_raccoon_on_foot() {
    let (mut r, yaw) = duel(12.0);
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    let s = r.motion(2);
    assert_eq!(s.mode, mode::FOOT);
    assert!((s.vx * yaw.sin() + s.vz * yaw.cos() - WEAPONS[1].knockback).abs() < 1e-9, "pushed away from the shooter");
}

#[test]
fn the_paw_slap_hits_a_short_cone_knocks_down_and_lands_in_reach_only() {
    let (mut r, yaw) = duel(1.2);
    r.room.players.get_mut(&1).unwrap().motion.weapon = weapon::FISTS;
    r.room.fire(1, yaw, 0.0, false, 1000.0, 5);
    assert_eq!(hp(&r, 2), 100 - 18);
    assert_eq!(r.motion(2).mode, mode::KNOCKED);
    assert!((r.motion(2).vx - yaw.sin() * 7.0).abs() < 1e-9);
    assert!(r.host.received(1).contains(&ServerMsg::Hit { t: 5 }));
    assert!(r.host.received(2).iter().any(|m| matches!(m, ServerMsg::Punch { s: 1 })));
    // out of reach, and behind
    let (mut r, yaw) = duel(3.0);
    r.room.players.get_mut(&1).unwrap().motion.weapon = weapon::FISTS;
    r.room.fire(1, yaw, 0.0, false, 1000.0, 5);
    assert_eq!(hp(&r, 2), 100);
    r.room.fire(1, yaw + std::f64::consts::PI, 0.0, false, 1000.0, 6);
    assert_eq!(hp(&r, 2), 100);
}

#[test]
fn a_gull_is_shooed_by_a_shot_not_hurt() {
    let (mut r, yaw) = duel(12.0);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::GULL;
        p.motion.y = 1.0;
    }
    r.room.view.show(Client::new(1), 2);
    r.host.script_rewind(2, 1, v3(r.motion(2).x as f32, 1.0, r.motion(2).z as f32));
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(hp(&r, 2), 100, "nothing hurts a gull");
    assert!(r.motion(2).timer > 0, "it tumbles a moment");
    assert!(r.host.received(1).iter().any(|m| matches!(m, ServerMsg::Shoo { s: 2, b: 1 })));
}

#[test]
fn shooting_townsfolk_launches_them_pays_the_shooter_and_scares_the_street() {
    let (mut r, yaw) = duel(14.0);
    r.room.players.get_mut(&2).unwrap().motion.mode = mode::DEAD;
    let s = r.motion(1);
    {
        let n = &mut r.room.npcs[0];
        n.state = npc_state::WALK;
        n.x = s.x + yaw.sin() * 8.0;
        n.z = s.z + yaw.cos() * 8.0;
        n.y = 0.0;
    }
    let bystander = {
        let n = &mut r.room.npcs[1];
        n.state = npc_state::WALK;
        n.x = s.x - yaw.sin() * 10.0;
        n.z = s.z - yaw.cos() * 10.0;
        n.y = 0.0;
        1
    };
    r.refresh();
    let score = r.room.info(1).unwrap().score;
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert_eq!(r.room.npcs[0].state, npc_state::FLYING);
    assert_eq!(r.room.info(1).unwrap().score, score + 10);
    assert!(r.host.received(1).iter().any(|m| matches!(m, ServerMsg::Ko { pts: 10, .. })));
    assert_eq!(r.room.npcs[bystander].state, npc_state::FLEE, "the gunfire scared the neighbourhood");
}

#[test]
fn a_parked_car_takes_shot_damage_until_it_burns() {
    let (mut r, yaw) = duel(14.0);
    r.room.players.get_mut(&2).unwrap().motion.mode = mode::DEAD;
    let s = r.motion(1);
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = s.x + yaw.sin() * 8.0;
        c.z = s.z + yaw.cos() * 8.0;
        c.y = 0.0;
        c.yaw = yaw;
    }
    r.refresh();
    r.room.fire(1, yaw, 0.0, false, 1000.0, 1);
    assert!(r.room.car(id).unwrap().hp < CAR_MAX_HP);
    assert_eq!(r.room.car(id).unwrap().last_hit_by, 1);
    for _ in 0..8 {
        r.room.damage_car(id, 40.0, 1);
    }
    assert_eq!(r.room.car(id).unwrap().state, 1, "burning");
    assert_eq!(r.room.car(id).unwrap().hp, 0.0);
    // nothing more happens to a burning car
    r.room.damage_car(id, 50.0, 2);
    assert_eq!(r.room.car(id).unwrap().last_hit_by, 1);
}

#[test]
fn a_trash_can_in_the_line_of_fire_loses_its_lid_and_the_hider_pops_out() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let town = r.room.town.clone();
    // a can with 6 m of open ground in front of it
    let (bi, b, dir) = town
        .city
        .bins
        .iter()
        .enumerate()
        .find_map(|(i, b)| {
            (0..8).find_map(|k| {
                let a = f64::from(k) * std::f64::consts::FRAC_PI_4;
                let (dx, dz) = (a.sin(), a.cos());
                let ok = |h: f64| town.ray_static([b.x + dx * 0.7, h, b.z + dz * 0.7], [dx, 0.0, dz], 6.0) >= 6.0 - 1e-9;
                (b.y.abs() < 0.01 && ok(b.y + 0.5) && ok(b.y + 1.0)).then_some((i, *b, a))
            })
        })
        .unwrap();
    let (dx, dz) = (dir.sin(), dir.cos());
    r.place(1, b.x + dx * 6.0, b.z + dz * 6.0);
    // someone hides in it
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::HIDDEN;
        p.motion.veh = bi as i32;
        p.motion.x = b.x;
        p.motion.z = b.z;
    }
    r.room.interest_update(1);
    r.host.clear();
    r.room.fire(1, dir + std::f64::consts::PI, -0.0, false, 1000.0, 1);
    assert!(r.room.bin_lid_off(bi as i32), "the lid flew off");
    assert_eq!(r.motion(2).mode, mode::KNOCKED, "popped out, dazed");
    assert_eq!(hp(&r, 2), 100, "unhurt: the can took it");
    let m = r.msgs();
    assert!(m.iter().any(|m| matches!(m, ServerMsg::Bin { c, s: 2, b: 1, .. } if *c == bi as i32)));
    assert!(m.iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "p1 found p2 in a trash can!")));
}

// ---------------------------------------------------------------- explosions
#[test]
fn a_blast_hurts_by_distance_knocks_everyone_over_and_spares_hiders() {
    let mut r = Rig::warmup();
    for id in 1..=4 {
        r.join(id);
    }
    let (x, z, _) = open_lane(&r, 8.0);
    r.place(1, x + 1.0, z); // close
    r.place(2, x + 5.0, z); // far
    r.place(3, x, z); // hidden in a can
    r.place(4, x + 30.0, z); // out of range
    // hiding in a can well outside the blast (the can is what the blast would reach)
    let far = (0..r.room.town.city.bins.len()).max_by(|&a, &b| {
        let d = |i: usize| (r.room.town.city.bins[i].x - x).hypot(r.room.town.city.bins[i].z - z);
        d(a).total_cmp(&d(b))
    });
    r.room.players.get_mut(&3).unwrap().motion.mode = mode::HIDDEN;
    r.room.players.get_mut(&3).unwrap().motion.veh = far.unwrap() as i32;
    r.room.explode(x, 0.4, z, 6.5, 95.0, 4, false);
    assert!(hp(&r, 1) < hp(&r, 2) && hp(&r, 2) < 100, "{} {}", hp(&r, 1), hp(&r, 2));
    assert!(hp(&r, 1) <= 100 - 8, "at least 8");
    assert_eq!(r.motion(1).mode, mode::KNOCKED);
    assert_eq!(hp(&r, 3), 100, "the can took the blast");
    assert_eq!(hp(&r, 4), 100);
    assert!(r.host.received(4).iter().any(|m| matches!(m, ServerMsg::Boom { car: false, .. })), "heard 160 m around");
    // kills credit the owner
    r.room.explode(x, 0.4, z, 6.5, 999.0, 4, false);
    assert_eq!(r.room.info(4).unwrap().kills, 2, "1 and 2: the hider in its can survives the second blast too");
    assert_eq!(r.motion(3).mode, mode::HIDDEN);
}

#[test]
fn a_blast_scares_and_launches_townsfolk_and_pops_lids_in_its_radius() {
    let mut r = Rig::warmup();
    r.join(1);
    let b = r.room.town.city.bins[0];
    {
        let n = &mut r.room.npcs[0];
        n.state = npc_state::WALK;
        n.x = b.x + 2.0;
        n.z = b.z;
        n.y = 0.0;
    }
    {
        let n = &mut r.room.npcs[1];
        n.state = npc_state::WALK;
        n.x = b.x + 25.0;
        n.z = b.z;
    }
    r.room.explode(b.x, b.y + 0.4, b.z, 6.5, 95.0, 1, false);
    assert_eq!(r.room.npcs[0].state, npc_state::FLYING);
    assert_eq!(r.room.npcs[1].state, npc_state::FLEE, "30 m is scared, not launched");
    assert!(r.room.bin_lid_off(0));
}

#[test]
fn a_thrown_stink_bomb_flies_then_goes_off_after_its_fuse() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let (x, z, _) = open_lane(&r, 8.0);
    r.place(1, x - 40.0, z);
    r.place(2, x, z);
    r.room.interest_update(1);
    r.room.throw_grenade(1, GrenadeLike { x, y: 1.2, z, vx: 0.0, vy: 0.0, vz: 0.0 }, 9);
    assert_eq!(r.room.grenades.len(), 1);
    assert!(r.room.grenades_st.get(grenade_eid(1)).is_some());
    assert!(r.visible(1, grenade_eid(1)), "thrown into the views near it at once");
    assert_eq!(r.room.grenades[0].seq, 9);
    r.tick(20);
    assert_eq!(r.room.grenades.len(), 1, "still fusing at 0.7 s");
    r.tick(45);
    assert!(r.room.grenades.is_empty(), "gone off");
    assert!(r.room.grenades_st.get(grenade_eid(1)).is_none());
    assert!(hp(&r, 2) < 100, "it hurt the raccoon standing there");
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Boom { car: false, .. })));
}

#[test]
fn a_car_that_burns_goes_up_as_a_wreck_and_hurts_its_driver() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let (x, z, _) = open_lane(&r, 8.0);
    let id = (AI_TRAFFIC + 2) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = x;
        c.z = z;
        c.y = 0.0;
        c.driver = 2;
    }
    r.place(1, x + 30.0, z);
    {
        let p = r.room.players.get_mut(&2).unwrap();
        p.motion.mode = mode::DRIVING;
        p.motion.veh = id;
        p.motion.x = x;
        p.motion.z = z;
    }
    r.room.damage_car(id, 500.0, 1);
    assert_eq!(r.room.car(id).unwrap().state, 1);
    r.tick(60);
    assert_eq!(r.room.car(id).unwrap().state, 1, "2 s of fuse is not over yet at 2.0 s");
    r.tick(30);
    let c = r.room.car(id).unwrap();
    assert_eq!(c.state, 2, "a wreck");
    assert!(!c.siren && c.driver == NOBODY);
    assert!(c.wreck_until > r.room.now);
    assert!(hp(&r, 2) < 100, "70 to the driver, who was thrown out");
    assert_ne!(r.motion(2).mode, mode::DRIVING);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Boom { car: true, .. })));
    assert!(r.room.info(1).unwrap().score >= 25, "who set it alight is paid for the wreck (and what its blast did)");
}

// ---------------------------------------------------------------- collisions
#[test]
fn a_fast_car_runs_a_raccoon_over_and_the_feed_names_the_bumper() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    let (x, z, yaw) = open_lane(&r, 20.0);
    r.place(2, x + yaw.sin() * 4.0, z + yaw.cos() * 4.0);
    r.room.interest_update(2);
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = x;
        c.z = z;
        c.y = 0.0;
        c.yaw = yaw;
        c.vx = yaw.sin() * 14.0;
        c.vz = yaw.cos() * 14.0;
        c.driver = 1;
    }
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.motion.mode = mode::DRIVING;
        p.motion.veh = id;
        p.motion.x = x;
        p.motion.z = z;
    }
    // (a player-driven car does its own running over in its driver's step; the server's pass is for AI/free cars)
    r.room.car_mut(id).unwrap().driver = NOBODY;
    r.room.players.get_mut(&1).unwrap().motion.mode = mode::FOOT;
    // reach the victim: put the car right on them
    let v = r.motion(2);
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = v.x - yaw.sin() * 1.5;
        c.z = v.z - yaw.cos() * 1.5;
    }
    r.host.clear();
    r.room.step_collisions(DT);
    assert!(hp(&r, 2) < 100, "bumper damage {}", hp(&r, 2));
    assert_eq!(r.motion(2).mode, mode::KNOCKED);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Splat { s: 2, .. })), "flattened on screen");
}

#[test]
fn a_slow_car_just_touches() {
    let mut r = Rig::warmup();
    r.join(2);
    let (x, z, yaw) = open_lane(&r, 20.0);
    r.place(2, x, z);
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = x - yaw.sin() * 1.5;
        c.z = z - yaw.cos() * 1.5;
        c.y = 0.0;
        c.yaw = yaw;
        c.vx = yaw.sin() * 2.0;
        c.vz = yaw.cos() * 2.0;
    }
    r.room.step_collisions(DT);
    assert_eq!(hp(&r, 2), 100);
}

#[test]
fn a_runaway_car_sends_townsfolk_flying_and_everyone_nearby_sees_the_splat() {
    let mut r = Rig::warmup();
    r.join(1);
    let (x, z, yaw) = open_lane(&r, 20.0);
    r.place(1, x, z);
    r.room.interest_update(1);
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = x - yaw.sin() * 3.0;
        c.z = z - yaw.cos() * 3.0;
        c.y = 0.0;
        c.yaw = yaw;
        c.vx = yaw.sin() * 14.0;
        c.vz = yaw.cos() * 14.0;
    }
    {
        let n = &mut r.room.npcs[0];
        n.state = npc_state::WALK;
        n.x = x - yaw.sin() * 1.0;
        n.z = z - yaw.cos() * 1.0;
        n.y = 0.0;
    }
    r.host.clear();
    r.room.step_collisions(DT);
    assert_eq!(r.room.npcs[0].state, npc_state::FLYING);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Splat { n: 0, c, l, .. } if *c == id && l.len() == 6)));
}

#[test]
fn two_cars_shove_each_other_apart_and_a_hard_hit_is_a_crash() {
    let mut r = Rig::warmup();
    r.join(1);
    let (x, z, yaw) = open_lane(&r, 20.0);
    r.place(1, x, z);
    r.room.interest_update(1);
    let (a, b) = ((AI_TRAFFIC + 1) as i32, (AI_TRAFFIC + 2) as i32);
    for (id, sgn) in [(a, -1.0), (b, 1.0)] {
        let c = r.room.car_mut(id).unwrap();
        c.x = x + yaw.sin() * 1.5 * sgn;
        c.z = z + yaw.cos() * 1.5 * sgn;
        c.y = 0.0;
        c.yaw = yaw;
        c.driver = NOBODY;
        c.vx = -yaw.sin() * 8.0 * sgn;
        c.vz = -yaw.cos() * 8.0 * sgn;
    }
    let gap0 = {
        let (ca, cb) = (r.room.car(a).unwrap(), r.room.car(b).unwrap());
        (ca.x - cb.x).hypot(ca.z - cb.z)
    };
    r.host.clear();
    r.room.step_collisions(DT);
    let (ca, cb) = (r.room.car(a).unwrap(), r.room.car(b).unwrap());
    assert!((ca.x - cb.x).hypot(ca.z - cb.z) > gap0, "pushed apart");
    assert!(ca.hp < CAR_MAX_HP && cb.hp < CAR_MAX_HP, "both dented");
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Crash { big: false, .. })));
}

#[test]
fn a_wreck_or_player_driven_car_does_not_get_shoved() {
    let mut r = Rig::warmup();
    r.join(1);
    let (x, z, yaw) = open_lane(&r, 20.0);
    r.place(1, x, z);
    let (a, b) = ((AI_TRAFFIC + 1) as i32, (AI_TRAFFIC + 2) as i32);
    for (id, sgn) in [(a, -1.0), (b, 1.0)] {
        let c = r.room.car_mut(id).unwrap();
        c.x = x + yaw.sin() * 1.5 * sgn;
        c.z = z + yaw.cos() * 1.5 * sgn;
        c.y = 0.0;
        c.yaw = yaw;
        c.vx = 0.0;
        c.vz = 0.0;
    }
    r.room.car_mut(a).unwrap().state = 2;
    let before = (r.room.car(a).unwrap().x, r.room.car(a).unwrap().z);
    r.room.step_collisions(DT);
    let ca = r.room.car(a).unwrap();
    assert_eq!((ca.x, ca.z), before, "wrecks don't budge");
    assert_ne!((r.room.car(b).unwrap().x, r.room.car(b).unwrap().z), (x + yaw.sin() * 1.5, z + yaw.cos() * 1.5), "the other car takes it all");
}

#[test]
fn a_train_through_a_free_car_throws_it_into_the_air() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    let mut pose = trash_panda::sim::train::CarPose::default();
    trash_panda::sim::train::train_car_pose(0, r.room.now, &mut pose);
    let id = (AI_TRAFFIC + 1) as i32;
    {
        let c = r.room.car_mut(id).unwrap();
        c.x = pose.x;
        c.z = pose.z;
        c.y = 0.0;
        c.driver = NOBODY;
        c.vy = 0.0;
    }
    r.place(1, pose.x + 20.0, pose.z);
    r.room.interest_update(1);
    r.host.clear();
    r.room.step_collisions(DT);
    let c = r.room.car(id).unwrap();
    assert_eq!(c.vy, 9.0);
    assert!(c.vx.hypot(c.vz) > 5.0);
    assert!(c.hp < CAR_MAX_HP);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Crash { big: true, .. })));
}

#[test]
fn a_grenade_in_flight_is_a_synced_secret_entity_in_its_own_id_block() {
    let mut r = Rig::warmup();
    r.join(1);
    r.room.grenades.push(GrenadeRt { key: 5, g: GrenadeLike::default(), owner: 1, seq: 1, born_ms: 0.0 });
    r.room.publish_grenade_now(5);
    assert!(r.room.grenades_st.get(grenade_eid(5)).is_some());
    assert_eq!(kind_of(grenade_eid(5)), Some(Kind::Grenade));
}
