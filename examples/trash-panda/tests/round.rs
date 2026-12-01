//! The battle-royale round: warmup → countdown → live → victory, the fumes, placements, kills and wins.
mod common;
use common::*;
use trash_panda::state::ids::*;
use trash_panda::room::msg::{round_event, ServerMsg};
use trash_panda::sim::consts::*;
use trash_panda::sim::zone::*;

fn live_round(n: i32) -> Rig {
    let mut r = Rig::new();
    for id in 1..=n {
        r.join(id);
    }
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::COUNTDOWN);
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE), "GO");
    r
}

#[test]
fn one_raccoon_waits_two_start_a_countdown() {
    let mut r = Rig::new();
    r.join(1);
    r.tick(30);
    assert_eq!(r.room.round.phase, round_phase::WARMUP, "alone: a free-for-all");
    assert_eq!(r.count(|m| round_event(m) == Some(round_event::COUNTDOWN)), 0);
    r.join(2);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::COUNTDOWN);
    assert_eq!(r.room.round.number, 1);
    assert_eq!(r.count(|m| round_event(m) == Some(round_event::COUNTDOWN)), 1);
    assert_eq!(r.room.round.entrants, 2);
    assert_eq!(r.room.round.alive, 2);
    assert_eq!(r.room.round.ends_at, r.room.round.go_at);
    assert!((r.room.round.go_at - r.room.now - ROUND_COUNTDOWN_MS).abs() < 1.0);
}

#[test]
fn disabled_rounds_keep_the_room_in_warmup_forever() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.tick(100);
    assert_eq!(r.room.round.phase, round_phase::WARMUP);
}

#[test]
fn the_countdown_freezes_inputs_stamped_before_go() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    assert!(r.room.round_frozen(r.room.round.go_at - 1.0));
    assert!(!r.room.round_frozen(r.room.round.go_at));
    let p0 = (r.motion(1).x, r.motion(1).z);
    for n in 0..4 {
        r.room.queue_input(1, n, trash_panda::sim::step::InputLike { mx: 100.0, ..input() }, false);
    }
    r.tick(1);
    let (p1x, p1z) = (r.motion(1).x, r.motion(1).z);
    assert!((p1x - p0.0).hypot(p1z - p0.1) < 1e-6, "frozen before GO");
}

#[test]
fn players_are_spread_out_at_the_start_and_never_on_a_loot_can() {
    let mut r = Rig::new();
    for id in 1..=8 {
        r.join(id);
    }
    r.tick(1);
    let pos: Vec<(f64, f64)> = (1..=8).map(|i| (r.motion(i).x, r.motion(i).z)).collect();
    let mut min_d = f64::INFINITY;
    for i in 0..pos.len() {
        for j in (i + 1)..pos.len() {
            min_d = min_d.min((pos[i].0 - pos[j].0).hypot(pos[i].1 - pos[j].1));
        }
        assert!(pos[i].0.abs() < 120.0 && pos[i].1.abs() < 120.0);
    }
    assert!(min_d > 20.0, "farthest-point spawns: {min_d}");
    for p in &pos {
        // (spawn jitter is ±1 m, the clearance 4 m)
        assert!(r.room.town.city.clear_of_loot(p.0, p.1, 2.9), "{p:?}");
    }
}

#[test]
fn go_goes_live_with_a_pace_from_the_entrants() {
    for (n, pace) in [(2, 1.5), (3, 1.25), (4, 1.25), (5, 1.0)] {
        let r = live_round(n);
        assert_eq!(r.room.round.pace, pace, "{n} players");
        assert!(r.count(|m| round_event(m) == Some(round_event::GO)) >= 1);
        assert_eq!(r.room.round.zone.stage, 0);
        assert_eq!(r.room.round.zone.r0, ZONE_R0);
        assert_eq!(r.room.round.zone.r1, ZONE_STAGES[0].r);
        let z = r.room.round.zone;
        assert!((z.shrink_at - (r.room.round.go_at + 40_000.0 / pace)).abs() < 1.0);
        assert!((z.done_at - (z.shrink_at + 30_000.0 / pace)).abs() < 1.0);
    }
}

#[test]
fn a_fixed_pace_option_overrides_the_player_count() {
    let mut r = Rig::new();
    r.room.round.opts.pace = Some(3.0);
    r.join(1);
    r.join(2);
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE));
    assert_eq!(r.room.round.pace, 3.0);
}

