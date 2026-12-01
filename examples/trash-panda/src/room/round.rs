//! Battle royale (port of `BattleRoyale.ts`): warmup → countdown → live → victory → countdown…
//! Runs at the end of every step (`br_post_step`), after all the damage of the step is in, so
//! players knocked out by the same explosion share their place, and nobody wins a round that a
//! draw just ended.

use std::collections::BTreeMap;

use crate::sim::consts::*;
use crate::sim::rng::Mulberry32;
use crate::sim::step::local_to_world;
use crate::sim::train::{train_point_world, CarPose};
use crate::sim::zone::*;

use crate::room::game::TownRoom;
use crate::state::ids::NOBODY;
use crate::state::model::PickupRt;
use crate::room::msg::{icon, round_event, ServerMsg};

#[derive(Debug, Clone, Copy)]
pub struct RoundOptions {
    /// false: warmup forever (the old free-for-all; tests use it).
    pub enabled: bool,
    pub min_players: usize,
    pub countdown_ms: f64,
    pub victory_ms: f64,
    /// A fixed fume pace (tests); `None` picks one from the number of entrants.
    pub pace: Option<f64>,
}

impl Default for RoundOptions {
    fn default() -> Self {
        RoundOptions { enabled: true, min_players: ROUND_MIN_PLAYERS, countdown_ms: ROUND_COUNTDOWN_MS, victory_ms: ROUND_VICTORY_MS, pace: None }
    }
}

#[derive(Debug, Clone)]
pub struct RoundRt {
    pub opts: RoundOptions,
    pub phase: i32,
    pub number: u16,
    /// GO! Inputs stamped before this are frozen; 0 when no round is on.
    pub go_at: f64,
    /// When the countdown or the victory lap ends.
    pub ends_at: f64,
    /// The fumes stop moving at this time (the round was decided); 0 while they run.
    pub stop_at: f64,
    pub pace: f64,
    pub entrants: i32,
    pub alive: i32,
    pub winner: i32,
    pub winner_name: String,
    /// The fumes' circles (what is synced).
    pub zone: ZoneLike,
    /// The fumes this step.
    pub zs: ZoneState,
    pub damage_left: BTreeMap<i32, f64>,
    /// Knocked out this step, placed in `settle`.
    pub out: Vec<i32>,
    pub last_hit: BTreeMap<i32, (i32, f64)>,
    pub rand: Mulberry32,
}

impl RoundRt {
    pub fn new(opts: RoundOptions) -> Self {
        RoundRt {
            opts,
            phase: round_phase::WARMUP,
            number: 0,
            go_at: 0.0,
            ends_at: 0.0,
            stop_at: 0.0,
            pace: 1.0,
            entrants: 0,
            alive: 0,
            winner: NOBODY,
            winner_name: String::new(),
            zone: ZoneLike { r0: ZONE_R0, r1: ZONE_R0, ..Default::default() },
            zs: ZoneState::default(),
            damage_left: BTreeMap::new(),
            out: Vec::new(),
            last_hit: BTreeMap::new(),
            rand: zone_random(1),
        }
    }
}

impl TownRoom {
    /// A round is being fought (the fumes are closing).
    pub fn live(&self) -> bool {
        self.round.phase == round_phase::LIVE
    }
    /// Players can hurt each other (not while frozen before GO, nor during the victory lap).
    pub fn damage_on(&self) -> bool {
        self.round.phase == round_phase::WARMUP || self.round.phase == round_phase::LIVE
    }
    pub fn respawns_on(&self) -> bool {
        self.round.phase == round_phase::WARMUP
    }
    /// Inputs stamped before GO are frozen (`SimCtx::frozen`).
    pub fn round_frozen(&self, time: f64) -> bool {
        self.round.go_at > 0.0 && time < self.round.go_at
    }
    pub fn is_playing(&self, sid: i32) -> bool {
        self.roster.get(&sid).is_some_and(|i| i.status == player_status::PLAYING)
    }
    pub fn can_hurt(&self, sid: i32) -> bool {
        self.damage_on() && self.is_playing(sid)
    }

    // ------------------------------------------------------------------ kill credit
    pub fn br_note_hit(&mut self, victim: i32, by: i32) {
        self.round.last_hit.insert(victim, (by, self.now));
    }

    /// Who gets the kill for a death nobody dealt directly (fumes, trains, falls).
    pub fn br_last_hitter(&self, victim: i32) -> i32 {
        match self.round.last_hit.get(&victim) {
            Some(&(by, at)) if self.now - at <= KILL_CREDIT_MS && self.players.contains_key(&by) => by,
            _ => NOBODY,
        }
    }

