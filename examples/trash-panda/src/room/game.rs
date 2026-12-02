//! `TownRoom`: the room's state and its per-tick step (port of `GameRoom.ts`). The systems live in
//! their own modules as `impl TownRoom` blocks (`round`, `combat`, `traffic`, `peds`, `bins`,
//! `sewers`, `poles`, `loot`, `gulls`, `garbage`, `interest`).

use std::collections::BTreeMap;
use std::rc::Rc;

use engine_sdk::{AutoSync, MapTracker, StateTracker, StateView};
use crate::sim::consts::*;
use crate::sim::hitscan::AIM_Q;
use crate::sim::rng::Mulberry32;
use crate::sim::step::{self, car_lights, step_grenade, InputLike, SimCtx, EV_CLIMB, EV_CRASH, EV_DROP, EV_ENTER, EV_EXIT, EV_FIRE, EV_HIDE, EV_POOP, EV_PUNCH, EV_SEWER, EV_SNATCH, EV_THROW, EV_TRAIN_HIT, EV_UNHIDE, EV_UNSEWER, GrenadeLike};
use crate::sim::town::Town;

use crate::room::bins::BinsRt;
use crate::room::garbage::GarbageRt;
use crate::room::gulls::GullsRt;
use crate::room::host::{AnyHost, Host, WasmHost};
use crate::state::ids::*;
use crate::room::interest::InterestRt;
use crate::room::loot::LootRt;
use crate::state::model::*;
use crate::room::msg::{icon, ServerMsg};
use crate::room::poles::PolesRt;
use crate::room::round::RoundRt;
use crate::room::sewers::SewersRt;
use crate::state::*;
use crate::room::world::ServerWorld;

/// Frames of one player stepped per tick at most (a catch-up headroom, not a speed hack).
pub const MAX_STEPS_PER_TICK: usize = 4;
/// Frames of one player kept waiting (the oldest go first).
pub const INPUT_BUFFER: usize = 64;

#[derive(AutoSync)]
pub struct TownRoom {
    // ---- synced
    #[sync]
    pub players_st: MapTracker<PlayerSt>,
    #[sync]
    pub cars_st: MapTracker<CarSt>,
    #[sync]
    pub npcs_st: MapTracker<NpcSt>,
    #[sync]
    pub grenades_st: MapTracker<GrenadeSt>,
    #[sync]
    pub pickups_st: MapTracker<PickupSt>,
    #[sync]
    pub bins_st: MapTracker<BinSt>,
    #[sync]
    pub poles_st: MapTracker<PoleSt>,
    #[sync]
    pub holes_st: MapTracker<HoleSt>,
    #[sync]
    pub roster_st: MapTracker<RosterSt>,
    #[sync]
    pub round_st: StateTracker<RoundSt>,
    #[sync]
    pub garbage_st: StateTracker<GarbageSt>,
    /// Which secret entities each client is shown (interest management, hiders).
    #[view]
    pub view: StateView,

    // ---- the world
    pub host: AnyHost,
    pub town: Rc<Town>,
    pub rng: Mulberry32,
    pub now: f64,
    pub created: bool,
    pub players: BTreeMap<i32, Player>,
    pub roster: BTreeMap<i32, Info>,
    pub cars: Vec<CarRt>,
    pub npcs: Vec<NpcRt>,
    pub grenades: Vec<GrenadeRt>,
    pub pickups: BTreeMap<u32, PickupRt>,
    pub pickup_respawn: BTreeMap<u32, f64>,
    pub grenade_seq: u32,
    pub name_idx: usize,

    // ---- systems
    pub round: RoundRt,
    pub bins: BinsRt,
    pub sewers: SewersRt,
    pub poles: PolesRt,
    pub gulls: GullsRt,
    pub loot: LootRt,
    pub garbage: GarbageRt,
    pub interest: InterestRt,
    pub bump_until: BTreeMap<(i32, i32), f64>,
    /// Memoised lane-to-lane turn curves.
    pub conns: BTreeMap<(usize, usize), Rc<crate::sim::geom::Line>>,
    pub tick: u32,
}

impl Default for TownRoom {
    fn default() -> Self {
        TownRoom::new(WasmHost)
    }
}

impl TownRoom {
    pub fn new(host: impl Into<AnyHost>) -> Self {
        let host = host.into();
        let town = crate::sim::predict::town_rc();
        let seed = host.rand_u32();
        TownRoom {
            players_st: MapTracker::new().raw_ids(),
            cars_st: MapTracker::new().raw_ids(),
            npcs_st: MapTracker::new().raw_ids(),
            grenades_st: MapTracker::new().raw_ids(),
            pickups_st: MapTracker::new().raw_ids(),
            bins_st: MapTracker::new().raw_ids(),
            poles_st: MapTracker::new().raw_ids(),
            holes_st: MapTracker::new().raw_ids(),
            roster_st: MapTracker::new().raw_ids(),
            round_st: StateTracker::for_entity(ROUND_ID, RoundSt::default()),
            garbage_st: StateTracker::for_entity(GARBAGE_ID, GarbageSt::default()),
            view: StateView::new(),
            host,
            rng: Mulberry32::new(seed),
            now: 0.0,
            created: false,
            players: BTreeMap::new(),
            roster: BTreeMap::new(),
            cars: Vec::new(),
            npcs: Vec::new(),
            grenades: Vec::new(),
            pickups: BTreeMap::new(),
            pickup_respawn: BTreeMap::new(),
            grenade_seq: 0,
            name_idx: 0,
            round: RoundRt::new(crate::room::round::RoundOptions::default()),
            bins: BinsRt::new(town.city.bins.len()),
            sewers: SewersRt::default(),
            poles: PolesRt::default(),
            gulls: GullsRt::default(),
            loot: LootRt::default(),
            garbage: GarbageRt::new(&town),
            interest: InterestRt::default(),
            bump_until: BTreeMap::new(),
            conns: BTreeMap::new(),
            tick: 0,
            town,
        }
    }

