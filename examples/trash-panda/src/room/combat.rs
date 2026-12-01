//! Combat (port of `Combat.ts`): hitscan guns, the paw slap, damage and knock-outs, explosions,
//! run-overs and car-vs-car / train collisions.
//!
//! Shots are judged against the world as the shooter saw it: every target is rewound to the
//! shooter's render time with the host's lag compensation (`Host::rewind_at`, fed by
//! `rewind_record_pose` every tick). Only what the shooter's client was sent (their `StateView`)
//! can be hit: a gun outreaches the interest radius, so someone in range may not be on screen.

use crate::room::host::Host;
use engine_sdk::Client;
use crate::sim::consts::*;
use crate::sim::hitscan::*;
use crate::sim::step::{wrap_angle, RunOver};
use crate::sim::town::{circle_obb, Pen, BIN_R};
use crate::sim::train::{train_car_pose, CarPose};

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::state::model::*;
use crate::room::msg::ServerMsg;

#[derive(Debug, Clone, Copy)]
enum Target {
    Player(i32),
    Gull(i32),
    Npc(usize),
    Car(i32),
}

impl TownRoom {
    /// Where the shooter saw entity `eid` (its rewound position), or `fallback` when the host has no record.
    fn seen_at(&self, eid: i32, shooter: i32, fallback: (f64, f64, f64)) -> (f64, f64, f64) {
        match self.host.rewind_at(eid, shooter) {
            Some(v) => (f64::from(v.x), f64::from(v.y), f64::from(v.z)),
            None => fallback,
        }
    }

    /// Is entity `eid` on `sid`'s screen (sent to them)?
    pub fn sees(&self, sid: i32, eid: i32) -> bool {
        self.view.is_visible(Client::new(sid), eid)
    }

    /// Where `q` was on the shooter's screen (its feet). Drivers are inside their car (the car takes the
    /// hit), and hiders inside their trash can (the can does).
    fn seen_player(&self, q: i32, shooter: i32) -> Option<(f64, f64, f64)> {
        let p = self.players.get(&q)?;
        let s = &p.motion;
        match s.mode {
            mode::DRIVING | mode::HIDDEN | mode::SEWER => None,
            // (riders' world x/z are kept fresh by their own steps: the recorded position is where they were)
            _ => Some(self.seen_at(q, shooter, (s.x, s.y, s.z))),
        }
    }