    /// A kill this round heals the killer a bit.
    pub fn br_reward_kill(&mut self, killer: i32) {
        if self.round.phase != round_phase::LIVE {
            return;
        }
        if let Some(p) = self.players.get_mut(&killer) {
            if p.motion.mode != mode::DEAD {
                p.hp = (p.hp + KILL_HEAL as i32).min(PLAYER_MAX_HP as i32);
            }
        }
    }

    // ------------------------------------------------------------------ positions
    /// Is (x, z) in the fumes right now? (During a round and its victory lap, when they're frozen.)
    pub fn outside(&self, x: f64, z: f64) -> bool {
        let ph = self.round.phase;
        (ph == round_phase::LIVE || ph == round_phase::VICTORY) && zone_depth(&self.round.zs, x, z) > 0.0
    }

    /// A can may refill: not in the fumes.
    pub fn pickup_allowed(&self, pk: &PickupRt) -> bool {
        !self.outside(pk.x, pk.z)
    }

    /// Where a player really is now. Riders' x/z are refreshed by their own steps, which stop when they stop
    /// sending inputs (a dropped connection): place them from what they ride instead.
    pub fn live_pos(&self, sid: i32) -> (f64, f64) {
        let Some(p) = self.players.get(&sid) else { return (0.0, 0.0) };
        let s = &p.motion;
        if s.mode == mode::TRAIN {
            return train_point_world(s.veh.max(0) as usize % TRAIN_SLOTS_N, self.now, s.lx, s.lz);
        }
        if s.mode == mode::ROOF {
            if let Some(c) = self.car(s.veh) {
                let pose = CarPose { x: c.x, z: c.z, yaw: c.yaw, ..Default::default() };
                let w = local_to_world(&pose, s.lx, s.lz);
                return (w.x, w.z);
            }
        }
        (s.x, s.z)
    }

    // ------------------------------------------------------------------ tick
    pub fn br_pre_step(&mut self) {
        let ph = self.round.phase;
        if ph == round_phase::LIVE {
            self.advance_zone();
        }
        if ph == round_phase::LIVE || ph == round_phase::VICTORY {
            let r = &mut self.round;
            zone_at(&r.zone, self.now, r.stop_at, &mut r.zs);
        }
    }

    pub fn br_post_step(&mut self, dt: f64) {
        let now = self.now;
        match self.round.phase {
            round_phase::WARMUP => {
                if self.round.opts.enabled && self.connected(false) >= self.round.opts.min_players {
                    self.start_countdown();
                }
            }
            round_phase::COUNTDOWN => {
                if self.connected(true) < self.round.opts.min_players {
                    self.to_warmup();
                } else if now >= self.round.go_at {
                    self.go_live();
                }
            }
            round_phase::LIVE => {
                self.fumes(dt);
                self.cull_pickups();
                self.settle();
            }
            round_phase::VICTORY => {
                if now < self.round.ends_at {
                    return;
                }
                if self.round.opts.enabled && self.connected(false) >= self.round.opts.min_players {
                    self.start_countdown();
                } else {
                    self.to_warmup();
                }
            }
            _ => {}
        }
    }

    /// Connected players (only those in the round, with `playing`).
    fn connected(&self, playing: bool) -> usize {
        self.roster.iter().filter(|(sid, i)| i.connected && self.players.contains_key(sid) && (!playing || i.status == player_status::PLAYING)).count()
    }

    fn alive_count(&self) -> i32 {
        self.roster.values().filter(|i| i.status == player_status::PLAYING).count() as i32
    }

    // ------------------------------------------------------------------ phases
    pub fn start_countdown(&mut self) {
        let now = self.now;
        let r = &mut self.round;
        r.phase = round_phase::COUNTDOWN;
        r.number = r.number.wrapping_add(1);
        r.go_at = now + r.opts.countdown_ms;
        r.ends_at = r.go_at;
        r.stop_at = 0.0;
        r.winner = NOBODY;
        r.winner_name.clear();
        self.reset_zone();
        self.reset_world();
        self.round.damage_left.clear();
        self.round.last_hit.clear();
        self.round.out.clear();

        let sids: Vec<i32> = self.players.keys().copied().filter(|sid| self.roster.get(sid).is_some_and(|i| i.connected)).collect();
        let spots = self.spread_spawns(sids.len(), false);
        let mut n = 0;
        let all: Vec<i32> = self.players.keys().copied().collect();
        for sid in all {
            let Some(info) = self.roster.get_mut(&sid) else { continue };
            info.place = 0;
            info.killed_by = NOBODY;
            info.round_kills = 0;
            if info.connected {
                info.status = player_status::PLAYING;
                let spot = spots.get(n).copied();
                n += 1;
                self.spawn_player(sid, spot);
            } else {
                info.status = player_status::WAITING;
                self.park(sid);
            }
        }
        self.round.entrants = n as i32;
        self.round.alive = n as i32;
        let number = self.round.number;
        self.emit(ServerMsg::Round { event: round_event::COUNTDOWN, number, winner: NOBODY, name: String::new() });
    }

