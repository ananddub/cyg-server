//! Seagulls (port of `Gulls.ts`): what raccoons knocked out of a round (and those waiting for the next one)
//! come back as.
//!
//! A gull hatches out of its tombstone a moment after the knockout (`GULL_HATCH_MS`) and flies about the town
//! on the shared step (`stepGull`, predicted like any raccoon). It can't hurt anyone and counts for nothing in
//! the round, but it can poop on the living, snatch their loot and drop it somewhere else (`loot`), and be
//! shooed by a shot, a slap or a blast. V switches between flying and watching someone (`gulls_toggle`).
//!
//! Droppings are cheap: one `Poop` message with where it left and how fast, and everyone watching falls the
//! same deterministic `step_drop` from there. Only a hit on a raccoon is the server's word.

use std::collections::{BTreeMap, BTreeSet};

use crate::sim::consts::*;
use crate::sim::hitscan::RACCOON_TOP;
use crate::sim::step::{step_drop, GrenadeLike, DROP_SUBSTEP};
use crate::sim::town::circle_obb;

use crate::room::game::TownRoom;
use crate::room::msg::ServerMsg;

/// V (fly / watch) is heeded at most this often (ms).
const TOGGLE_MS: f64 = 1500.0;
/// A gull scores 10 for at most this many fresh splats a round.
const POOP_SCORES: i32 = 8;

/// A dropping on its way down (server side: clients fall their own copy from the `Poop` message).
#[derive(Debug, Clone)]
pub struct Drop {
    pub g: GrenadeLike,
    pub owner: i32,
    pub born: f64,
}

#[derive(Debug, Clone, Default)]
pub struct GullsRt {
    /// When each raccoon out of the round hatches (room ms).
    pub hatch_at: BTreeMap<i32, f64>,
    /// Those who'd rather watch (V): they stay spectators until they press it again.
    pub watchers: BTreeSet<i32>,
    pub drops: Vec<Drop>,
    /// A raccoon just pooped on can't be again until then (room ms).
    pub immune_until: BTreeMap<i32, f64>,
    /// When each player last switched with V (room ms).
    pub toggled_at: BTreeMap<i32, f64>,
    /// Where each gull was, and its dropping's cooldown, when it landed (V): it takes off from there again.
    pub landed: BTreeMap<i32, (f64, f64, f64, i32)>,
    /// Fresh splats each gull has scored for this round.
    pub scored: BTreeMap<i32, i32>,
}

/// A raccoon hiding (in a trash can, down the sewer) is no one to hatch over: where it is is a secret.
fn hidden(m: i32) -> bool {
    m == mode::HIDDEN || m == mode::SEWER || m == mode::DEAD
}

impl TownRoom {
    /// Knocked out of the live round: a gull soon.
    pub fn gulls_on_out(&mut self, sid: i32) {
        self.gulls.hatch_at.insert(sid, self.now + GULL_HATCH_MS);
    }

    /// Joined mid-round: a gull right away (well, nearly).
    pub fn gulls_on_waiting(&mut self, sid: i32) {
        self.gulls.hatch_at.insert(sid, self.now + 1200.0);
    }

    /// V: fly (`on`), or watch the round instead. Heeded once every `TOGGLE_MS`; a gull that lands and takes
    /// off again does so from where it landed, its dropping not a moment readier (so V is no teleport, and no
    /// reload). Returns whether anything changed.
    pub fn gulls_toggle(&mut self, sid: i32, on: bool) -> bool {
        let now = self.now;
        let Some(p) = self.players.get(&sid) else { return false };
        if now < self.gulls.toggled_at.get(&sid).copied().unwrap_or(f64::NEG_INFINITY) + TOGGLE_MS {
            return false;
        }
        let s = p.motion;
        if on {
            if !self.gulls.watchers.remove(&sid) && s.mode != mode::DEAD {
                return false;
            }
            // (a raccoon just knocked out still waits out the hatch)
            self.gulls.hatch_at.entry(sid).or_insert(now);
        } else {
            if self.gulls.watchers.contains(&sid) {
                return false;
            }
            self.gulls.watchers.insert(sid);
            if s.mode == mode::GULL {
                self.gulls.landed.insert(sid, (s.x, s.y, s.z, s.cd));
                self.gulls_land(sid);
            }
        }
        self.gulls.toggled_at.insert(sid, now);
        true
    }

    pub fn gulls_wants_to_watch(&self, sid: i32) -> bool {
        self.gulls.watchers.contains(&sid)
    }

    /// Knocked out and about to hatch (not watching instead): its view stays where it fell till then.
    pub fn gulls_hatching(&self, sid: i32) -> bool {
        self.gulls.hatch_at.contains_key(&sid) && !self.gulls.watchers.contains(&sid)
    }

    /// A gull no more: it lets go of what it carries, and its body waits off the map like any spectator's.
    pub fn gulls_land(&mut self, sid: i32) {
        self.gulls_drop_carried(sid);
        self.park(sid);
    }