    /// Hitscan along `aim` (yaw) and `pitch` (up, rad: where the shooter's crosshair was), from the gun or
    /// (`eye`: over the raccoon's back) the crosshair's line over its head.
    pub fn fire(&mut self, sid: i32, aim: f64, pitch: f64, eye: bool, time: f64, tick: u32) {
        let Some(p) = self.players.get(&sid) else { return };
        let s = p.motion;
        if s.weapon == weapon::FISTS {
            return self.melee(sid, aim, time, tick);
        }
        let w = *weapon_def(s.weapon);
        let town = self.town.clone();
        let (ox, oz) = (s.x, s.z);
        let oy = shot_height(&town, s.x, s.y, s.z, s.mode == mode::DRIVING, eye);
        // (as sent to everyone watching: they trace the pellets from it themselves)
        let yaw = (shot_yaw(aim, s.weapon, i64::from(tick)) * AIM_Q).round() / AIM_Q;

        // everything the shot could hit, where the shooter saw it
        let mut targets: Vec<ShotTarget> = Vec::new();
        let mut what: Vec<Target> = Vec::new();
        for (&qsid, q) in &self.players {
            if qsid == sid || q.motion.mode == mode::DEAD || !self.sees(sid, qsid) {
                continue;
            }
            // (a gull is a small target up in the air: a hit shoos it)
            let Some(pos) = self.seen_player(qsid, sid) else { continue };
            if q.motion.mode == mode::GULL {
                targets.push(gull_target(pos.0, pos.1, pos.2));
                what.push(Target::Gull(qsid));
                continue;
            }
            targets.push(ShotTarget { x: pos.0, z: pos.2, y0: pos.1, y1: pos.1 + RACCOON_TOP, y: pos.1 + 0.9, r: PLAYER_RADIUS + 0.2, ..Default::default() });
            what.push(Target::Player(qsid));
        }
        for (i, n) in self.npcs.iter().enumerate() {
            if n.state > npc_state::FLYING || !self.sees(sid, npc_eid(i as i32)) {
                continue;
            }
            let pos = self.seen_at(npc_eid(i as i32), sid, (n.x, n.y, n.z));
            targets.push(ShotTarget { x: pos.0, z: pos.2, y0: pos.1, y1: pos.1 + TOWNSFOLK_TOP, y: pos.1 + 0.8, r: 0.5, ..Default::default() });
            what.push(Target::Npc(i));
        }
        for c in &self.cars {
            if c.state == 2 || (s.mode == mode::DRIVING && c.id == s.veh) || !self.sees(sid, car_eid(c.id)) {
                continue;
            }
            let t = CAR_TYPES[c.kind];
            let pos = if c.driver == sid { (c.x, c.y, c.z) } else { self.seen_at(car_eid(c.id), sid, (c.x, c.y, c.z)) };
            targets.push(ShotTarget { x: pos.0, z: pos.2, y0: c.y, y1: c.y + t.roof, y: c.y + t.roof * 0.55, r: 0.0, yaw: c.yaw, hw: Some(t.half_w), hl: t.half_l });
            what.push(Target::Car(c.id));
        }

        // each pellet: where it went (pellets in one target add up, and it takes them once, below)
        let mut pellets = vec![0i32; targets.len()];
        let mut damage = vec![0.0f64; targets.len()];
        let mut bins: Vec<i32> = Vec::new();
        let mut pellet = Pellet::default();
        for k in 0..w.pellets {
            let (dyaw, dpitch) = pellet_dir(yaw, pitch, s.weapon, k);
            trace_pellet(&town, ox, oy, oz, dyaw, dpitch, w.range, &targets, &mut pellet);
            // a trash can: its lid flies off, and if someone hides in it, out they pop (unhurt: the can took it)
            if pellet.bin >= 0 && !bins.contains(&pellet.bin) {
                bins.push(pellet.bin);
                self.bins_hit(pellet.bin, sid, dyaw.sin(), dyaw.cos());
            }
            if pellet.target < 0 {
                continue;
            }
            pellets[pellet.target as usize] += 1;
            damage[pellet.target as usize] += pellet_damage(s.weapon, pellet.t);
        }
        let blast = w.pellets > 1;
        let mut hits = 0;
        for i in 0..targets.len() {
            let n = pellets[i];
            if n == 0 {
                continue;
            }
            hits += 1;
            // (pushed away from the shooter)
            let (tx, tz) = (targets[i].x - ox, targets[i].z - oz);
            let tl = tx.hypot(tz).max(1e-12);
            let (ux, uz) = if tl > 0.01 { (tx / tl, tz / tl) } else { (yaw.sin(), yaw.cos()) };
            match what[i] {
                Target::Gull(q) => self.gulls_shoo(q, sid, ux, uz),
                Target::Player(q) => {
                    self.damage_player(q, damage[i], Some(sid), w.name, -1);
                    // a blast: most of it in you knocks you off your feet; less doesn't shove you at all.
                    // A gun's single pellet nudges, as ever.
                    if blast {
                        if n >= BLAST_KNOCKDOWN {
                            let nf = f64::from(n);
                            self.knock(q, ux * 1.8 * nf, 3.0 + 0.5 * nf, uz * 1.8 * nf, ticks(0.8));
                        }
                    } else if let Some(qp) = self.players.get_mut(&q) {
                        if qp.motion.mode == mode::FOOT {
                            qp.motion.vx += ux * w.knockback;
                            qp.motion.vz += uz * w.knockback;
                        }
                    }
                }
                Target::Npc(ni) => {
                    let nf = f64::from(n);
                    let push = 2.0 + if blast { 1.5 * nf } else { w.knockback };
                    self.peds_launch(ni, ux * push, 3.5 + if blast { 0.3 * nf } else { 0.0 }, uz * push);
                    let (nx, nz) = (self.npcs[ni].x, self.npcs[ni].z);
                    self.reward(sid, 10, nx, nz);
                }
                Target::Car(cid) => self.damage_car(cid, damage[i], sid),
            }
        }

        self.peds_scare(ox, oz, 22.0);
        // only the aim (cm, 1/AIM_Q rad): the pellets are traced from it by everyone watching
        let cm = |v: f64| (v * 100.0).round() as i32;
        let msg = ServerMsg::Shot { s: sid, weapon: s.weapon as u8, ox: cm(ox), oy: cm(oy), oz: cm(oz), yaw: (yaw * AIM_Q).round() as i32, pitch: (pitch * AIM_Q).round() as i32 };
        self.broadcast_near(&msg, ox, oz, NEAR_EVENTS, Some(sid));
        if hits > 0 {
            self.send_to(sid, ServerMsg::Hit { t: tick });
        }
    }