#[test]
fn the_fumes_hold_close_stage_by_stage_down_to_sudden_death() {
    let mut r = live_round(2);
    // keep both alive: nothing here is about damage
    for id in [1, 2] {
        r.place(id, 0.0, 0.0);
    }
    let mut last_stage = 0;
    let mut radius = ZONE_R0;
    for _ in 0..400 {
        r.room.skip_zone(2_000.0);
        for id in [1, 2] {
            r.room.players.get_mut(&id).unwrap().hp = 100;
            r.place(id, r.room.round.zs.x, r.room.round.zs.z);
        }
        r.tick(1);
        let z = r.room.round.zone;
        assert!(z.stage >= last_stage, "stages only advance");
        last_stage = z.stage;
        let rr = r.room.round.zs.r;
        assert!(rr <= radius + 1e-6, "the circle only closes: {rr} > {radius}");
        radius = rr;
        if r.room.round.phase != round_phase::LIVE {
            break;
        }
        if z.stage >= ZONE_STAGES.len() {
            break;
        }
    }
    assert_eq!(last_stage, ZONE_STAGES.len(), "all six circles closed");
    assert!(radius.abs() < 1e-6, "the last circle is a point");
}

#[test]
fn only_the_current_and_next_circle_are_synced() {
    let mut r = live_round(2);
    r.tick(2);
    let st = &r.room.round_st.state;
    assert_eq!(st.zr0, ZONE_R0 as f32);
    assert_eq!(st.zr1, ZONE_STAGES[0].r as f32);
    assert_eq!(st.phase, round_phase::LIVE as u8);
    assert_eq!(st.entrants, 2);
}

fn outside_spot(r: &Rig) -> (f64, f64) {
    let z = r.room.round.zs;
    for k in 0..16 {
        let a = f64::from(k) * std::f64::consts::TAU / 16.0;
        let (x, zz) = (z.x + a.cos() * (z.r + 25.0), z.z + a.sin() * (z.r + 25.0));
        if x.abs() < 150.0 && zz.abs() < 150.0 {
            return (x, zz);
        }
    }
    panic!("no spot outside the fumes");
}

#[test]
fn the_fumes_hurt_deeper_harder_and_a_death_there_has_no_killer() {
    let mut r = live_round(2);
    r.room.skip_zone(70_000.0);
    r.tick(1);
    let (x, z) = outside_spot(&r);
    r.place(1, x, z);
    r.place(2, r.room.round.zs.x, r.room.round.zs.z);
    let before = r.room.players[&1].hp;
    r.tick(60);
    let after = r.room.players[&1].hp;
    assert!(after < before - 1, "two seconds in the fumes hurt: {before} -> {after}");
    assert_eq!(r.room.players[&2].hp, 100, "inside is safe");
    // keep standing there: eventually out, credited to nobody
    assert!(r.tick_until(2000, |r| r.info(1).unwrap().status == player_status::OUT || r.round.phase == round_phase::VICTORY));
    assert_eq!(r.room.info(1).unwrap().place, 2);
    assert_eq!(r.room.info(1).unwrap().killed_by, NOBODY);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Kill { ks, vs: 1, weapon, .. } if *ks == NOBODY && weapon == "zone")));
}

#[test]
fn fume_damage_accumulates_fractions_instead_of_dropping_them() {
    let mut r = live_round(2);
    r.room.skip_zone(70_000.0);
    r.tick(1);
    let (x, z) = outside_spot(&r);
    r.place(1, x, z);
    let dps = zone_damage(&r.room.round.zs, zone_depth(&r.room.round.zs, x, z));
    assert!(dps > 0.0);
    let hp0 = r.room.players[&1].hp;
    r.tick(30);
    let lost = hp0 - r.room.players[&1].hp;
    assert!((f64::from(lost) - dps).abs() <= 2.0, "one second of {dps}/s cost {lost}");
}

