//! The trash cans raccoons hide in, on the server's side (port of `Bins.ts`).
//!
//! Who hides where is never synced: it's the hiders' own state (`mode::HIDDEN`, `veh` = the can), and
//! interest management drops a hider from everyone else's view once those around have had a moment to
//! see them dive in (`bin_secret`). All anyone else gets is whether each can's lid is on.
//!
//! Damage pops a hider out: a hit on the can (a shot, a slap, a stink bomb, a car) knocks its lid off and
//! flings whoever is inside out of it, dazed, and nobody can hide in that can until its lid is back on.

use std::collections::BTreeMap;

use crate::sim::consts::*;
use crate::sim::step::leave_bin;
use crate::sim::town::{circle_obb, BIN_R};

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::room::msg::{icon, ServerMsg};

#[derive(Debug, Clone, Default)]
pub struct BinsRt {
    pub lid_off: Vec<bool>,
    pub lid_yaw: Vec<f64>,
    /// When each can's lid goes back on (room ms; 0 while it's on).
    pub lid_back: Vec<f64>,
    /// When each hider dove in (room ms).
    pub hidden_at: BTreeMap<i32, f64>,
}

impl BinsRt {
    pub fn new(n: usize) -> Self {
        BinsRt { lid_off: vec![false; n], lid_yaw: vec![0.0; n], lid_back: vec![0.0; n], hidden_at: BTreeMap::new() }
    }
}

impl TownRoom {
    /// One entry per can (the synced maps are filled at publish).
    pub fn bins_ensure(&mut self) {
        let n = self.town.city.bins.len();
        if self.bins.lid_off.len() != n {
            self.bins = BinsRt::new(n);
        }
    }

    /// Who hides in can `i` (`NOBODY` for nobody).
    pub fn bin_occupant(&self, i: i32) -> i32 {
        self.players.iter().find(|(_, p)| p.motion.mode == mode::HIDDEN && p.motion.veh == i).map_or(NOBODY, |(sid, _)| *sid)
    }

    pub fn bin_lid_off(&self, i: i32) -> bool {
        usize::try_from(i).ok().and_then(|i| self.bins.lid_off.get(i)).copied().unwrap_or(false)
    }

    /// In a can long enough that only they (and whoever spectates them) get their updates.
    pub fn bin_secret(&self, sid: i32) -> bool {
        self.players.get(&sid).is_some_and(|p| p.motion.mode == mode::HIDDEN) && self.now - self.bins.hidden_at.get(&sid).copied().unwrap_or(f64::NEG_INFINITY) >= BIN_REVEAL_MS
    }

    /// `sid`'s own step dove into a can.
    pub fn bins_on_hide(&mut self, sid: i32) {
        self.bins.hidden_at.insert(sid, self.now);
    }

    /// `sid`'s own step hopped out of can `i`: back in everyone's sight now, and they see the lid flip.
    pub fn bins_on_unhide(&mut self, sid: i32, i: i32) {
        self.bins.hidden_at.remove(&sid);
        self.reveal(sid);
        let Some(b) = usize::try_from(i).ok().and_then(|i| self.town.city.bins.get(i)).copied() else { return };
        let Some(p) = self.players.get(&sid) else { return };
        // (`y`: which way they hopped, for the lid to flip up on that side)
        let y = (p.motion.vx.atan2(p.motion.vz) * 100.0).round() / 100.0;
        self.broadcast_near(&ServerMsg::Unhide { s: sid, c: i, y: y as f32 }, b.x, b.z, NEAR_EVENTS, Some(sid));
    }

    /// `sid` tried a can someone else already hides in: they hear about it, and so does the one inside.
    pub fn bins_knock(&mut self, i: i32, sid: i32) {
        let who = self.bin_occupant(i);
        if who == NOBODY || who == sid {
            return;
        }
        self.send_to(sid, ServerMsg::Taken { c: i });
        self.send_to(who, ServerMsg::Knock { c: i });
    }

    pub fn bins_forget(&mut self, sid: i32) {
        self.bins.hidden_at.remove(&sid);
    }