    #[inline]
    pub fn rand(&mut self) -> f64 {
        self.rng.next_f64()
    }

    pub fn info(&self, sid: i32) -> Option<&Info> {
        self.roster.get(&sid)
    }

    pub fn emit(&self, msg: ServerMsg) {
        self.host.broadcast(&msg);
    }

    pub fn feed(&self, text: String, ic: &str) {
        self.emit(ServerMsg::Feed { text, icon: ic.to_owned() });
    }

    pub fn send_to(&self, to: i32, msg: ServerMsg) {
        if self.players.contains_key(&to) {
            self.host.send(to, &msg);
        }
    }

    // ------------------------------------------------------------------ world setup
    /// Fill the town: loot cans, trash cans, traffic, the garbage truck and the townsfolk.
    pub fn create_world(&mut self) {
        if self.created {
            return;
        }
        self.created = true;
        self.now = self.host.clock_ms();
        let town = self.town.clone();
        for (i, spot) in town.city.pickups.iter().enumerate() {
            let y = spot.y.unwrap_or_else(|| town.ground_height(spot.x, spot.z, 5.0));
            self.pickups.insert(i as u32, PickupRt { x: spot.x, y, z: spot.z, kind: spot.kind, active: true, carrier: NOBODY, ..Default::default() });
        }
        self.bins_ensure();
        self.traffic_populate();
        self.garbage_ensure_truck();
        self.peds_populate();
        self.publish();
    }

    // ------------------------------------------------------------------ people
    /// A new raccoon. `name`: what they typed (cleaned here); `look`: the outfit they picked.
    pub fn join(&mut self, id: i32, name: &str, look: Option<u32>) -> bool {
        if !valid_player_id(id) || self.players.contains_key(&id) || self.players.len() >= MAX_PLAYERS {
            return false;
        }
        self.create_world();
        let mut name: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-')).collect();
        name = name.trim().chars().take(14).collect();
        if name.is_empty() {
            let n = crate::sim::outfit::NAMES[self.name_idx % crate::sim::outfit::NAMES.len()];
            self.name_idx += 1;
            name = format!("{n}{}", (self.rand() * 90.0 + 10.0).floor() as i32);
        }
        let look = crate::sim::outfit::sanitize_outfit(look, &mut self.rng);
        self.players.insert(id, Player::new(name.clone(), look));
        self.roster.insert(id, Info { name: name.clone(), look, connected: true, killed_by: NOBODY, ..Default::default() });
        self.br_on_join(id);
        self.interest_join(id);
        self.feed(format!("{name} crawled out of a dumpster"), icon::RACCOON);
        self.publish();
        true
    }

    /// The connection was lost: the body stays in the round while the seat is held.
    pub fn drop_client(&mut self, id: i32) {
        if let Some(info) = self.roster.get_mut(&id) {
            info.connected = false;
        }
        self.host.allow_reconnection(id, 20);
    }

    pub fn reconnect(&mut self, id: i32) {
        if let Some(info) = self.roster.get_mut(&id) {
            info.connected = true;
        }
        if self.players.contains_key(&id) {
            self.br_on_reconnect(id);
        }
        self.interest_update(id);
    }

    pub fn leave(&mut self, id: i32) {
        let Some(p) = self.players.get(&id) else { return };
        let (name, driving) = (p.name.clone(), p.motion.mode == mode::DRIVING);
        self.br_on_leave(id);
        // (a gull lets go of what it carries before it goes)
        self.gulls_forget(id);
        if driving {
            self.release_car(id);
        }
        self.feed(format!("{name} left"), icon::RACCOON);
        self.players.remove(&id);
        self.roster.remove(&id);
        self.bins_forget(id);
        self.sewers_forget(id);
        self.interest_leave(id);
        self.host.rewind_remove(id);
        self.players_st.remove(id);
        self.roster_st.remove(roster_eid(id));
        // (nobody keeps it in their view: an id reused by the next joiner starts hidden again)
        let others: Vec<i32> = self.players.keys().copied().collect();
        for o in others {
            self.view.hide(engine_sdk::Client::new(o), id);
        }
        self.view.remove_client(engine_sdk::Client::new(id));
    }