    pub fn gulls_step(&mut self, dt: f64) {
        if self.round.phase == round_phase::LIVE {
            let ids: Vec<i32> = self.players.keys().copied().collect();
            for sid in ids {
                let Some(p) = self.players.get(&sid) else { continue };
                if p.motion.mode != mode::DEAD || self.gulls.watchers.contains(&sid) {
                    continue;
                }
                let Some(info) = self.roster.get(&sid) else { continue };
                if !info.connected || info.status == player_status::PLAYING {
                    continue;
                }
                let Some(&at) = self.gulls.hatch_at.get(&sid) else { continue };
                if self.now < at {
                    continue;
                }
                self.gulls.hatch_at.remove(&sid);
                self.gulls_hatch(sid);
            }
        }
        self.gulls_step_drops(dt);
    }

    /// Out of its tombstone (where its raccoon fell); a gull that landed (V), from where it did; someone who
    /// never got to play this round, up over whoever they watch (a little way off them, and never over one
    /// hiding: that would give them away), else over the middle of the circle.
    fn gulls_hatch(&mut self, sid: i32) {
        let Some(p) = self.players.get(&sid) else { return };
        let s = p.motion;
        let (mut x, mut z, mut y, mut cd) = (s.x, s.z, 0.0, 0);
        let parked = (s.x - PARK_X).abs() < 1.0 && (s.z - PARK_Z).abs() < 1.0;
        let back = self.gulls.landed.remove(&sid);
        if let Some(b) = back {
            (x, y, z, cd) = (b.0, b.1, b.2, b.3);
        } else if parked {
            let wid = self.watching(sid);
            let w = self.players.get(&wid).filter(|w| wid != sid && !hidden(w.motion.mode)).map(|w| (w.motion.x, w.motion.z));
            if let Some((wx, wz)) = w {
                let a = self.rand() * std::f64::consts::PI * 2.0;
                x = wx + a.cos() * 8.0;
                z = wz + a.sin() * 8.0;
            } else {
                x = self.round.zs.x;
                z = self.round.zs.z;
            }
        }
        let floor = self.town.ground_height(x, z, 40.0);
        let p = self.players.get_mut(&sid).unwrap();
        let s = &mut p.motion;
        s.mode = mode::GULL;
        s.veh = -1;
        s.x = x;
        s.z = z;
        s.y = if back.is_some() { y.max(floor + 1.0) } else { floor + if parked { 12.0 } else { 1.4 } };
        s.vx = 0.0;
        s.vy = if parked || back.is_some() { 0.0 } else { 4.0 };
        s.vz = 0.0;
        s.grounded = false;
        s.cd = cd;
        s.timer = 0;
        s.charge = 0;
        s.zoomies = 0;
        s.coyote = 0;
        s.stench = 0;
        s.lx = 0.0;
        s.ly = 0.0;
        s.lz = 0.0;
        s.lyaw = 0.0;
        p.life = p.life.wrapping_add(1);
        s.commit_f32();
        let py = s.y;
        self.reveal(sid);
        // (its own client hears of it wherever it was looking from: it was watching someone till now)
        let r1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
        let msg = ServerMsg::Gull { s: sid, x: r1(x), y: r1(py), z: r1(z) };
        self.send_to(sid, msg.clone());
        self.broadcast_near(&msg, x, z, NEAR_EVENTS, Some(sid));
    }

    /// `sid`'s gull let go of a dropping at `launch` (its step decided so, and its client already shows it falling).
    pub fn gulls_poop(&mut self, sid: i32, launch: GrenadeLike) {
        self.gulls.drops.push(Drop { g: launch, owner: sid, born: self.now });
        let cm = |v: f64| (v * 100.0).round() as i32;
        let msg = ServerMsg::Poop { s: sid, x: cm(launch.x), y: cm(launch.y), z: cm(launch.z), vx: cm(launch.vx), vy: cm(launch.vy), vz: cm(launch.vz) };
        self.broadcast_near(&msg, launch.x, launch.z, NEAR_EVENTS, Some(sid));
    }

    /// Shooed by `by` (a shot, a slap, a blast) along (dx, dz): it lets go of what it carries and tumbles a
    /// moment. Not its step's doing: its client corrects onto it.
    pub fn gulls_shoo(&mut self, sid: i32, by: i32, dx: f64, dz: f64) {
        let Some(p) = self.players.get(&sid) else { return };
        if p.motion.mode != mode::GULL || p.motion.timer > 0 {
            return;
        }
        self.gulls_drop_carried(sid);
        let l = dx.hypot(dz).max(1e-12);
        let p = self.players.get_mut(&sid).unwrap();
        p.motion.timer = ticks(GULL_SHOO_S);
        p.motion.vx = (dx / l) * 6.0;
        p.motion.vz = (dz / l) * 6.0;
        p.motion.vy = 3.0;
        let (x, z) = (p.motion.x, p.motion.z);
        self.broadcast_near(&ServerMsg::Shoo { s: sid, b: by }, x, z, NEAR_EVENTS, None);
    }