    /// Fists: a short cone in front of the puncher, also lag compensated.
    fn melee(&mut self, sid: i32, aim: f64, time: f64, tick: u32) {
        let Some(p) = self.players.get(&sid) else { return };
        let s = p.motion;
        let (dx, dz) = (aim.sin(), aim.cos());
        let mut hit = false;
        // (r: the radius of what's in front, from its middle)
        let in_reach = |x: f64, z: f64, r: f64| {
            let (rx, rz) = (x - s.x, z - s.z);
            let along = rx * dx + rz * dz;
            let side = (rx * dz - rz * dx).abs();
            along > -0.2 && along - r < WEAPONS[0].range && side < 0.9 + r * 0.5
        };
        let _ = time;
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for q in ids {
            let Some(qp) = self.players.get(&q) else { continue };
            if q == sid || qp.motion.mode == mode::DEAD || qp.motion.mode == mode::DRIVING {
                continue;
            }
            let Some(pos) = self.seen_player(q, sid) else { continue };
            if !in_reach(pos.0, pos.2, 0.0) {
                continue;
            }
            // a gull swatted out of the air (a low one: it hovers over a paw's reach of the street)
            if qp.motion.mode == mode::GULL {
                if pos.1 - s.y > 2.2 || pos.1 < s.y - 0.5 {
                    continue;
                }
                hit = true;
                self.gulls_shoo(q, sid, dx, dz);
                continue;
            }
            if (qp.motion.y - s.y).abs() > 1.2 {
                continue;
            }
            hit = true;
            self.knock(q, dx * 7.0, 5.0, dz * 7.0, ticks(0.6));
            self.damage_player(q, WEAPONS[0].damage, Some(sid), WEAPONS[weapon::FISTS as usize].name, -1);
        }
        for i in 0..self.npcs.len() {
            let n = &self.npcs[i];
            if n.state > npc_state::FLEE {
                continue;
            }
            let pos = self.seen_at(npc_eid(i as i32), sid, (n.x, n.y, n.z));
            if !in_reach(pos.0, pos.2, 0.0) || (pos.1 - s.y).abs() > 1.2 {
                continue;
            }
            hit = true;
            let (nx, nz) = (n.x, n.z);
            self.peds_launch(i, dx * 8.0, 5.0, dz * 8.0);
            self.reward(sid, 10, nx, nz);
        }
        // a slap on a trash can knocks its lid off (and whoever's inside out)
        let town = self.town.clone();
        for (i, b) in town.city.bins.iter().enumerate() {
            if (b.y - s.y).abs() < 1.2 && in_reach(b.x, b.z, BIN_R) {
                self.bins_hit(i as i32, sid, dx, dz);
            }
        }
        if hit {
            self.send_to(sid, ServerMsg::Hit { t: tick });
        }
        self.broadcast_near(&ServerMsg::Punch { s: sid }, s.x, s.z, NEAR_EVENTS, Some(sid));
    }

    // ------------------------------------------------------------------ damage
    /// `car_kind` (≥ 0) tells the kill feed which car did it. Nobody can be hurt while a round is frozen or
    /// over, nor once out of it. A death nobody dealt (fumes, trains, falls) goes to whoever hurt the victim
    /// last, within a few seconds.
    pub fn damage_player(&mut self, qsid: i32, dmg: f64, attacker: Option<i32>, cause: &str, car_kind: i32) {
        let Some(q) = self.players.get(&qsid) else { return };
        if q.motion.mode == mode::DEAD || !self.can_hurt(qsid) {
            return;
        }
        // hurt in a trash can by something the can doesn't stop (the fumes): out you hop
        if q.motion.mode == mode::HIDDEN {
            self.bins_eject(qsid, 0.0, 0.0, false);
        }
        if let Some(a) = attacker {
            if a != qsid {
                self.br_note_hit(qsid, a);
            }
        }
        let q = self.players.get_mut(&qsid).unwrap();
        q.hp = (q.hp - dmg.round() as i32).max(0);
        if q.hp > 0 {
            return;
        }
        q.motion.vy = q.motion.vy.max(6.0);
        q.motion.grounded = false;
        let vname = q.name.clone();
        let credit = match attacker {
            Some(a) if a != qsid => a,
            _ => self.br_last_hitter(qsid),
        };
        self.kill_player(qsid, credit);
        let mut kname = String::new();
        if let Some(ki) = self.roster.get_mut(&credit) {
            ki.kills += 1;
            ki.round_kills += 1;
            ki.score += 100;
            kname = ki.name.clone();
            self.br_reward_kill(credit);
        }
        self.emit(ServerMsg::Kill { killer: kname, ks: credit, victim: vname, vs: qsid, weapon: cause.to_owned(), car: car_kind });
    }