    // ------------------------------------------------------------------ input
    /// Buffer one input frame of `id` (`number`: its command number). Frames beyond `INPUT_BUFFER` drop the oldest.
    pub fn queue_input(&mut self, id: i32, number: u32, cmd: InputLike, eye: bool) {
        let arrived = self.host.clock_ms();
        let Some(p) = self.players.get_mut(&id) else { return };
        // (trains are read at an even, jitter-free stamp, not the raw arrival: see `smooth_stamp`)
        let stamp = crate::sim::train::smooth_stamp(p.last_stamp, arrived);
        p.last_stamp = Some(stamp);
        // (a modified client can't send a 127-strength stick or a NaN aim into the shared step)
        let cmd = cmd.sanitized();
        if p.inputs.len() >= INPUT_BUFFER {
            p.inputs.pop_front();
        }
        p.last_number = number;
        p.inputs.push_back(Queued { cmd, eye, number, stamp });
    }

    // ------------------------------------------------------------------ the tick
    /// One fixed step (`TICK_RATE`): inputs, cars, AI, collisions, grenades, loot, the round, who sees what.
    pub fn step(&mut self, dt: f64) {
        self.create_world();
        self.tick = self.tick.wrapping_add(1);
        self.now = self.host.clock_ms();
        self.bins_ensure();
        // (a room that lost its truck, or never had one)
        self.garbage_ensure_truck();
        self.br_pre_step();

        // 1. players: exactly one shared step per received input, in order
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            for _ in 0..MAX_STEPS_PER_TICK {
                let Some(q) = self.players.get_mut(&sid).and_then(|p| p.inputs.pop_front()) else { break };
                self.step_frame(sid, q, dt);
            }
        }

        // 2. driven cars mirror their drivers
        self.mirror_driven_cars();

        // 3-5. AI (the garbage truck's own first: it's a car too), free bodies, everything that hits everything
        self.garbage_step(dt);
        self.traffic_step(dt);
        self.peds_step(dt);
        self.step_collisions(dt);
        self.bins_step();
        self.sewers_step();
        self.gulls_step(dt);

        // 6. grenades (one thrown this step starts flying next step: its launch state is the one the thrower predicted)
        self.step_grenades(dt);

        // 7. pickups come back (grabbing one happens inside the shared step), never in the fumes; loose loot lands, and goes
        self.loot_step();
        let keys: Vec<u32> = self.pickups.iter().filter(|(_, pk)| !pk.active && !pk.loose).map(|(k, _)| *k).collect();
        for key in keys {
            let at = self.pickup_respawn.get(&key).copied().unwrap_or(0.0);
            let allowed = self.pickups.get(&key).is_some_and(|pk| self.pickup_allowed(pk));
            if self.now >= at && allowed {
                if let Some(pk) = self.pickups.get_mut(&key) {
                    pk.active = true;
                }
            }
        }

        // 8. respawns (only outside a round)
        if self.respawns_on() {
            let due: Vec<i32> = self.players.iter().filter(|(_, p)| p.respawn_at.is_some_and(|at| self.now >= at)).map(|(sid, _)| *sid).collect();
            for sid in due {
                if let Some(p) = self.players.get_mut(&sid) {
                    p.respawn_at = None;
                }
                self.spawn_player(sid, None);
            }
        }

