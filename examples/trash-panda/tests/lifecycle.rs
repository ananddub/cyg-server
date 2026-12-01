//! Join / drop / reconnect / leave and the input path (buffering, sanitization).
mod common;
use common::*;
use engine_sdk::CygInput;
use trash_panda_room::game::{INPUT_BUFFER, MAX_STEPS_PER_TICK};
use trash_panda_room::ids::*;
use trash_panda_room::msg::ServerMsg;
use trash_panda_sim::consts::*;
use trash_panda_sim::predict::{button, Cmd};
use trash_panda_sim::sim::InputLike;

#[test]
fn join_creates_the_raccoon_its_roster_row_and_its_own_view() {
    let mut r = Rig::warmup();
    assert!(r.room.join(7, "Rascal", Some(0)));
    assert!(r.room.players.contains_key(&7));
    let info = r.room.info(7).unwrap();
    assert!(info.connected);
    assert_eq!(info.name, "Rascal");
    assert_eq!(info.status, player_status::PLAYING);
    // synced already, under its own id, and visible to (only) itself so far
    assert!(r.room.players_st.get(7).is_some());
    assert!(r.room.roster_st.get(roster_eid(7)).is_some());
    assert!(r.visible(7, 7));
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "Rascal crawled out of a dumpster")));
    // the world was made with the first join: traffic, townsfolk, cans, the truck
    assert_eq!(r.room.cars.len(), AI_TRAFFIC + PARKED_CARS + 1);
    assert_eq!(r.room.npcs.len(), NPC_COUNT);
    assert_eq!(r.room.pickups.len(), r.room.town.city.pickups.len());
    assert!(r.room.garbage.truck > 0);
}

#[test]
fn names_are_cleaned_trimmed_capped_and_defaulted() {
    let mut r = Rig::warmup();
    r.room.join(1, "  <b>Bad Name!!</b> and a very long tail  ", None);
    let n = &r.room.players[&1].name;
    assert!(n.chars().count() <= 14, "{n}");
    assert!(n.chars().all(|c| c.is_alphanumeric() || " _-".contains(c)), "{n}");
    assert!(!n.starts_with(' '));
    r.room.join(2, "", None);
    r.room.join(3, "!!!", None);
    let (a, b) = (r.room.players[&2].name.clone(), r.room.players[&3].name.clone());
    assert!(trash_panda_sim::outfit::NAMES.iter().any(|x| a.starts_with(x)), "{a}");
    assert!(trash_panda_sim::outfit::NAMES.iter().any(|x| b.starts_with(x)), "{b}");
    assert_ne!(a, b, "the default names walk through the list");
}

#[test]
fn a_bad_outfit_is_replaced_by_a_valid_one() {
    let mut r = Rig::warmup();
    r.room.join(1, "a", Some(0xdead_beef));
    let look = r.room.players[&1].look;
    assert!(trash_panda_sim::outfit::is_outfit(look), "{look:#x}");
}

#[test]
fn full_rooms_duplicates_and_foreign_ids_are_refused() {
    let mut r = Rig::warmup();
    for id in 1..=MAX_PLAYERS as i32 {
        assert!(r.join(id), "{id}");
    }
    assert!(!r.join(17), "17th raccoon");
    assert!(!r.join(3), "already here");
    let mut r = Rig::warmup();
    assert!(!r.room.join(-1, "x", None));
    assert!(!r.room.join(SPAN, "x", None), "a player id must stay inside its own id block");
    assert!(r.room.join(SPAN - 1, "x", None));
    assert_eq!(r.room.players.len(), 1);
}

#[test]
fn a_dropped_client_keeps_its_body_and_a_20s_seat_until_it_reconnects() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.room.drop_client(1);
    assert_eq!(r.host.0.borrow().reconnections, vec![(1, 20)]);
    assert!(!r.room.info(1).unwrap().connected);
    assert!(r.room.players.contains_key(&1), "the body stays");
    r.tick(5);
    assert!(r.room.players.contains_key(&1));
    r.room.reconnect(1);
    assert!(r.room.info(1).unwrap().connected);
    assert!(r.visible(1, 1));
}

#[test]
fn leaving_removes_every_trace_and_tells_the_room() {
    let mut r = Rig::warmup();
    r.join(1);
    r.join(2);
    r.tick(2);
    r.host.clear();
    r.room.leave(1);
    assert!(!r.room.players.contains_key(&1) && r.room.info(1).is_none());
    assert!(r.room.players_st.get(1).is_none());
    assert!(r.room.roster_st.get(roster_eid(1)).is_none());
    assert!(!r.visible(1, 1) && !r.visible(2, 1));
    assert!(r.host.0.borrow().removed.contains(&1), "its rewind history goes");
    assert!(r.msgs().iter().any(|m| matches!(m, ServerMsg::Feed { text, .. } if text == "p1 left")));
    // leaving twice is harmless
    r.room.leave(1);
    r.tick(3);
}

#[test]
fn leaving_the_wheel_releases_the_car() {
    let mut r = Rig::warmup();
    r.join(1);
    r.tick(1);
    let car = 20;
    r.room.cars[car - 1].driver = 1;
    {
        let p = r.room.players.get_mut(&1).unwrap();
        p.sim.mode = mode::DRIVING;
        p.sim.veh = car as i32;
    }
    r.room.leave(1);
    assert_eq!(r.room.car(car as i32).unwrap().driver, NOBODY);
}