    fn go_live(&mut self) {
        let r = &mut self.round;
        r.phase = round_phase::LIVE;
        r.pace = r.opts.pace.unwrap_or(if r.entrants <= 2 { 1.5 } else if r.entrants <= 4 { 1.25 } else { 1.0 });
        let seed = (self.rng.next_f64() * 4294967295.0) as u32;
        let r = &mut self.round;
        r.rand = zone_random(seed);
        r.zone.stage = 0;
        r.zone.x0 = 0.0;
        r.zone.z0 = 0.0;
        r.zone.r0 = ZONE_R0;
        let from = r.go_at;
        self.plan_next(from);
        let r = &mut self.round;
        zone_at(&r.zone, self.now, 0.0, &mut r.zs);
        let (go_at, pace) = (r.go_at, r.pace);
        self.garbage_on_go(go_at, pace);
        let number = self.round.number;
        self.emit(ServerMsg::Round { event: round_event::GO, number, winner: NOBODY, name: String::new() });
    }

    fn victory(&mut self) {
        let now = self.now;
        let winner = self.roster.iter().find(|(_, i)| i.status == player_status::PLAYING).map_or(NOBODY, |(sid, _)| *sid);
        let r = &mut self.round;
        r.phase = round_phase::VICTORY;
        r.ends_at = now + r.opts.victory_ms;
        r.stop_at = now;
        r.winner = winner;
        // a winner hiding in a trash can (or down the sewer) hops out for the victory lap
        if winner != NOBODY && self.players.contains_key(&winner) {
            let yaw = self.players[&winner].motion.yaw;
            self.bins_eject(winner, 0.0, 0.0, false);
            self.sewers_eject(winner, yaw, false);
        }
        let name = self.roster.get(&winner).map(|i| i.name.clone()).unwrap_or_default();
        self.round.winner_name = name.clone();
        if let Some(wi) = self.roster.get_mut(&winner) {
            wi.place = 1;
            wi.wins += 1;
            wi.score += 250;
        }
        let number = self.round.number;
        self.emit(ServerMsg::Round { event: round_event::VICTORY, number, winner, name });
        // the standings: best place first
        let mut rows: Vec<(i32, i32, i32)> = self.roster.iter().filter(|(_, i)| i.place > 0).map(|(sid, i)| (*sid, i.place, i.round_kills)).collect();
        rows.sort_by_key(|&(sid, place, _)| (place, sid));
        self.emit(ServerMsg::Standings { ids: rows.iter().map(|r| r.0).collect(), places: rows.iter().map(|r| r.1.clamp(0, 255) as u8).collect(), kills: rows.iter().map(|r| r.2.clamp(0, 255) as u8).collect() });
    }

    /// Back to the free-for-all (not enough players, or a restart).
    pub fn to_warmup(&mut self) {
        let r = &mut self.round;
        r.phase = round_phase::WARMUP;
        r.go_at = 0.0;
        r.ends_at = 0.0;
        r.stop_at = 0.0;
        r.winner = NOBODY;
        r.winner_name.clear();
        r.alive = 0;
        r.entrants = 0;
        self.reset_zone();
        self.round.damage_left.clear();
        self.round.out.clear();
        // no more gulls, nothing on its way down, no Garbage Day
        self.gulls_reset();
        self.loot_reset();
        self.garbage_reset();
        let all: Vec<i32> = self.players.keys().copied().collect();
        for sid in all {
            let Some(p) = self.players.get(&sid) else { continue };
            let Some(info) = self.roster.get_mut(&sid) else { continue };
            let sitting = info.status != player_status::PLAYING || p.motion.mode == mode::DEAD || p.motion.mode == mode::GULL;
            info.status = player_status::PLAYING;
            info.place = 0;
            if sitting {
                self.spawn_player(sid, None);
            }
        }
        self.emit(ServerMsg::Round { event: round_event::WARMUP, number: self.round.number, winner: NOBODY, name: String::new() });
    }