    pub fn damage_car(&mut self, id: i32, dmg: f64, attacker: i32) {
        let now = self.now;
        let Some(car) = self.car_mut(id) else { return };
        if car.state != 0 {
            return;
        }
        car.hp = (car.hp - dmg.round()).max(0.0);
        if attacker != NOBODY {
            car.last_hit_by = attacker;
        }
        if car.hp <= 0.0 {
            car.state = 1;
            car.burn_until = now + CAR_FUSE_MS;
        }
    }

    pub fn knock(&mut self, sid: i32, vx: f64, vy: f64, vz: f64, timer: i32) {
        let Some(q) = self.players.get(&sid) else { return };
        // (nothing to knock: a body, a gull, or someone in a trash can or down the sewer that the shooter
        // saw still out, a moment ago: they take the hurt, not the shove)
        let m = q.motion.mode;
        if m == mode::DEAD || m == mode::GULL || m == mode::HIDDEN || m == mode::SEWER {
            return;
        }
        if m == mode::DRIVING {
            self.release_car(sid);
        }
        let q = &mut self.players.get_mut(&sid).unwrap().motion;
        // riders: their world x/z are kept fresh by the shared step, so they fly from where they stood
        q.mode = mode::KNOCKED;
        q.veh = -1;
        q.timer = timer;
        q.vx = vx;
        q.vy = vy;
        q.vz = vz;
        // (a hair up off whatever they stand on: a roof, the floor of a pit)
        q.y += 0.05;
        q.grounded = false;
    }

    pub fn reward(&mut self, sid: i32, pts: i64, x: f64, z: f64) {
        let Some(info) = self.roster.get_mut(&sid) else { return };
        info.score += pts;
        let r1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
        self.send_to(sid, ServerMsg::Ko { x: r1(x), z: r1(z), pts: pts as i32 });
    }

