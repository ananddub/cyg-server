//! Property tests: id ranges never overlap, a secret raccoon's position never reaches another client no
//! matter what sequence of joins, dives, drops and moves led there, and nothing a client sends can panic the
//! room or put non-finite numbers into the world.
mod common;
use common::*;
use engine_sdk::{Client, CygMessage};
use proptest::prelude::*;
use trash_panda::room::game::INPUT_BUFFER;
use trash_panda::state::ids::*;
use trash_panda::room::msg::ServerMsg;
use trash_panda::sim::consts::*;

// ---------------------------------------------------------------- id ranges
proptest! {
    #[test]
    fn every_entity_id_lands_in_its_own_block_and_decodes_back(i in 0i32..i32::MAX) {
        let cases: [(i32, Kind); 9] = [
            (car_eid(i), Kind::Car),
            (npc_eid(i), Kind::Npc),
            (grenade_eid(i), Kind::Grenade),
            (pickup_eid(i), Kind::Pickup),
            (bin_eid(i), Kind::Bin),
            (pole_eid(i), Kind::Pole),
            (hole_eid(i), Kind::Manhole),
            (roster_eid(i), Kind::Roster),
            (i % SPAN, Kind::Player),
        ];
        for (eid, kind) in cases {
            prop_assert_eq!(kind_of(eid), Some(kind), "{:#x}", eid);
            prop_assert!((0..ID_END).contains(&eid));
        }
    }

    #[test]
    fn different_kinds_never_share_an_id(a in 0i32..SPAN, b in 0i32..SPAN) {
        let ids = [a, car_eid(b), npc_eid(b), grenade_eid(b), pickup_eid(b), bin_eid(b), pole_eid(b), hole_eid(b), roster_eid(b)];
        for i in 0..ids.len() {
            for j in (i + 1)..ids.len() {
                prop_assert_ne!(ids[i], ids[j]);
            }
        }
        prop_assert!(![ROUND_ID, GARBAGE_ID].contains(&car_eid(b)) && ![ROUND_ID, GARBAGE_ID].contains(&roster_eid(b)));
    }

    #[test]
    fn only_ids_below_the_block_size_are_players(id in any::<i32>()) {
        prop_assert_eq!(valid_player_id(id), kind_of(id) == Some(Kind::Player));
        if !(0..ID_END).contains(&id) {
            prop_assert_eq!(kind_of(id), None);
        }
    }
}

#[test]
fn the_blocks_hold_what_the_world_can_ever_make() {
    // the most of anything the room creates fits its block, and the singletons sit past every block
    assert!(MAX_PLAYERS as i32 <= SPAN);
    assert!((AI_TRAFFIC + PARKED_CARS + 1) as i32 <= SPAN);
    assert!(NPC_COUNT as i32 <= SPAN);
    let r = Rig::warmup();
    assert!(r.room.town.city.bins.len() as i32 <= SPAN);
    assert!(r.room.town.city.poles.len() as i32 <= SPAN);
    assert!(r.room.town.sewer.manholes.len() as i32 <= SPAN);
    assert!(r.room.town.city.pickups.len() < trash_panda::state::model::LOOSE_KEY0 as usize);
    assert!(ROUND_ID >= roster_eid(SPAN - 1) && GARBAGE_ID < ID_END);
}

// ---------------------------------------------------------------- message codec
fn arb_server_msg() -> impl Strategy<Value = ServerMsg> {
    let s = "[a-zA-Z0-9 _-]{0,14}";
    prop_oneof![
        (s, s).prop_map(|(text, icon)| ServerMsg::Feed { text, icon }),
        (any::<u8>(), any::<u16>(), any::<i32>(), s).prop_map(|(event, number, winner, name)| ServerMsg::Round { event, number, winner, name }),
        (any::<i32>(), any::<u8>(), any::<u8>()).prop_map(|(s, place, alive)| ServerMsg::Out { s, place, alive }),
        (proptest::collection::vec(any::<i32>(), 0..20), proptest::collection::vec(any::<u8>(), 0..20), proptest::collection::vec(any::<u8>(), 0..20))
            .prop_map(|(ids, places, kills)| ServerMsg::Standings { ids, places, kills }),
        (any::<i32>(), any::<u8>(), any::<i32>(), any::<i32>(), any::<i32>(), any::<i32>(), any::<i32>())
            .prop_map(|(s, weapon, ox, oy, oz, yaw, pitch)| ServerMsg::Shot { s, weapon, ox, oy, oz, yaw, pitch }),
        (-1e6f32..1e6, -1e6f32..1e6, -1e6f32..1e6, any::<i32>(), any::<i32>(), -1e9f64..1e9, any::<i32>(), proptest::collection::vec(-1e4f32..1e4, 0..8))
            .prop_map(|(x, y, z, n, c, t, s, l)| ServerMsg::Splat { x, y, z, n, c, t, s, l }),
        (any::<i32>(), any::<i32>(), any::<u8>()).prop_map(|(m, s, e)| ServerMsg::Manhole { m, s, e }),
        any::<u32>().prop_map(|t| ServerMsg::Hit { t }),
    ]
}