fn frame(mx: i8, mz: i8, aim: f32, buttons: u8) -> Vec<u8> {
    Cmd::Frame { mx, mz, throttle: 0, steer: 0, aim, pitch: 0, buttons, weapon: 1 }.encode_input()
}

#[test]
fn wire_frames_are_decoded_buffered_and_stepped_in_order() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, 0.0, 0.0);
    r.tick(1);
    let x0 = (r.sim(1).x, r.sim(1).z);
    for n in 1..=3 {
        r.room.on_frame(1, n, &frame(100, 0, 0.0, 0));
    }
    assert_eq!(r.room.queued(1), 3);
    r.tick(1);
    assert_eq!(r.room.queued(1), 0);
    let moved = (r.sim(1).x - x0.0).hypot(r.sim(1).z - x0.1);
    assert!(moved > 0.1, "three frames in one tick moved the raccoon ({moved})");
}

#[test]
fn garbage_frames_never_enter_the_buffer_or_trap() {
    let mut r = Rig::warmup();
    r.join(1);
    for bad in [&[][..], &[0u8][..], &[0, 1][..], &[9, 9, 9, 9][..], &[0xff; 40][..]] {
        r.room.on_frame(1, 1, bad);
    }
    // the right length with an unknown variant, and frames from strangers
    r.room.on_frame(1, 1, &[200, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    r.room.on_frame(99, 1, &frame(1, 1, 0.0, 0));
    assert_eq!(r.room.queued(1), 0);
    assert_eq!(r.room.queued(99), 0);
    r.tick(2);
}

#[test]
fn the_buffer_holds_64_frames_and_drops_the_oldest() {
    let mut r = Rig::warmup();
    r.join(1);
    for n in 0..(INPUT_BUFFER as u32 + 20) {
        r.room.queue_input(1, n, input(), false);
    }
    assert_eq!(r.room.queued(1), INPUT_BUFFER);
    assert_eq!(r.room.players[&1].inputs.front().unwrap().number, 20, "the oldest 20 went");
    assert_eq!(r.room.players[&1].inputs.back().unwrap().number, INPUT_BUFFER as u32 + 19);
}

#[test]
fn a_tick_steps_at_most_a_few_frames_so_flooding_is_no_speed_hack() {
    let mut r = Rig::warmup();
    r.join(1);
    r.place(1, 0.0, 0.0);
    r.tick(1);
    for n in 0..60 {
        r.room.queue_input(1, n, InputLike { mx: 100.0, ..input() }, false);
    }
    r.tick(1);
    assert_eq!(r.room.queued(1), 60 - MAX_STEPS_PER_TICK);
}

#[test]
fn hostile_sticks_and_aim_are_clamped_before_the_shared_step() {
    let mut r = Rig::warmup();
    r.join(1);
    let s0 = r.room.town.city.spawns[0];
    r.place(1, s0.x, s0.z);
    r.tick(1);
    let p0 = (r.sim(1).x, r.sim(1).z);
    r.room.queue_input(1, 1, InputLike { mx: 1e12, mz: f64::NAN, throttle: f64::INFINITY, steer: -1e300, aim: f64::NAN, pitch: f64::NAN, weapon: 99, ..input() }, false);
    {
        let q = r.room.players[&1].inputs.back().unwrap().cmd;
        assert!(q.mx == 100.0 && q.mz == 0.0 && q.throttle == 0.0 && q.steer == -100.0 && q.aim == 0.0 && q.pitch == 0.0);
        assert!(q.weapon <= weapon::GRENADE);
    }
    r.tick(1);
    let s = r.sim(1);
    assert!(s.x.is_finite() && s.z.is_finite() && s.yaw.is_finite());
    let moved = (s.x - p0.0).hypot(s.z - p0.1);
    assert!(moved <= RUN_SPEED * DT * 1.01 + 1e-9, "no 127-strength stick: moved {moved}");
}

#[test]
fn the_eye_button_bit_survives_decoding() {
    let mut r = Rig::warmup();
    r.join(1);
    r.room.on_frame(1, 1, &frame(0, 0, 0.0, button::FIRE | button::EYE));
    let q = *r.room.players[&1].inputs.back().unwrap();
    assert!(q.eye && q.cmd.fire);
    r.room.on_frame(1, 2, &frame(0, 0, 0.0, button::FIRE));
    assert!(!r.room.players[&1].inputs.back().unwrap().eye);
}

#[test]
fn frames_are_stamped_with_the_integer_room_clock() {
    let mut r = Rig::warmup();
    r.join(1);
    r.host.set_clock(12345.9);
    r.room.queue_input(1, 1, input(), false);
    assert_eq!(r.room.players[&1].inputs.back().unwrap().stamp, 12345.0);
}

#[test]
fn a_new_room_is_deterministic_for_a_given_host_seed() {
    let (mut a, mut b) = (Rig::warmup(), Rig::warmup());
    a.join(1);
    b.join(1);
    a.tick(60);
    b.tick(60);
    let pa: Vec<(f64, f64)> = a.room.cars.iter().map(|c| (c.x, c.z)).collect();
    let pb: Vec<(f64, f64)> = b.room.cars.iter().map(|c| (c.x, c.z)).collect();
    assert_eq!(pa, pb);
    let na: Vec<(f64, f64)> = a.room.npcs.iter().map(|c| (c.x, c.z)).collect();
    let nb: Vec<(f64, f64)> = b.room.npcs.iter().map(|c| (c.x, c.z)).collect();
    assert_eq!(na, nb);
}