    /// Whatever gull `sid` carries falls from where it is.
    fn gulls_drop_carried(&mut self, sid: i32) {
        let Some(p) = self.players.get(&sid) else { return };
        let s = p.motion;
        if self.loot_carried(sid).is_some() {
            self.loot_drop(sid, GrenadeLike { x: s.x, y: s.y - 0.35, z: s.z, vx: s.vx * 0.5, vy: s.vy.min(0.0), vz: s.vz * 0.5 });
        }
        if s.mode == mode::GULL {
            self.players.get_mut(&sid).unwrap().motion.veh = -1;
        }
    }

    /// Droppings fall (two sub-steps a step); one that meets a raccoon on its way splats on them.
    fn gulls_step_drops(&mut self, dt: f64) {
        if self.gulls.drops.is_empty() {
            return;
        }
        let now = self.now;
        let n = ((dt / DROP_SUBSTEP).round() as i32).max(1);
        let town = self.town.clone();
        let drops = std::mem::take(&mut self.gulls.drops);
        let mut keep = Vec::with_capacity(drops.len());
        for mut d in drops {
            let mut done = now - d.born > 6000.0;
            for _ in 0..n {
                if done {
                    break;
                }
                let landed = step_drop(&town, &mut d.g, dt / f64::from(n)) == 1;
                if let Some(v) = self.gulls_victim_at(&d) {
                    self.gulls_splat(v, &d);
                    done = true;
                } else if landed {
                    done = true;
                }
            }
            if !done {
                keep.push(d);
            }
        }
        // (a splat can't start a new dropping, but keep any that appeared meanwhile)
        keep.append(&mut self.gulls.drops);
        self.gulls.drops = keep;
    }

    /// The raccoon a dropping at `d` is falling onto (on foot, riding, crawling, behind the wheel: the car), if any.
    fn gulls_victim_at(&self, d: &Drop) -> Option<i32> {
        for (&sid, p) in &self.players {
            if sid == d.owner || !self.is_playing(sid) {
                continue;
            }
            let m = p.motion.mode;
            if m == mode::DEAD || m == mode::HIDDEN || m == mode::SEWER || m == mode::GULL {
                continue;
            }
            if m == mode::DRIVING {
                let Some(car) = self.car(p.motion.veh) else { continue };
                let t = CAR_TYPES[car.kind];
                if d.g.y > car.y + t.roof + 0.1 || d.g.y < car.y + t.roof * 0.4 {
                    continue;
                }
                if circle_obb(d.g.x, d.g.z, POOP_R, car.x, car.z, car.yaw, t.half_w, t.half_l, None) {
                    return Some(sid);
                }
                continue;
            }
            if d.g.y < p.motion.y || d.g.y > p.motion.y + RACCOON_TOP + 0.15 {
                continue;
            }
            let r = PLAYER_RADIUS + POOP_R;
            if (d.g.x - p.motion.x).powi(2) + (d.g.z - p.motion.z).powi(2) <= r * r {
                return Some(sid);
            }
        }
        None
    }

    /// Splat. `h`: it counts (their screen gets it), or they had one a moment ago (it just slides off). A fresh
    /// one scores the gull 10, in a live round, `POOP_SCORES` times a round at most.
    fn gulls_splat(&mut self, v: i32, d: &Drop) {
        let now = self.now;
        let fresh = now >= self.gulls.immune_until.get(&v).copied().unwrap_or(0.0);
        if fresh {
            self.gulls.immune_until.insert(v, now + POOP_IMMUNE_MS);
            let n = self.gulls.scored.get(&d.owner).copied().unwrap_or(0);
            if n < POOP_SCORES && self.round.phase == round_phase::LIVE {
                if let Some(info) = self.roster.get_mut(&d.owner) {
                    info.score += 10;
                    self.gulls.scored.insert(d.owner, n + 1);
                }
            }
        }
        let r2 = |v: f64| ((v * 100.0).round() / 100.0) as f32;
        let msg = ServerMsg::Pooped { v, b: d.owner, x: r2(d.g.x), y: r2(d.g.y), z: r2(d.g.z), h: fresh };
        self.broadcast_near(&msg, d.g.x, d.g.z, NEAR_EVENTS, None);
        // (the victim and the gull are told wherever they're looking from)
        for sid in [v, d.owner] {
            if let Some(&(cx, cz)) = self.interest.centres.get(&sid) {
                if (cx - d.g.x).powi(2) + (cz - d.g.z).powi(2) > NEAR_EVENTS * NEAR_EVENTS {
                    self.send_to(sid, msg.clone());
                }
            }
        }
    }

    pub fn gulls_forget(&mut self, sid: i32) {
        self.gulls_drop_carried(sid);
        self.gulls.hatch_at.remove(&sid);
        self.gulls.watchers.remove(&sid);
        self.gulls.immune_until.remove(&sid);
        self.gulls.toggled_at.remove(&sid);
        self.gulls.landed.remove(&sid);
        self.gulls.scored.remove(&sid);
    }

    /// A new round (or warmup): nobody's a gull, nothing's falling. Who'd rather watch stays so.
    pub fn gulls_reset(&mut self) {
        self.gulls.hatch_at.clear();
        self.gulls.drops.clear();
        self.gulls.immune_until.clear();
        self.gulls.landed.clear();
        self.gulls.scored.clear();
    }
}