proptest! {
    #[test]
    fn server_messages_round_trip(m in arb_server_msg()) {
        prop_assert_eq!(ServerMsg::decode_bin(&m.encode_bin()), Some(m));
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_message_decoder(b in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = ServerMsg::decode_bin(&b);
        let _ = trash_panda::room::msg::ClientMsg::decode_bin(&b);
    }
}

// ---------------------------------------------------------------- hostile input
proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn nothing_a_client_sends_can_panic_the_room_or_poison_the_world(
        frames in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..24), 0..120),
        ticks in 1usize..12,
    ) {
        let mut r = Rig::warmup();
        r.join(1);
        r.join(2);
        for (n, f) in frames.iter().enumerate() {
            r.frame(1 + (n as i32 % 3), n as u32, f);
        }
        prop_assert!(r.room.queued(1) <= INPUT_BUFFER);
        r.tick(ticks);
        for p in r.room.players.values() {
            let s = p.motion;
            for v in [s.x, s.y, s.z, s.vx, s.vy, s.vz, s.yaw, s.lx, s.ly, s.lz, p.aim] {
                prop_assert!(v.is_finite());
            }
            prop_assert!((0..=100).contains(&p.hp));
            prop_assert!(s.ammo1 >= 0 && s.ammo2 >= 0 && s.ammo3 >= 0 && s.ammo4 >= 0);
            prop_assert!((0..=weapon::GRENADE).contains(&s.weapon));
        }
    }
}

// ---------------------------------------------------------------- the secrecy invariant
#[derive(Debug, Clone)]
enum Op {
    Join(i32),
    Leave(i32),
    Drop(i32),
    Reconnect(i32),
    Tick(u8),
    Advance(u16),
    HideInCan(i32, u8),
    Dive(i32, bool),
    Surface(i32),
    Move(i32, u8, u8),
    Spectate(i32, i32),
    Frame(i32, Vec<u8>),
    Kill(i32),
    Hit(i32, i32),
}

fn arb_op() -> impl Strategy<Value = Op> {
    let id = 1i32..=6;
    prop_oneof![
        3 => id.clone().prop_map(Op::Join),
        1 => id.clone().prop_map(Op::Leave),
        1 => id.clone().prop_map(Op::Drop),
        1 => id.clone().prop_map(Op::Reconnect),
        4 => (1u8..10).prop_map(Op::Tick),
        2 => (0u16..2000).prop_map(Op::Advance),
        3 => (id.clone(), any::<u8>()).prop_map(|(i, b)| Op::HideInCan(i, b)),
        2 => (id.clone(), any::<bool>()).prop_map(|(i, v)| Op::Dive(i, v)),
        2 => id.clone().prop_map(Op::Surface),
        4 => (id.clone(), any::<u8>(), any::<u8>()).prop_map(|(i, a, b)| Op::Move(i, a, b)),
        2 => (id.clone(), id.clone()).prop_map(|(a, b)| Op::Spectate(a, b)),
        2 => (id.clone(), proptest::collection::vec(any::<u8>(), 0..14)).prop_map(|(i, f)| Op::Frame(i, f)),
        1 => id.clone().prop_map(Op::Kill),
        1 => (id.clone(), id.clone()).prop_map(|(a, b)| Op::Hit(a, b)),
    ]
}

/// Positions unique to each raccoon, so a leaked coordinate is attributable.
fn spot(id: i32, a: u8, b: u8) -> (f64, f64) {
    (-120.0 + f64::from(id) * 11.123_456 + f64::from(a % 12) * 6.371_234, -100.0 + f64::from(id) * 7.309_876 + f64::from(b % 12) * 5.291_873)
}