        // 9. the round (after all of this step's damage), then who sees what
        self.br_post_step(dt);
        self.interest_step();
        self.publish();
        self.record_rewind();
    }

    fn mirror_driven_cars(&mut self) {
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            let Some(p) = self.players.get(&sid) else { continue };
            if p.motion.mode != mode::DRIVING {
                continue;
            }
            let (s, lights) = (p.motion, p.lights);
            let Some(car) = self.car_mut(s.veh) else { continue };
            if car.driver != sid {
                continue;
            }
            car.x = s.x;
            car.z = s.z;
            car.y = s.y;
            car.vx = s.vx;
            car.vz = s.vz;
            car.yaw += step::wrap_angle(s.yaw - car.yaw);
            car.steer = s.steer;
            car.lights = lights;
            car.vy = s.vy;
            car.yaw_rate = s.yaw_rate;
        }
    }

    fn step_grenades(&mut self, dt: f64) {
        let town = self.town.clone();
        let mut i = 0;
        while i < self.grenades.len() {
            let now = self.now;
            let g = &mut self.grenades[i];
            if g.born_ms != now {
                step_grenade(&town, &mut g.g, dt);
            }
            if now - g.born_ms >= GRENADE_FUSE_MS {
                let g = self.grenades.remove(i);
                self.grenades_st.remove(grenade_eid(g.key as i32));
                let w = WEAPONS[weapon::GRENADE as usize];
                self.explode(g.g.x, g.g.y, g.g.z, w.range, w.damage, g.owner, false);
            } else {
                i += 1;
            }
        }
    }

    // ------------------------------------------------------------------ one player frame
    fn step_frame(&mut self, sid: i32, q: Queued, dt: f64) {
        let Some(p) = self.players.get(&sid) else { return };
        let (prev_mode, prev_veh, mut s) = (p.motion.mode, p.motion.veh, p.motion);
        let mut ctx = SimCtx::new(dt, q.stamp);
        ctx.frozen = self.round_frozen(q.stamp);
        let town = self.town.clone();
        let (ev, taken) = {
            let world = ServerWorld::new(self, sid);
            let ev = step::step_player(&town, &mut ctx, &mut s, &q.cmd, &world);
            (ev, world.taken())
        };
        let Some(p) = self.players.get_mut(&sid) else { return };
        p.motion = s;
        p.aim = q.cmd.aim;
        if s.mode == mode::DRIVING {
            p.lights = car_lights(&s, &q.cmd);
        }
        if ctx.picked >= 0 {
            self.take_pickup(sid, ctx.picked as u32);
        }
        // down a manhole, up out of one, and the ones scurried under on the way (they rattle)
        if ev & EV_SEWER != 0 && ctx.hole >= 0 {
            self.sewers_on_dive(sid, ctx.hole);
        }
        if ev & EV_UNSEWER != 0 && ctx.hole >= 0 {
            self.sewers_on_climb(sid, ctx.hole);
        }
        if !ctx.rattled.is_empty() {
            self.sewers_rattle(sid, &ctx.rattled);
        }
        // a gull's doings: a dropping, loot snatched and let go of
        if ev & EV_POOP != 0 {
            if let Some(d) = ctx.poop {
                self.gulls_poop(sid, d);
            }
        }
        if ev & EV_SNATCH != 0 && ctx.snatched >= 0 {
            self.loot_snatch(sid, ctx.snatched as u32);
        }
        if ev & EV_DROP != 0 {
            if let Some((d, _)) = ctx.dropped {
                self.loot_drop(sid, d);
            }
        }
        // right away: the next input (anyone's) already finds the post lying there
        for k in &ctx.knocked {
            self.poles_knock(k.i, k.fall);
        }
        // and the townsfolk our car ran over are flying before anyone's next input
        let veh = self.players.get(&sid).map_or(-1, |p| p.motion.veh);
        for h in &ctx.run_over {
            self.run_over(sid, veh, h, q.stamp);
        }
        self.after_player_step(sid, ev, prev_mode, prev_veh, q, taken, ctx.thrown);
    }

    #[allow(clippy::too_many_arguments)]
    fn after_player_step(&mut self, sid: i32, ev: u32, prev_mode: i32, prev_veh: i32, q: Queued, taken: i32, thrown: Option<GrenadeLike>) {
        let Some(p) = self.players.get(&sid) else { return };
        let s = p.motion;
        if ev & EV_ENTER != 0 {
            match self.car(s.veh) {
                Some(car) if car.state != 2 => self.take_car(sid, s.veh),
                _ => {
                    // rejected: the client will reconcile back onto its feet
                    if let Some(p) = self.players.get_mut(&sid) {
                        p.motion.mode = mode::FOOT;
                        p.motion.veh = -1;
                    }
                }
            }
        }
        if ev & EV_EXIT != 0 && prev_mode == mode::DRIVING {
            let now = self.now;
            if let Some(car) = self.car_mut(prev_veh) {
                if car.driver == sid {
                    car.driver = NOBODY;
                    car.idle_since = now;
                }
            }
        }
        if ev & EV_TRAIN_HIT != 0 {
            if s.mode == mode::DRIVING {
                self.damage_car(s.veh, 70.0, sid);
                let riders: Vec<i32> = self.players.iter().filter(|(_, o)| o.motion.mode == mode::ROOF && o.motion.veh == s.veh).map(|(k, _)| *k).collect();
                for r in riders {
                    self.knock(r, s.vx * 0.8, 11.0, s.vz * 0.8, ticks(1.6));
                }
                self.damage_player(sid, 25.0, Some(sid), "train", -1);
            } else {
                self.damage_player(sid, 45.0, Some(sid), "train", -1);
            }
        }
        if ev & EV_CRASH != 0 && s.mode == mode::DRIVING {
            self.damage_car(s.veh, 4.0, sid);
        }
        // a trash can it drives through (cars don't stop at them): lid off, and out pops whoever was in it
        if s.mode == mode::DRIVING && s.y < 1.0 && s.vx * s.vx + s.vz * s.vz >= LOOSE_KNOCK_SPEED * LOOSE_KNOCK_SPEED {
            if let Some(car) = self.car(s.veh) {
                let t = CAR_TYPES[car.kind];
                self.bins_ram(s.x, s.z, s.yaw, t.half_w, t.half_l, sid);
            }
        }
        // trash cans: in (others stop getting you once they've seen the dive), out, or someone's in there already
        if ev & EV_HIDE != 0 {
            self.bins_on_hide(sid);
        }
        if ev & EV_UNHIDE != 0 && prev_mode == mode::HIDDEN {
            self.bins_on_unhide(sid, prev_veh);
        }
        if taken >= 0 && ev & (EV_HIDE | EV_ENTER | EV_CLIMB) == 0 {
            self.bins_knock(taken, sid);
        }
        // (only a raccoon in the round shoots: out of it, nothing it does can hurt anyone)
        if ev & (EV_FIRE | EV_PUNCH) != 0 && (self.respawns_on() || self.is_playing(sid)) {
            self.fire(sid, q.cmd.aim, q.cmd.pitch / AIM_Q, q.eye, q.stamp, q.number);
        }
        if ev & EV_THROW != 0 {
            if let Some(g) = thrown {
                self.throw_grenade(sid, g, q.number);
            }
        }
    }

    // ------------------------------------------------------------------ pickups
    /// The shared step emptied a loot can (its ammo, or a coffee's zoomies, are already in) or a snack (the heal is ours).
    fn take_pickup(&mut self, sid: i32, key: u32) {
        let Some(pk) = self.pickups.get(&key) else { return };
        let (kind, loose) = (pk.kind, pk.loose);
        if kind == PICKUP_FOOD {
            if let Some(p) = self.players.get_mut(&sid) {
                p.hp = (p.hp + FOOD_HP as i32).min(PLAYER_MAX_HP as i32);
            }
        }
        // loose loot is had once; a can refills
        if loose {
            self.loot_take(key);
        } else {
            self.empty_can(key);
        }
    }

    /// Loot can `key` was emptied (looted, or a gull snatched its loot): it refills a while later.
    pub fn empty_can(&mut self, key: u32) {
        let now = self.now;
        let Some(pk) = self.pickups.get_mut(&key) else { return };
        pk.active = false;
        let wait = match pk.kind {
            PICKUP_FOOD => FOOD_RESPAWN_MS,
            PICKUP_ZOOMIES => ZOOMIES_RESPAWN_MS,
            _ => PICKUP_RESPAWN_MS,
        };
        self.pickup_respawn.insert(key, now + wait);
    }

    // ------------------------------------------------------------------ cars
    pub fn car(&self, id: i32) -> Option<&CarRt> {
        usize::try_from(id - 1).ok().and_then(|i| self.cars.get(i))
    }

    pub fn car_mut(&mut self, id: i32) -> Option<&mut CarRt> {
        usize::try_from(id - 1).ok().and_then(|i| self.cars.get_mut(i))
    }

    /// `sid` takes the wheel of car `id`, yanking out whoever was driving.
    fn take_car(&mut self, sid: i32, id: i32) {
        let Some(car) = self.car(id) else { return };
        let (prev, kind) = (car.driver, car.kind);
        let name = self.players.get(&sid).map_or(String::new(), |p| p.name.clone());
        let t = CAR_TYPES[kind];
        if prev == NPC_DRIVER {
            self.peds_eject_driver(id);
            let an = if t.name.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
            self.feed(format!("{name} stole {an} {}!", t.name), t.model);
        } else if prev != NOBODY && prev != sid {
            let victim_name = self.players.get(&prev).filter(|v| v.motion.mode == mode::DRIVING && v.motion.veh == id).map(|v| v.name.clone());
            if let Some(vn) = victim_name {
                if let Some(v) = self.players.get_mut(&prev) {
                    let v = &mut v.motion;
                    let (lx, lz) = (v.yaw.cos(), -v.yaw.sin());
                    v.mode = mode::KNOCKED;
                    v.timer = ticks(1.2);
                    v.veh = -1;
                    v.x += lx * 1.8;
                    v.z += lz * 1.8;
                    v.vx = lx * 6.0;
                    v.vz = lz * 6.0;
                    v.vy = 5.0;
                    v.grounded = false;
                }
                self.feed(format!("{name} carjacked {vn}!"), t.model);
            }
        }
        if let Some(car) = self.car_mut(id) {
            car.driver = sid;
            car.ai = None;
        }
    }

    /// The driver is gone: the car keeps rolling on its own.
    pub fn release_car(&mut self, sid: i32) {
        let Some(p) = self.players.get(&sid) else { return };
        let veh = p.motion.veh;
        let now = self.now;
        if let Some(car) = self.car_mut(veh) {
            if car.driver != NPC_DRIVER {
                car.driver = NOBODY;
                car.idle_since = now;
            }
        }
    }

    /// `sid` let go of a stink bomb on their input `seq`: `launch` is what the shared step computed.
    pub fn throw_grenade(&mut self, sid: i32, launch: GrenadeLike, seq: u32) {
        self.grenade_seq += 1;
        let key = self.grenade_seq;
        let born_ms = self.now;
        self.grenades.push(GrenadeRt { key, g: launch, owner: sid, seq, born_ms });
        self.publish_grenade_now(key);
        // straight into nearby views: the thrower's predicted grenade hands off to this one
        self.add_near(grenade_eid(key as i32), launch.x, launch.z);
    }

    // ------------------------------------------------------------------ players
    /// A fresh life at `spot` (a random sidewalk corner by default). Clients reset their prediction (`life`).
    pub fn spawn_player(&mut self, sid: i32, spot: Option<(f64, f64)>) {
        let (sx, sz) = spot.unwrap_or_else(|| {
            let n = self.town.city.spawns.len();
            let s = self.town.city.spawns[(self.rng.next_f64() * n as f64).floor() as usize % n];
            (s.x, s.z)
        });
        let x = sx + (self.rand() - 0.5) * 2.0;
        let z = sz + (self.rand() - 0.5) * 2.0;
        let Some(p) = self.players.get_mut(&sid) else { return };
        let s = &mut p.motion;
        s.x = x;
        s.z = z;
        s.y = 0.0;
        s.vx = 0.0;
        s.vy = 0.0;
        s.vz = 0.0;
        s.mode = mode::FOOT;
        s.veh = -1;
        s.lx = 0.0;
        s.ly = 0.0;
        s.lz = 0.0;
        s.lyaw = 0.0;
        s.steer = 0.0;
        s.yaw_rate = 0.0;
        s.grounded = true;
        p.hp = PLAYER_MAX_HP as i32;
        s.weapon = weapon::PISTOL;
        s.ammo1 = 24;
        s.ammo2 = 0;
        s.ammo3 = 0;
        s.ammo4 = 1;
        s.cd = 0;
        s.timer = 0;
        s.zoomies = 0;
        s.charge = 0;
        s.coyote = 0;
        s.stench = 0;
        p.life = p.life.wrapping_add(1);
        p.inputs.clear();
        s.commit_f32();
    }

    /// Out of the game until the next round: an inert body off the map (never in anyone's view).
    pub fn park(&mut self, sid: i32) {
        if self.players.get(&sid).is_some_and(|p| p.motion.mode == mode::DRIVING) {
            self.release_car(sid);
        }
        let Some(p) = self.players.get_mut(&sid) else { return };
        let s = &mut p.motion;
        s.x = PARK_X;
        s.z = PARK_Z;
        s.y = 0.0;
        s.vx = 0.0;
        s.vy = 0.0;
        s.vz = 0.0;
        s.mode = mode::DEAD;
        s.veh = -1;
        s.grounded = true;
        p.hp = PLAYER_MAX_HP as i32;
        s.cd = 0;
        s.timer = 0;
        s.zoomies = 0;
        s.charge = 0;
        s.coyote = 0;
        s.stench = 0;
        p.life = p.life.wrapping_add(1);
        s.commit_f32();
    }

    /// `by`: who gets the kill (`NOBODY` for nobody).
    pub fn kill_player(&mut self, sid: i32, by: i32) {
        if self.players.get(&sid).is_some_and(|p| p.motion.mode == mode::DRIVING) {
            self.release_car(sid);
        }
        let respawns = self.respawns_on();
        let now = self.now;
        if let Some(p) = self.players.get_mut(&sid) {
            p.motion.mode = mode::DEAD;
            p.motion.veh = -1;
            p.hp = 0;
            if respawns {
                p.respawn_at = Some(now + RESPAWN_MS);
            }
        }
        if let Some(info) = self.roster.get_mut(&sid) {
            info.deaths += 1;
        }
        if !respawns {
            self.br_on_eliminated(sid, by);
        }
    }

    /// A new round: put the town back the way it was (car ids stay the same).
    pub fn reset_world(&mut self) {
        let drivers: Vec<i32> = self.players.iter().filter(|(_, p)| p.motion.mode == mode::DRIVING).map(|(k, _)| *k).collect();
        for sid in drivers {
            self.release_car(sid);
        }
        self.traffic_reset_all();
        self.peds_reset_all();
        let keys: Vec<u32> = self.grenades.iter().map(|g| g.key).collect();
        for k in keys {
            self.grenades_st.remove(grenade_eid(k as i32));
        }
        self.grenades.clear();
        for pk in self.pickups.values_mut() {
            pk.active = true;
        }
        self.pickup_respawn.clear();
        for p in self.players.values_mut() {
            p.respawn_at = None;
        }
        self.bump_until.clear();
        self.bins_reset();
        self.poles_reset();
        self.sewers_reset();
        self.loot_reset();
        self.gulls_reset();
        self.garbage_reset();
    }

    pub fn new_car(&mut self, kind: usize, x: f64, z: f64, yaw: f64) -> i32 {
        let id = self.cars.len() as i32 + 1;
        let t = CAR_TYPES[kind];
        let paint = t.paint[(self.rand() * t.paint.len() as f64).floor() as usize % t.paint.len()];
        self.cars.push(CarRt {
            id,
            kind,
            paint,
            x,
            y: 0.0,
            z,
            vx: 0.0,
            vz: 0.0,
            yaw,
            steer: 0.0,
            lights: 0,
            driver: NOBODY,
            hp: CAR_MAX_HP,
            state: 0,
            siren: false,
            vy: 0.0,
            yaw_rate: 0.0,
            ai: None,
            idle_since: 0.0,
            burn_until: 0.0,
            wreck_until: 0.0,
            last_hit_by: NOBODY,
            siren_until: 0.0,
            truck: kind == CAR_GARBAGE,
            home: false,
        });
        id
    }

    // ------------------------------------------------------------------ client messages
    /// H: the horn (and a siren toggle on pest control and the garbage truck).
    pub fn honk(&mut self, sid: i32) {
        let Some(p) = self.players.get(&sid) else { return };
        if p.motion.mode != mode::DRIVING {
            return;
        }
        let (veh, x, z) = (p.motion.veh, p.motion.x, p.motion.z);
        self.broadcast_near(&ServerMsg::Honk { id: veh }, x, z, NEAR_EVENTS, Some(sid));
        let now = self.now;
        if let Some(car) = self.car_mut(veh) {
            if car.kind == 2 || car.kind == CAR_GARBAGE {
                car.siren = !car.siren;
                car.siren_until = if car.siren { now + 60000.0 } else { 0.0 };
            }
        }
    }

    /// T: a butt-wiggle and a chitter for whoever is around. From inside a trash can it gives you away.
    pub fn taunt(&mut self, sid: i32) {
        let now = self.now;
        let Some(p) = self.players.get_mut(&sid) else { return };
        let m = p.motion.mode;
        if m == mode::DEAD || m == mode::KNOCKED || m == mode::DRIVING || now < p.taunt_at {
            return;
        }
        p.taunt_at = now + TAUNT_MS;
        let (x, z, veh, lz) = (p.motion.x, p.motion.z, p.motion.veh, p.motion.lz);
        let can = if m == mode::HIDDEN { veh } else { -1 };
        let manhole = if m == mode::SEWER { lz as i32 } else { -1 };
        self.broadcast_near(&ServerMsg::Taunt { s: sid, can, manhole }, x, z, NEAR_EVENTS, Some(sid));
    }

    /// V, out of the round: fly about as a gull (`on`), or watch someone instead.
    pub fn gull_toggle_msg(&mut self, sid: i32, on: bool) {
        let Some(info) = self.roster.get(&sid) else { return };
        if info.status == player_status::PLAYING {
            return;
        }
        if self.gulls_toggle(sid, on) {
            self.interest_update(sid);
        }
    }

    // ------------------------------------------------------------------ projection
    /// Project the runtime state onto the synced trackers (they diff it and send what changed).
    pub fn publish(&mut self) {
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for id in ids {
            // (filled in place: the strings are only copied when they change)
            if self.players_st.get(id).is_none() {
                self.players_st.insert(id, PlayerSt::default());
            }
            let p = &self.players[&id];
            if let Some(st) = self.players_st.get_mut(id) {
                fill_player_st(st, p);
            }
            if self.roster_st.get(roster_eid(id)).is_none() {
                self.roster_st.insert(roster_eid(id), RosterSt::default());
            }
            let i = &self.roster[&id];
            if let Some(st) = self.roster_st.get_mut(roster_eid(id)) {
                fill_roster_st(st, i);
            }
        }
        for i in 0..self.cars.len() {
            let st = self.car_st(i);
            let eid = car_eid(self.cars[i].id);
            match self.cars_st.get_mut(eid) {
                Some(slot) => *slot = st,
                None => self.cars_st.insert(eid, st),
            }
        }
        for i in 0..self.npcs.len() {
            let st = self.npc_st(i);
            let eid = npc_eid(i as i32);
            match self.npcs_st.get_mut(eid) {
                Some(slot) => *slot = st,
                None => self.npcs_st.insert(eid, st),
            }
        }
        let keys: Vec<i32> = self.grenades.iter().map(|g| g.key as i32).collect();
        for k in keys {
            self.publish_grenade_now(k as u32);
        }
        self.publish_pickups();
        self.publish_bins_poles_holes();
        self.publish_round();
    }

    fn car_st(&self, i: usize) -> CarSt {
        let c = &self.cars[i];
        CarSt {
            id: c.id as u16,
            kind: c.kind as u8,
            paint: c.paint,
            x: c.x as f32,
            y: c.y as f32,
            z: c.z as f32,
            vx: c.vx as f32,
            vz: c.vz as f32,
            yaw: c.yaw as f32,
            steer: c.steer as f32,
            lights: c.lights as u8,
            driver: c.driver,
            hp: c.hp.round().clamp(0.0, 255.0) as u8,
            state: c.state as u8,
            siren: c.siren,
        }
    }

    fn npc_st(&self, i: usize) -> NpcSt {
        let n = &self.npcs[i];
        NpcSt { x: n.x as f32, y: n.y as f32, z: n.z as f32, vx: n.vx as f32, vy: n.vy as f32, vz: n.vz as f32, yaw: n.yaw as f32, state: n.state as u8, look: n.look }
    }

    pub fn publish_grenade_now(&mut self, key: u32) {
        let Some(g) = self.grenades.iter().find(|g| g.key == key) else { return };
        let st = GrenadeSt { x: g.g.x as f32, y: g.g.y as f32, z: g.g.z as f32, vx: g.g.vx as f32, vy: g.g.vy as f32, vz: g.g.vz as f32, owner: g.owner, seq: g.seq, born_ms: g.born_ms };
        let eid = grenade_eid(key as i32);
        match self.grenades_st.get_mut(eid) {
            Some(slot) => *slot = st,
            None => self.grenades_st.insert(eid, st),
        }
    }

    fn publish_pickups(&mut self) {
        let keys: Vec<u32> = self.pickups.keys().copied().collect();
        for k in keys {
            let pk = &self.pickups[&k];
            let st = PickupSt { x: pk.x as f32, y: pk.y as f32, z: pk.z as f32, kind: pk.kind as u8, active: pk.active, loose: pk.loose, carrier: pk.carrier, ox: pk.ox as f32, oy: pk.oy as f32, oz: pk.oz as f32, at: pk.at };
            let eid = pickup_eid(k as i32);
            match self.pickups_st.get_mut(eid) {
                Some(slot) => *slot = st,
                None => self.pickups_st.insert(eid, st),
            }
        }
    }

    fn publish_bins_poles_holes(&mut self) {
        for i in 0..self.bins.lid_off.len() {
            let st = BinSt { lid_off: self.bins.lid_off[i], lid_yaw: self.bins.lid_yaw[i] as f32 };
            let eid = bin_eid(i as i32);
            match self.bins_st.get_mut(eid) {
                Some(slot) => *slot = st,
                None => self.bins_st.insert(eid, st),
            }
        }
        // (only the fallen are sent)
        for (&i, &fall) in &self.poles.down {
            let eid = pole_eid(i as i32);
            let st = PoleSt { fall: (fall & 255) as u8 };
            if self.poles_st.get(eid).is_none() {
                self.poles_st.insert(eid, st);
            }
        }
        for (&i, &lid) in &self.sewers.open {
            let eid = hole_eid(i as i32);
            match self.holes_st.get_mut(eid) {
                Some(slot) => slot.lid = lid,
                None => self.holes_st.insert(eid, HoleSt { lid }),
            }
        }
    }

    fn publish_round(&mut self) {
        let r = &self.round;
        let z = &r.zone;
        let st = &mut self.round_st.state;
        st.phase = r.phase as u8;
        st.number = r.number;
        st.go_at = r.go_at;
        st.ends_at = r.ends_at;
        st.stop_at = r.stop_at;
        st.pace = r.pace as f32;
        st.entrants = r.entrants.clamp(0, 255) as u8;
        st.alive = r.alive.clamp(0, 255) as u8;
        st.winner = r.winner;
        if st.winner_name != r.winner_name {
            st.winner_name = r.winner_name.clone();
        }
        st.zx0 = z.x0 as f32;
        st.zz0 = z.z0 as f32;
        st.zr0 = z.r0 as f32;
        st.zx1 = z.x1 as f32;
        st.zz1 = z.z1 as f32;
        st.zr1 = z.r1 as f32;
        st.shrink_at = z.shrink_at;
        st.done_at = z.done_at;
        st.zstage = z.stage as u8;
        let g = &self.garbage;
        let gs = &mut self.garbage_st.state;
        gs.phase = g.phase as u8;
        gs.x = g.x as f32;
        gs.z = g.z as f32;
        gs.yaw = g.yaw as f32;
        gs.at = g.at;
        gs.truck = g.truck as u16;
    }

    /// Record this tick's poses for lag compensation (players, cars, townsfolk).
    pub fn record_rewind(&mut self) {
        for (&id, p) in &self.players {
            let s = &p.motion;
            self.host.rewind_record(id, engine_sdk::Vec3::new(s.x as f32, s.y as f32, s.z as f32), s.yaw as f32);
        }
        for c in &self.cars {
            self.host.rewind_record(car_eid(c.id), engine_sdk::Vec3::new(c.x as f32, c.y as f32, c.z as f32), c.yaw as f32);
        }
        for (i, n) in self.npcs.iter().enumerate() {
            self.host.rewind_record(npc_eid(i as i32), engine_sdk::Vec3::new(n.x as f32, n.y as f32, n.z as f32), n.yaw as f32);
        }
    }

    pub fn queued(&self, sid: i32) -> usize {
        self.players.get(&sid).map_or(0, |p| p.inputs.len())
    }
}