#[test]
fn a_knock_out_places_the_player_and_the_last_one_standing_wins() {
    let mut r = live_round(2);
    r.host.clear();
    r.room.damage_player(2, 999.0, Some(1), "Pop-Gun", -1);
    assert_eq!(r.room.info(2).unwrap().status, player_status::OUT);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    assert_eq!(r.room.round.winner, 1);
    assert_eq!(r.room.round.winner_name, "p1");
    assert_eq!(r.room.info(2).unwrap().place, 2);
    assert_eq!(r.room.info(2).unwrap().killed_by, 1);
    assert_eq!(r.room.info(1).unwrap().place, 1);
    assert_eq!(r.room.info(1).unwrap().wins, 1);
    assert_eq!(r.room.info(1).unwrap().kills, 1);
    assert_eq!(r.room.info(1).unwrap().score, 100 + 250);
    assert_eq!(r.room.info(2).unwrap().deaths, 1);
    let m = r.msgs();
    assert!(m.iter().any(|m| matches!(m, ServerMsg::Out { s: 2, place: 2, alive: 1 })));
    assert!(m.iter().any(|m| matches!(m, ServerMsg::Kill { ks: 1, vs: 2, weapon, .. } if weapon == "Pop-Gun")));
    assert!(m.iter().any(|m| matches!(m, ServerMsg::Round { event: 3, winner: 1, name, .. } if name == "p1")));
    assert!(m.iter().any(|m| matches!(m, ServerMsg::Standings { ids, places, .. } if ids == &vec![1, 2] && places == &vec![1, 2])));
    assert!(r.room.round.stop_at > 0.0, "the fumes stop for the victory lap");
}

#[test]
fn simultaneous_knock_outs_share_a_place_and_a_draw_has_no_winner() {
    let mut r = live_round(2);
    r.room.damage_player(1, 999.0, None, "boom", -1);
    r.room.damage_player(2, 999.0, None, "boom", -1);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    assert_eq!(r.room.round.winner, NOBODY);
    assert_eq!(r.room.round.winner_name, "");
    assert_eq!(r.room.info(1).unwrap().place, 1, "alive(0) + 1");
    assert_eq!(r.room.info(2).unwrap().place, 1);
    assert_eq!(r.room.info(1).unwrap().wins + r.room.info(2).unwrap().wins, 0);
}

#[test]
fn three_players_place_third_second_first() {
    let mut r = live_round(3);
    r.room.damage_player(3, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert_eq!(r.room.info(3).unwrap().place, 3);
    assert_eq!(r.room.round.alive, 2);
    assert_eq!(r.room.round.phase, round_phase::LIVE);
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert_eq!(r.room.info(2).unwrap().place, 2);
    assert_eq!(r.room.round.winner, 1);
    assert_eq!(r.room.info(1).unwrap().round_kills, 2);
}

#[test]
fn a_kill_heals_the_killer_a_little() {
    let mut r = live_round(3);
    r.room.players.get_mut(&1).unwrap().hp = 50;
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    assert_eq!(r.room.players[&1].hp, 70);
    r.room.players.get_mut(&1).unwrap().hp = 95;
    r.room.damage_player(3, 999.0, Some(1), "x", -1);
    assert_eq!(r.room.players[&1].hp, 100);
}

#[test]
fn nobody_can_be_hurt_before_go_during_the_lap_or_once_out() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::COUNTDOWN);
    r.room.damage_player(1, 50.0, Some(2), "x", -1);
    assert_eq!(r.room.players[&1].hp, 100, "frozen until GO");
    assert!(r.tick_until(400, |r| r.round.phase == round_phase::LIVE));
    r.room.damage_player(1, 50.0, Some(2), "x", -1);
    assert_eq!(r.room.players[&1].hp, 50);
    r.room.damage_player(1, 999.0, Some(2), "x", -1);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    r.room.damage_player(2, 50.0, None, "x", -1);
    assert_eq!(r.room.players[&2].hp, 100, "not during the victory lap");
    // out of the round: nothing hurts a spectator
    r.room.players.get_mut(&1).unwrap().motion.mode = mode::FOOT;
    r.room.players.get_mut(&1).unwrap().hp = 100;
    r.room.damage_player(1, 10.0, Some(2), "x", -1);
    assert_eq!(r.room.players[&1].hp, 100);
}

#[test]
fn kill_credit_goes_to_the_last_hitter_for_ten_seconds() {
    let mut r = live_round(3);
    r.room.br_note_hit(2, 1);
    r.tick(30);
    assert_eq!(r.room.br_last_hitter(2), 1);
    r.room.damage_player(2, 999.0, None, "zone", -1);
    assert_eq!(r.room.info(2).unwrap().killed_by, 1, "the fumes' kill is the last hitter's");
    assert_eq!(r.room.info(1).unwrap().kills, 1);
    // a stale hit credits nobody
    r.room.br_note_hit(3, 1);
    r.tick(31 * 10);
    assert_eq!(r.room.br_last_hitter(3), NOBODY);
    // nor does a hit by someone who has since left
    r.room.br_note_hit(3, 2);
    r.room.leave(2);
    assert_eq!(r.room.br_last_hitter(3), NOBODY);
}