    // ------------------------------------------------------------------ people
    pub fn br_on_join(&mut self, sid: i32) {
        match self.round.phase {
            round_phase::WARMUP => {
                if let Some(i) = self.roster.get_mut(&sid) {
                    i.status = player_status::PLAYING;
                }
                self.spawn_player(sid, None);
            }
            round_phase::COUNTDOWN => {
                // still time to get in: the step is frozen until GO anyway
                if let Some(i) = self.roster.get_mut(&sid) {
                    i.status = player_status::PLAYING;
                }
                let spot = self.spread_spawns(1, true).first().copied();
                self.spawn_player(sid, spot);
                self.round.entrants += 1;
                self.round.alive += 1;
            }
            _ => {
                if let Some(i) = self.roster.get_mut(&sid) {
                    i.status = player_status::WAITING;
                }
                self.park(sid);
                // (as a gull, in a moment)
                self.gulls_on_waiting(sid);
            }
        }
    }

    pub fn br_on_reconnect(&mut self, sid: i32) {
        let waiting = self.roster.get(&sid).is_some_and(|i| i.status == player_status::WAITING);
        if waiting && self.round.phase == round_phase::COUNTDOWN {
            self.br_on_join(sid);
        }
    }

    /// Left for good (a dropped connection keeps its body in the round until its seat expires).
    pub fn br_on_leave(&mut self, sid: i32) {
        if let Some(info) = self.roster.get_mut(&sid) {
            if info.status == player_status::PLAYING && self.round.phase == round_phase::LIVE {
                info.status = player_status::OUT;
                let text = format!("{} fled the round", info.name);
                self.feed(text, icon::RACCOON);
            }
        }
        self.round.damage_left.remove(&sid);
        self.round.last_hit.remove(&sid);
    }

    /// Knocked out of the live round (`kill_player` with respawns off).
    pub fn br_on_eliminated(&mut self, sid: i32, by: i32) {
        if self.round.phase != round_phase::LIVE {
            return;
        }
        let Some(info) = self.roster.get_mut(&sid) else { return };
        info.status = player_status::OUT;
        info.killed_by = by;
        self.round.out.push(sid);
        self.gulls_on_out(sid);
    }