    /// Can `i` was hit along (dx, dz) by `by` (`NOBODY` for nobody in particular): its lid flies off and whoever
    /// hides in it pops out, flung away from the hit. Returns who popped out.
    pub fn bins_hit(&mut self, i: i32, by: i32, dx: f64, dz: f64) -> i32 {
        let Some(b) = usize::try_from(i).ok().and_then(|i| self.town.city.bins.get(i)).copied() else { return NOBODY };
        let iu = i as usize;
        let sid = self.bin_occupant(i);
        // a can that's already open (and so empty) just clangs: the shooter drew that themselves
        if self.bins.lid_off[iu] && sid == NOBODY {
            return NOBODY;
        }
        if !self.bins.lid_off[iu] {
            self.bins.lid_off[iu] = true;
            self.bins.lid_yaw[iu] = dx.atan2(dz);
            self.bins.lid_back[iu] = self.now + BIN_LID_MS;
        }
        if sid != NOBODY {
            self.bins_eject(sid, dx, dz, true);
            if by != NOBODY && by != sid {
                if let (Some(f), Some(p)) = (self.roster.get(&by), self.players.get(&sid)) {
                    let text = format!("{} found {} in a trash can!", f.name, p.name);
                    self.feed(text, icon::BIN);
                }
            }
        }
        let l = dx.hypot(dz).max(1e-12);
        let r2 = |v: f64| ((v * 100.0).round() / 100.0) as f32;
        self.broadcast_near(&ServerMsg::Bin { c: i, s: sid, b: by, x: r2(dx / l), z: r2(dz / l) }, b.x, b.z, NEAR_EVENTS, None);
        sid
    }

    /// Out of their can: flung along (dx, dz) (their facing if that's nothing) and knocked down for a moment
    /// (`dazed`, a hit), or hopping out on their own (the fumes, a win).
    pub fn bins_eject(&mut self, sid: i32, dx: f64, dz: f64, dazed: bool) {
        let Some(p) = self.players.get_mut(&sid) else { return };
        let Some(b) = usize::try_from(p.motion.veh).ok().and_then(|i| self.town.city.bins.get(i)).copied() else { return };
        if p.motion.mode != mode::HIDDEN {
            return;
        }
        let l = dx.hypot(dz);
        let (dx, dz) = if l < 1e-6 { (p.motion.yaw.sin(), p.motion.yaw.cos()) } else { (dx / l, dz / l) };
        if dazed {
            // straight up out of the can, like a jack-in-the-box
            leave_bin(&mut p.motion, &b, dx, dz, BIN_POP_SPEED, BIN_POP_UP, 0.0);
            p.motion.mode = mode::KNOCKED;
            p.motion.timer = ticks(BIN_POP_DAZE);
        } else {
            leave_bin(&mut p.motion, &b, dx, dz, BIN_HOP_SPEED, BIN_HOP_UP, BIN_R + 0.05);
        }
        self.bins.hidden_at.remove(&sid);
        self.reveal(sid);
    }

    /// A car body (x, z, yaw, half sizes) ploughed through whatever cans it touches. Whoever pops out is flung
    /// off to the side of it the can was on, out of the car's way (the can took the hit).
    pub fn bins_ram(&mut self, x: f64, z: f64, yaw: f64, half_w: f64, half_l: f64, by: i32) {
        let (rx, rz) = (yaw.cos(), -yaw.sin());
        let town = self.town.clone();
        for (i, b) in town.city.bins.iter().enumerate() {
            if (b.x - x).powi(2) + (b.z - z).powi(2) > 25.0 {
                continue;
            }
            if !circle_obb(b.x, b.z, BIN_R + 0.3, x, z, yaw, half_w, half_l, None) {
                continue;
            }
            let side = if (b.x - x) * rx + (b.z - z) * rz < 0.0 { -1.0 } else { 1.0 };
            self.bins_hit(i as i32, by, rx * side, rz * side);
        }
    }

    /// Lids go back on once their time is up.
    pub fn bins_step(&mut self) {
        let now = self.now;
        for i in 0..self.bins.lid_off.len() {
            // (a lid that is off always has its time)
            if self.bins.lid_off[i] && self.bins.lid_back[i] == 0.0 {
                self.bins.lid_back[i] = now + BIN_LID_MS;
            }
            if self.bins.lid_back[i] == 0.0 || now < self.bins.lid_back[i] {
                continue;
            }
            self.bins.lid_back[i] = 0.0;
            self.bins.lid_off[i] = false;
        }
    }

    /// A new round: every lid back on.
    pub fn bins_reset(&mut self) {
        self.bins.lid_off.fill(false);
        self.bins.lid_back.fill(0.0);
        self.bins.hidden_at.clear();
    }
}