#[test]
fn a_new_round_follows_the_victory_lap_with_everyone_back_on_their_feet() {
    let mut r = live_round(2);
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    let ends = r.room.round.ends_at;
    assert!(r.tick_until(300, |r| r.round.phase != round_phase::VICTORY));
    assert!(r.room.now >= ends);
    assert_eq!(r.room.round.phase, round_phase::COUNTDOWN);
    assert_eq!(r.room.round.number, 2);
    for id in [1, 2] {
        let i = r.room.info(id).unwrap();
        assert_eq!((i.status, i.place, i.round_kills, i.killed_by), (player_status::PLAYING, 0, 0, NOBODY));
        assert_eq!(r.room.players[&id].hp, 100);
        assert_ne!(r.motion(id).mode, mode::DEAD);
    }
    // wins and kills carry over
    assert_eq!(r.room.info(1).unwrap().wins, 1);
    assert_eq!(r.room.round.winner, NOBODY);
    assert_eq!(r.room.round.stop_at, 0.0);
}

#[test]
fn too_few_players_send_the_room_back_to_warmup() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::COUNTDOWN);
    r.room.drop_client(2);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::WARMUP);
    assert_eq!(r.count(|m| round_event(m) == Some(round_event::WARMUP)), 1);
    assert_eq!(r.room.info(1).unwrap().status, player_status::PLAYING);
    // and a victory with a deserted room ends in warmup too
    let mut r = live_round(2);
    r.room.drop_client(2);
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    assert!(r.tick_until(300, |r| r.round.phase != round_phase::VICTORY));
    assert_eq!(r.room.round.phase, round_phase::WARMUP);
}

#[test]
fn leaving_a_live_round_counts_as_fleeing_and_can_hand_the_win_over() {
    let mut r = live_round(2);
    r.host.clear();
    r.room.leave(2);
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "p2 fled the round")));
    r.tick(1);
    assert_eq!(r.room.round.phase, round_phase::VICTORY);
    assert_eq!(r.room.round.winner, 1);
}

#[test]
fn joining_mid_round_waits_parked_and_becomes_a_gull_soon() {
    let mut r = live_round(2);
    r.join(3);
    assert_eq!(r.room.info(3).unwrap().status, player_status::WAITING);
    let s = r.motion(3);
    assert_eq!((s.x, s.z, s.mode), (PARK_X, PARK_Z, mode::DEAD));
    assert!(r.room.gulls.hatch_at.contains_key(&3));
    assert!(r.tick_until(100, |r| r.players[&3].motion.mode == mode::GULL), "hatched");
    assert_eq!(r.room.round.alive, 2, "a gull doesn't count");
}

#[test]
fn joining_during_the_countdown_gets_in_with_a_spawn_among_the_rest() {
    let mut r = Rig::new();
    r.join(1);
    r.join(2);
    r.tick(1);
    r.join(3);
    assert_eq!(r.room.info(3).unwrap().status, player_status::PLAYING);
    assert_eq!((r.room.round.entrants, r.room.round.alive), (3, 3));
    assert!((r.motion(3).x - PARK_X).abs() > 10.0, "not parked");
}

#[test]
fn a_disconnected_waiting_player_gets_back_in_on_reconnect_during_a_countdown() {
    let mut r = live_round(2);
    r.join(3);
    r.room.drop_client(3);
    r.room.damage_player(2, 999.0, Some(1), "x", -1);
    r.tick(1);
    assert!(r.tick_until(300, |r| r.round.phase == round_phase::WARMUP || r.round.phase == round_phase::COUNTDOWN));
    r.room.reconnect(3);
    assert!(r.room.info(3).unwrap().connected);
}

#[test]
fn the_garbage_truck_is_waiting_off_the_map_between_rounds() {
    let r = live_round(2);
    let t = r.room.cars.iter().find(|c| c.truck).unwrap();
    assert!(t.home && t.z < -800.0);
    assert_eq!(r.room.garbage.phase, garbage_phase::NONE);
}

#[test]
fn skipping_the_fumes_moves_both_timestamps_back() {
    let mut r = live_round(2);
    let (a, b) = (r.room.round.zone.shrink_at, r.room.round.zone.done_at);
    r.room.skip_zone(1234.0);
    assert_eq!(r.room.round.zone.shrink_at, a - 1234.0);
    assert_eq!(r.room.round.zone.done_at, b - 1234.0);
}

#[test]
fn unreferenced_ids_stay_out_of_the_round_block() {
    assert_eq!(kind_of(ROUND_ID), Some(Kind::Singleton));
    assert_eq!(kind_of(GARBAGE_ID), Some(Kind::Singleton));
}