fn apply(r: &mut Rig, op: &Op) {
    match op {
        Op::Join(i) => {
            r.join(*i);
        }
        Op::Leave(i) => r.room.leave(*i),
        Op::Drop(i) => {
            if r.room.players.contains_key(i) {
                r.room.drop_client(*i)
            }
        }
        Op::Reconnect(i) => {
            if r.room.players.contains_key(i) {
                r.room.reconnect(*i)
            }
        }
        Op::Tick(n) => r.tick(usize::from(*n)),
        Op::Advance(ms) => r.advance(f64::from(*ms)),
        Op::HideInCan(i, b) => {
            if let Some(p) = r.room.players.get_mut(i) {
                if p.motion.mode == mode::FOOT {
                    p.motion.mode = mode::HIDDEN;
                    p.motion.veh = i32::from(*b) % r.room.town.city.bins.len() as i32;
                    r.room.bins_on_hide(*i);
                }
            }
        }
        Op::Dive(i, moving) => {
            if let Some(p) = r.room.players.get_mut(i) {
                if p.motion.mode == mode::FOOT {
                    p.motion.mode = mode::SEWER;
                    p.motion.lz = 0.0;
                    p.motion.vx = if *moving { 2.0 } else { 0.0 };
                    r.room.sewers_on_dive(*i, 0);
                }
            }
        }
        Op::Surface(i) => {
            r.room.bins_eject(*i, 1.0, 0.0, false);
            r.room.sewers_eject(*i, 0.5, false);
        }
        Op::Move(i, a, b) => {
            let (x, z) = spot(*i, *a, *b);
            if let Some(p) = r.room.players.get_mut(i) {
                p.motion.x = x;
                p.motion.z = z;
            }
        }
        Op::Spectate(a, b) => r.room.spectate(*a, *b),
        Op::Frame(i, f) => r.frame(*i, 1, f),
        Op::Kill(i) => r.room.damage_player(*i, 999.0, None, "zone", -1),
        Op::Hit(a, b) => {
            let (x, z) = r.room.players.get(b).map_or((0.0, 0.0), |p| (p.motion.x, p.motion.z));
            r.room.explode(x, 0.5, z, 6.5, 40.0, *a, false)
        }
    }
}

fn check(r: &mut Rig) -> Result<(), TestCaseError> {
    let ids: Vec<i32> = r.room.players.keys().copied().collect();
    // views as of now, not as of the last pass
    for &v in &ids {
        r.room.interest_update(v);
    }
    r.room.publish();
    for &v in &ids {
        let watched = r.room.watching(v);
        prop_assert!(r.visible(v, v), "{v} sees itself");
        let bytes = r.snapshot_bytes(v);
        for &s in &ids {
            if s == v {
                continue;
            }
            let secret = r.room.is_secret(s);
            if secret && s != watched {
                prop_assert!(!r.visible(v, s), "{s} is a secret from {v}");
                let (x, z) = (r.room.players[&s].motion.x as f32, r.room.players[&s].motion.z as f32);
                prop_assert!(!contains(&bytes, &x.to_le_bytes()), "x of secret {s} in {v}'s snapshot");
                prop_assert!(!contains(&bytes, &z.to_le_bytes()), "z of secret {s} in {v}'s snapshot");
            }
        }
        // no stale entries: every player id in the view is a player that is here
        for i in 0..32 {
            if r.visible(v, i) {
                prop_assert!(r.room.players.contains_key(&i), "{v} still shown the departed {i}");
            }
        }
    }
    // a stranger is sent nothing secret at all
    prop_assert!(r.snapshot_bytes(77).is_empty());
    // every synced raccoon is a real one, in the player block
    for i in 0..32 {
        prop_assert_eq!(r.room.players_st.get(i).is_some(), r.room.players.contains_key(&i));
        prop_assert_eq!(r.room.roster_st.get(roster_eid(i)).is_some(), r.room.roster.contains_key(&i));
    }
    for p in r.room.players.values() {
        prop_assert!(p.motion.x.is_finite() && p.motion.z.is_finite() && (0..=100).contains(&p.hp));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn a_secret_raccoons_position_never_reaches_another_client(ops in proptest::collection::vec(arb_op(), 1..40)) {
        let mut r = Rig::warmup();
        for op in &ops {
            apply(&mut r, op);
            check(&mut r)?;
        }
    }

    #[test]
    fn the_same_holds_through_whole_rounds(ops in proptest::collection::vec(arb_op(), 1..30)) {
        let mut r = Rig::new();
        for op in &ops {
            apply(&mut r, op);
            check(&mut r)?;
        }
        // and the round's books balance
        let playing = r.room.roster.values().filter(|i| i.status == player_status::PLAYING).count() as i32;
        if r.room.round.phase == round_phase::LIVE {
            prop_assert_eq!(r.room.round.alive, playing);
        }
        prop_assert!(r.room.round.entrants >= 0);
    }
}

#[test]
fn a_view_never_shows_a_client_what_the_room_never_made() {
    let r = Rig::warmup();
    for eid in [-5, 12345, ID_END + 3] {
        assert!(!r.room.view.is_visible(Client::new(1), eid));
    }
}