    // ------------------------------------------------------------------ live round
    /// Fume damage: deeper hurts more. Drivers and riders too (the player, not the car).
    fn fumes(&mut self, dt: f64) {
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            let Some(p) = self.players.get(&sid) else { continue };
            if p.motion.mode == mode::DEAD || !self.is_playing(sid) {
                continue;
            }
            let (x, z) = self.live_pos(sid);
            let dps = zone_damage(&self.round.zs, zone_depth(&self.round.zs, x, z));
            if dps <= 0.0 {
                self.round.damage_left.remove(&sid);
                continue;
            }
            let acc = self.round.damage_left.get(&sid).copied().unwrap_or(0.0) + dps * dt;
            let whole = acc.floor();
            self.round.damage_left.insert(sid, acc - whole);
            if whole <= 0.0 {
                continue;
            }
            // fumigated: a trash can or the sewer doesn't keep the gas out, and nobody stays in one coughing
            let (m, name) = (self.players[&sid].motion.mode, self.players[&sid].name.clone());
            let (zx, zz) = (self.round.zs.x, self.round.zs.z);
            if m == mode::HIDDEN {
                self.bins_eject(sid, zx - x, zz - z, false);
                self.feed(format!("{name} got smoked out of a trash can"), icon::FUMES);
            } else if m == mode::SEWER {
                self.sewers_eject(sid, (zx - x).atan2(zz - z), false);
                self.feed(format!("{name} got smoked out of the sewer"), icon::FUMES);
            }
            self.damage_player(sid, whole, None, "zone", -1);
        }
    }

    fn cull_pickups(&mut self) {
        let outside: Vec<u32> = self.pickups.iter().filter(|(_, pk)| pk.active && !self.pickup_allowed(pk)).map(|(k, _)| *k).collect();
        for k in outside {
            if let Some(pk) = self.pickups.get_mut(&k) {
                pk.active = false;
            }
        }
    }

    /// Place the players knocked out this step (all of them share a place), and see if it's over.
    fn settle(&mut self) {
        let alive = self.alive_count();
        if !self.round.out.is_empty() {
            let out = std::mem::take(&mut self.round.out);
            for sid in out {
                let Some(info) = self.roster.get_mut(&sid) else { continue };
                info.place = alive + 1;
                self.emit(ServerMsg::Out { s: sid, place: (alive + 1).clamp(0, 255) as u8, alive: alive.clamp(0, 255) as u8 });
            }
        }
        self.round.alive = alive;
        if alive <= 1 {
            self.victory();
        }
    }

    // ------------------------------------------------------------------ the fumes
    fn reset_zone(&mut self) {
        let r = &mut self.round;
        let z = &mut r.zone;
        z.stage = 0;
        z.x0 = 0.0;
        z.z0 = 0.0;
        z.x1 = 0.0;
        z.z1 = 0.0;
        z.r0 = ZONE_R0;
        z.r1 = ZONE_R0;
        z.shrink_at = 0.0;
        z.done_at = 0.0;
        zone_at(&r.zone, 0.0, 0.0, &mut r.zs);
    }

    /// Pick the circle stage `zone.stage` closes to, holding from `from`.
    fn plan_next(&mut self, from: f64) {
        let town = self.town.clone();
        let r = &mut self.round;
        let pace = if r.pace > 0.0 { r.pace } else { 1.0 };
        let st = ZONE_STAGES[r.zone.stage];
        let (nx, nz) = next_circle(&town, &mut r.rand, r.zone.x0, r.zone.z0, r.zone.r0, st.r);
        r.zone.x1 = nx;
        r.zone.z1 = nz;
        r.zone.r1 = st.r;
        r.zone.shrink_at = from + (st.hold * 1000.0) / pace;
        r.zone.done_at = r.zone.shrink_at + (st.close * 1000.0) / pace;
    }

    fn advance_zone(&mut self) {
        let now = self.now;
        while self.round.zone.stage < ZONE_STAGES.len() && now >= self.round.zone.done_at {
            let z = &mut self.round.zone;
            let done = z.done_at;
            z.x0 = z.x1;
            z.z0 = z.z1;
            z.r0 = z.r1;
            z.stage += 1;
            if z.stage < ZONE_STAGES.len() {
                self.plan_next(done);
            } else {
                // sudden death: the last circle has closed
                z.shrink_at = done;
                z.done_at = done;
            }
        }
    }

    /// Dev hook: fast-forward the fumes by `ms`.
    pub fn skip_zone(&mut self, ms: f64) {
        let z = &mut self.round.zone;
        z.shrink_at -= ms;
        z.done_at -= ms;
    }

    // ------------------------------------------------------------------ spawns
    /// `n` spawn points spread out over the town: farthest-point picks over the sidewalk corners
    /// (from the players already standing, with `from_players`).
    pub fn spread_spawns(&mut self, n: usize, from_players: bool) -> Vec<(f64, f64)> {
        let town = self.town.clone();
        // (never on a loot can: see `clear_of_loot`)
        let nodes: Vec<(f64, f64)> = town.city.nav.iter().filter(|v| v.x.abs() < 116.0 && v.z.abs() < 116.0 && town.city.clear_of_loot(v.x, v.z, 4.0)).map(|v| (v.x, v.z)).collect();
        if nodes.is_empty() {
            return Vec::new();
        }
        let mut chosen = Vec::with_capacity(n);
        let mut taken: Vec<(f64, f64)> = Vec::new();
        if from_players {
            for (sid, p) in &self.players {
                if self.is_playing(*sid) && p.motion.mode != mode::DEAD {
                    taken.push((p.motion.x, p.motion.z));
                }
            }
        }
        for _ in 0..n {
            let mut best = nodes[(self.rng.next_f64() * nodes.len() as f64) as usize % nodes.len()];
            let mut best_d = -1.0;
            if !taken.is_empty() {
                for &v in &nodes {
                    let mut d = f64::INFINITY;
                    for t in &taken {
                        d = d.min((v.0 - t.0).powi(2) + (v.1 - t.1).powi(2));
                    }
                    // a little noise so the same corners don't always win
                    d *= 0.85 + self.rng.next_f64() * 0.3;
                    if d > best_d {
                        best_d = d;
                        best = v;
                    }
                }
            }
            chosen.push(best);
            taken.push(best);
        }
        chosen
    }
}

/// `train::TRAIN_SLOTS` as a `usize` for slot arithmetic.
const TRAIN_SLOTS_N: usize = crate::sim::train::TRAIN_SLOTS;