    // ------------------------------------------------------------------ explosions
    /// `car`: a car going up (a fireball) rather than a stink bomb (a green cloud).
    #[allow(clippy::too_many_arguments)]
    pub fn explode(&mut self, x: f64, y: f64, z: f64, radius: f64, damage: f64, owner: i32, car: bool) {
        let r2 = |v: f64| ((v * 100.0).round() / 100.0) as f32;
        self.broadcast_near(&ServerMsg::Boom { x: r2(x), y: r2(y), z: r2(z), r: radius as f32, car }, x, z, NEAR_BOOMS, None);
        self.peds_scare(x, z, 30.0);
        let cause = if car { "Car bomb" } else { WEAPONS[weapon::GRENADE as usize].name };
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for qsid in ids {
            let Some(q) = self.players.get(&qsid) else { continue };
            let s = q.motion;
            // (whoever hides in a trash can is behind its walls: the can takes the blast, below; down the
            // sewer, the street over them does, but a stink bomb by a manhole gasses them out)
            if s.mode == mode::DEAD || s.mode == mode::HIDDEN || s.mode == mode::SEWER {
                continue;
            }
            let (dx, dy, dz) = (s.x - x, s.y + 0.6 - y, s.z - z);
            let d = (dx * dx + dy * dy + dz * dz).sqrt();
            if d > radius {
                continue;
            }
            let f = 1.0 - d / radius;
            let hl = dx.hypot(dz).max(1e-12);
            if s.mode == mode::GULL {
                self.gulls_shoo(qsid, owner, dx, dz);
                continue;
            }
            if s.mode == mode::DRIVING {
                let has_car = self.car(s.veh).is_some();
                self.damage_car(s.veh, 130.0 * f, owner);
                let q = &mut self.players.get_mut(&qsid).unwrap().motion;
                q.vy = 4.0 + 6.0 * f;
                q.vx += (dx / hl) * 9.0 * f;
                q.vz += (dz / hl) * 9.0 * f;
                q.yaw_rate += 5.0 * f;
                q.y = q.y.max(0.05);
                let c = if has_car { "Car bomb" } else { WEAPONS[weapon::GRENADE as usize].name };
                self.damage_player(qsid, damage * f * 0.4, Some(owner), c, -1);
            } else {
                self.knock(qsid, (dx / hl) * 13.0 * f, 7.0 + 6.0 * f, (dz / hl) * 13.0 * f, ticks(1.3));
                self.damage_player(qsid, (damage * f).max(8.0), Some(owner), cause, -1);
            }
        }
        for i in 0..self.npcs.len() {
            let n = &self.npcs[i];
            if n.state == npc_state::HIDDEN {
                continue;
            }
            let (dx, dz) = (n.x - x, n.z - z);
            let d = (dx * dx + (n.y + 0.6 - y).powi(2) + dz * dz).sqrt();
            if d > radius {
                continue;
            }
            let f = 1.0 - d / radius;
            let hl = dx.hypot(dz).max(1e-12);
            let (nx, nz) = (n.x, n.z);
            self.peds_launch(i, (dx / hl) * 12.0 * f, 7.0 + 7.0 * f, (dz / hl) * 12.0 * f);
            if owner != NOBODY {
                self.reward(owner, 10, nx, nz);
            }
        }
        for ci in 0..self.cars.len() {
            let c = &self.cars[ci];
            if c.driver != NOBODY && c.driver != NPC_DRIVER {
                continue; // handled through the driver above
            }
            let (dx, dz) = (c.x - x, c.z - z);
            let d = (dx * dx + (c.y + 0.6 - y).powi(2) + dz * dz).sqrt();
            if d > radius + 1.5 {
                continue;
            }
            let f = (1.0 - d / (radius + 1.5)).max(0.0);
            let hl = dx.hypot(dz).max(1e-12);
            let spin = (self.rng.next_f64() - 0.5) * 8.0 * f;
            let id = c.id;
            self.damage_car(id, 130.0 * f, owner);
            let c = &mut self.cars[ci];
            c.vy = c.vy.max(3.0 + 7.0 * f);
            c.vx += (dx / hl) * 8.0 * f;
            c.vz += (dz / hl) * 8.0 * f;
            c.yaw_rate += spin;
            c.y = c.y.max(0.05);
        }
        // trash cans in the blast lose their lids, and pop out whoever hides in them
        let town = self.town.clone();
        for (i, b) in town.city.bins.iter().enumerate() {
            let (dx, dz) = (b.x - x, b.z - z);
            if (dx * dx + (b.y + 0.5 - y).powi(2) + dz * dz).sqrt() <= radius + BIN_R {
                self.bins_hit(i as i32, owner, dx, dz);
            }
        }
        // a manhole in it: whoever is under it is gassed out (low blasts only: not a car up on a roof)
        if y < 3.0 {
            self.sewers_blast(x, z, owner);
        }
    }

    pub fn explode_car(&mut self, id: i32) {
        let now = self.now;
        let spin = (self.rng.next_f64() - 0.5) * 6.0;
        let Some(car) = self.car_mut(id) else { return };
        car.state = 2;
        car.siren = false;
        car.wreck_until = now + 12000.0;
        car.ai = None;
        let driver = car.driver;
        car.driver = NOBODY;
        // the wreck hops into the air
        car.vy = 9.0;
        car.yaw_rate = spin;
        car.y = car.y.max(0.05);
        let (cx, cz, cyaw, owner) = (car.x, car.z, car.yaw, car.last_hit_by);
        if driver != NOBODY && driver != NPC_DRIVER {
            let driving = self.players.get(&driver).is_some_and(|p| p.motion.mode == mode::DRIVING && p.motion.veh == id);
            if driving {
                self.knock(driver, cyaw.cos() * 6.0, 9.0, -cyaw.sin() * 6.0, ticks(1.5));
                self.damage_player(driver, 70.0, if owner != NOBODY { Some(owner) } else { None }, "Car bomb", -1);
            }
        }
        if owner != NOBODY && owner != driver {
            self.reward(owner, 25, cx, cz);
        }
        self.explode(cx, 0.8, cz, 7.0, 80.0, owner, true);
    }