/// The synced projection of a raccoon, written over `st`.
fn fill_player_st(st: &mut PlayerSt, p: &Player) {
    let s = &p.motion;
    st.x = s.x as f32;
    st.y = s.y as f32;
    st.z = s.z as f32;
    st.vx = s.vx as f32;
    st.vy = s.vy as f32;
    st.vz = s.vz as f32;
    st.yaw = s.yaw as f32;
    st.mode = s.mode as u8;
    st.veh = s.veh as i16;
    st.lx = s.lx as f32;
    st.ly = s.ly as f32;
    st.lz = s.lz as f32;
    st.lyaw = s.lyaw as f32;
    st.steer = s.steer as f32;
    st.yaw_rate = s.yaw_rate as f32;
    st.grounded = s.grounded;
    st.weapon = s.weapon as u8;
    st.ammo1 = s.ammo1.clamp(0, 0xffff) as u16;
    st.ammo2 = s.ammo2.clamp(0, 0xffff) as u16;
    st.ammo3 = s.ammo3.clamp(0, 0xffff) as u16;
    st.ammo4 = s.ammo4.clamp(0, 0xffff) as u16;
    st.cd = s.cd.clamp(0, 255) as u8;
    st.timer = s.timer.clamp(0, 0xffff) as u16;
    st.zoomies = s.zoomies.clamp(0, 0xffff) as u16;
    st.charge = s.charge.clamp(0, 255) as u8;
    st.coyote = s.coyote.clamp(0, 255) as u8;
    st.stench = s.stench.clamp(0, 0xffff) as u16;
    st.aim = p.aim as f32;
    if st.name != p.name {
        st.name.clone_from(&p.name);
    }
    st.look = p.look;
    st.hp = p.hp.clamp(0, 255) as u8;
    st.life = p.life;
    st.aoi = p.aoi;
}

fn fill_roster_st(st: &mut RosterSt, i: &Info) {
    if st.name != i.name {
        st.name.clone_from(&i.name);
    }
    st.look = i.look;
    st.connected = i.connected;
    st.status = i.status as u8;
    st.place = i.place as u8;
    st.wins = i.wins as u16;
    st.killed_by = i.killed_by;
    st.round_kills = i.round_kills as u8;
    st.kills = i.kills as u16;
    st.deaths = i.deaths as u16;
    st.score = i.score as u32;
}