    /// A driver's car ran a townsperson over in the shared step: against where that driver saw them (the
    /// rewind), so it's the very hit their client predicted. They fly from there, the flight already as old
    /// as the input says.
    pub fn run_over(&mut self, sid: i32, car: i32, h: &RunOver, time: f64) {
        let key = h.key as usize;
        let Some(npc) = self.npcs.get(key) else { return };
        if npc.state > npc_state::FLEE && npc.state != npc_state::KO {
            return;
        }
        let at = time + (h.at * 1000.0) / TICK_RATE;
        self.peds_launch_from(key, h, self.now - at);
        self.reward(sid, 10, h.x, h.z);
        // (the driver's client settles its prediction with this)
        self.splat_npc(key as i32, car, at, h.x, h.y.max(0.05), h.z, h.vx, h.vy, h.vz);
    }

    /// Townsperson `key` hit by car `car` at room ms `t`: their launch, so everyone else can play it from the start.
    #[allow(clippy::too_many_arguments)]
    fn splat_npc(&self, key: i32, car: i32, t: f64, x: f64, y: f64, z: f64, vx: f64, vy: f64, vz: f64) {
        let r2 = |v: f64| ((v * 100.0).round() / 100.0) as f32;
        let r1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
        let l = vec![r2(x), r2(y), r2(z), r2(vx), r2(vy), r2(vz)];
        self.broadcast_near(&ServerMsg::Splat { x: r1(x), y: 0.6, z: r1(z), n: key, c: car, t: t.round(), s: NOBODY, l }, x, z, NEAR_EVENTS, None);
    }

    // ------------------------------------------------------------------ collisions
    pub fn step_collisions(&mut self, _dt: f64) {
        let now = self.now;
        let ncars = self.cars.len();
        // run over everything a runaway car reaches
        for c in 0..ncars {
            let car = &self.cars[c];
            let speed = car.vx.hypot(car.vz);
            if speed < RUN_OVER_SPEED || car.y > 1.2 {
                continue;
            }
            let t = CAR_TYPES[car.kind];
            let player_driven = car.driver != NOBODY && car.driver != NPC_DRIVER;
            let (cx, cz) = (car.x, car.z);
            let corner = t.half_w.hypot(t.half_l);
            let (cvx, cvz, cyaw, cid, ckind, cdriver) = (car.vx, car.vz, car.yaw, car.id, car.kind, car.driver);
            let mut pen = Pen::default();

            // run over players on foot
            let reach_q = (corner + PLAYER_RADIUS + 0.05).powi(2);
            let feet: Vec<i32> = self.players.keys().copied().collect();
            for qsid in feet {
                let q = &self.players[&qsid];
                let s = q.motion;
                if (s.x - cx).powi(2) + (s.z - cz).powi(2) >= reach_q || qsid == cdriver {
                    continue;
                }
                if s.mode != mode::FOOT && !(s.mode == mode::KNOCKED && s.timer < ticks(1.0)) {
                    continue;
                }
                if s.y > t.roof - 0.3 {
                    continue;
                }
                if !circle_obb(s.x, s.z, PLAYER_RADIUS + 0.05, cx, cz, cyaw, t.half_w, t.half_l, Some(&mut pen)) {
                    continue;
                }
                // only if the car is moving into them (pen: from the car toward them)
                if cvx * pen.x + cvz * pen.z < RUN_OVER_CLOSING {
                    continue;
                }
                self.knock(qsid, cvx * 1.05 + pen.x * 4.0, 6.0 + speed * 0.25, cvz * 1.05 + pen.z * 4.0, ticks(1.5));
                self.damage_player(qsid, speed * 3.2, if player_driven { Some(cdriver) } else { None }, "Bumper", ckind as i32);
                // `s`: who got flattened (they go pancake on screen)
                let r1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
                self.broadcast_near(&ServerMsg::Splat { x: r1(s.x), y: 0.6, z: r1(s.z), n: NOBODY, c: NOBODY, t: 0.0, s: qsid, l: Vec::new() }, s.x, s.z, NEAR_EVENTS, None);
            }
            // trash cans a runaway car ploughs into (a driven one bumps them in its driver's step)
            if player_driven {
                continue;
            }
            let (px, pz, pyaw) = (self.cars[c].x, self.cars[c].z, self.cars[c].yaw);
            self.bins_ram(px, pz, pyaw, t.half_w, t.half_l, NOBODY);
            // run over pedestrians (a player's car does it in its driver's step: `run_over`)
            let reach_n = (corner + NPC_HIT_R).powi(2);
            for i in 0..self.npcs.len() {
                let n = &self.npcs[i];
                if (n.x - cx).powi(2) + (n.z - cz).powi(2) >= reach_n {
                    continue;
                }
                if n.state > npc_state::FLEE && n.state != npc_state::KO {
                    continue;
                }
                if !circle_obb(n.x, n.z, NPC_HIT_R, cx, cz, cyaw, t.half_w, t.half_l, Some(&mut pen)) {
                    continue;
                }
                if cvx * pen.x + cvz * pen.z < RUN_OVER_CLOSING {
                    continue;
                }
                self.peds_launch(i, cvx * 1.1 + pen.x * 4.0, 6.0 + speed * 0.3, cvz * 1.1 + pen.z * 4.0);
                let n = &self.npcs[i];
                let (nx, ny, nz, nvx, nvy, nvz) = (n.x, n.y, n.z, n.vx, n.vy, n.vz);
                self.splat_npc(i as i32, cid, now, nx, ny, nz, nvx, nvy, nvz);
            }
        }

        // car vs car: player-driven cars already collided against what their driver saw inside the shared
        // step, so here they never move: only the other car is shoved.
        for i in 0..ncars {
            for j in (i + 1)..ncars {
                let (a, b) = (&self.cars[i], &self.cars[j]);
                let (dx, dz) = (b.x - a.x, b.z - a.z);
                let reach = CAR_TYPES[a.kind].half_l + CAR_TYPES[b.kind].half_l;
                if dx * dx + dz * dz > reach * reach || (a.y - b.y).abs() > 1.2 {
                    continue;
                }
                self.resolve_pair(i, j);
            }
        }

        // trains vs everything the server owns (players are handled in the shared step)
        let mut t = CarPose::default();
        for slot in 0..crate::sim::train::TRAIN_SLOTS {
            train_car_pose(slot, now, &mut t);
            for ci in 0..ncars {
                let car = &self.cars[ci];
                if (car.x - t.x).powi(2) + (car.z - t.z).powi(2) > 100.0 {
                    continue;
                }
                if (car.driver != NOBODY && car.driver != NPC_DRIVER) || car.y > t.roof {
                    continue;
                }
                let ty = CAR_TYPES[car.kind];
                let mut pen = Pen::default();
                if !circle_obb(car.x, car.z, ty.half_w + 0.4, t.x, t.z, t.yaw, t.half_w, t.half_l, Some(&mut pen)) {
                    continue;
                }
                if car.vy > 0.0 {
                    continue; // already flying from this hit
                }
                let spin = if self.rng.next_f64() < 0.5 { 7.0 } else { -7.0 };
                let car = &mut self.cars[ci];
                car.vx = t.vx * 1.4 + pen.x * 10.0;
                car.vz = t.vz * 1.4 + pen.z * 10.0;
                car.vy = 9.0;
                car.yaw_rate = spin;
                car.y = car.y.max(0.3);
                if car.ai.is_some() {
                    car.ai = None;
                    car.driver = NOBODY;
                    car.idle_since = now;
                }
                let (cid, cx, cz, cvx, cvz) = (car.id, car.x, car.z, car.vx, car.vz);
                // anyone surfing on its roof goes flying too
                let riders: Vec<i32> = self.players.iter().filter(|(_, q)| q.motion.mode == mode::ROOF && q.motion.veh == cid).map(|(k, _)| *k).collect();
                for r in riders {
                    self.knock(r, cvx * 0.8, 11.0, cvz * 0.8, ticks(1.6));
                }
                self.damage_car(cid, 70.0, NOBODY);
                let r1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
                self.broadcast_near(&ServerMsg::Crash { x: r1(cx), z: r1(cz), big: true }, cx, cz, NEAR_EVENTS, None);
            }
            for i in 0..self.npcs.len() {
                let n = &self.npcs[i];
                if (n.x - t.x).powi(2) + (n.z - t.z).powi(2) > 60.0 {
                    continue;
                }
                if n.state > npc_state::FLEE && n.state != npc_state::KO {
                    continue;
                }
                let mut pen = Pen::default();
                if !circle_obb(n.x, n.z, 0.4, t.x, t.z, t.yaw, t.half_w, t.half_l, Some(&mut pen)) {
                    continue;
                }
                self.peds_launch(i, t.vx * 1.2 + pen.x * 7.0, 10.0, t.vz * 1.2 + pen.z * 7.0);
            }
        }
    }

    fn resolve_pair(&mut self, ia: usize, ib: usize) {
        let (ta, tb) = (CAR_TYPES[self.cars[ia].kind], CAR_TYPES[self.cars[ib].kind]);
        let mut best = 0.0;
        let (mut nx, mut nz) = (0.0, 0.0);
        let mut pen = Pen::default();
        // a's two circles against b's box, and b's against a's
        for (c, tc, o, to, sgn) in [(ia, ta, ib, tb, -1.0), (ib, tb, ia, ta, 1.0)] {
            let (cc, oo) = (&self.cars[c], &self.cars[o]);
            let off = tc.half_l - tc.half_w;
            for s in [1.0, -1.0] {
                let cx = cc.x + cc.yaw.sin() * off * s;
                let cz = cc.z + cc.yaw.cos() * off * s;
                if !circle_obb(cx, cz, tc.half_w, oo.x, oo.z, oo.yaw, to.half_w, to.half_l, Some(&mut pen)) {
                    continue;
                }
                // pen points from the box toward the circle: flip it so n always points a → b
                if pen.depth > best {
                    best = pen.depth;
                    nx = pen.x * sgn;
                    nz = pen.z * sgn;
                }
            }
        }
        if best <= 0.0 {
            return;
        }
        // n points from a toward b. A player-driven car is moved only by its driver's own predicted step, so
        // the server shoving it here would be a correction nobody predicted. Wrecks don't budge either, nor
        // does the garbage truck on its rounds: it's the biggest thing on the road.
        let immovable = |s: &TownRoom, c: &CarRt| c.state == 2 || s.player_driving(c) || (c.driver == NPC_DRIVER && c.truck);
        let wa = if immovable(self, &self.cars[ia]) { 0.0 } else { 1.0 };
        let wb = if immovable(self, &self.cars[ib]) { 0.0 } else { 1.0 };
        let wsum = wa + wb;
        let (a, b) = (&self.cars[ia], &self.cars[ib]);
        let rv = (b.vx - a.vx) * nx + (b.vz - a.vz) * nz;
        if wsum > 0.0 {
            let (push_a, push_b) = ((best * wa) / wsum, (best * wb) / wsum);
            self.cars[ia].x += -nx * push_a;
            self.cars[ia].z += -nz * push_a;
            self.cars[ib].x += nx * push_b;
            self.cars[ib].z += nz * push_b;
            if rv >= 0.0 {
                return;
            }
            let j = (-1.3 * rv) / wsum;
            self.kick_car(ia, -nx * j * wa, -nz * j * wa);
            self.kick_car(ib, nx * j * wb, nz * j * wb);
        } else if rv >= 0.0 {
            return;
        }
        // two immovable bodies keep touching for a few ticks: count one crash per bump
        let (ida, idb) = (self.cars[ia].id, self.cars[ib].id);
        let key = if ida < idb { (ida, idb) } else { (idb, ida) };
        if wsum == 0.0 {
            if self.bump_until.get(&key).copied().unwrap_or(0.0) > self.now {
                return;
            }
            self.bump_until.insert(key, self.now + 600.0);
        }
        if rv < -6.0 {
            let (a, b) = (&self.cars[ia], &self.cars[ib]);
            let (mx, mz) = ((a.x + b.x) / 2.0, (a.z + b.z) / 2.0);
            let by_b = if b.driver != NPC_DRIVER { b.driver } else { NOBODY };
            let by_a = if a.driver != NPC_DRIVER { a.driver } else { NOBODY };
            let r1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
            self.broadcast_near(&ServerMsg::Crash { x: r1(mx), z: r1(mz), big: false }, mx, mz, NEAR_EVENTS, None);
            self.damage_car(ida, -rv * 1.5, by_b);
            self.damage_car(idb, -rv * 1.5, by_a);
        }
    }

    pub fn player_driving(&self, car: &CarRt) -> bool {
        car.driver != NOBODY && car.driver != NPC_DRIVER && self.players.get(&car.driver).is_some_and(|p| p.motion.mode == mode::DRIVING && p.motion.veh == car.id)
    }

    fn kick_car(&mut self, i: usize, dvx: f64, dvz: f64) {
        let car = &mut self.cars[i];
        car.vx += dvx;
        car.vz += dvz;
        if let Some(ai) = car.ai.as_mut() {
            ai.speed = (ai.speed * 0.5).max(0.0);
        }
    }
}

#[allow(dead_code)]
fn _unused(a: f64) -> f64 {
    wrap_angle(a)
}
