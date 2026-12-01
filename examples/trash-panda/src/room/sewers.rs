//! The sewer, on the server's side (port of `Sewers.ts`): the manholes' lids, and keeping who's down
//! there a secret.
//!
//! Like a trash can, the sewer is somewhere the server keeps a secret: a raccoon down a manhole is dropped
//! from everyone else's `StateView` once those around have seen it dive (`sewer_secret`), and isn't sent to
//! anyone again (but whoever watches it) until it climbs back out. What gives it away is noise: every
//! manhole it passes under rattles for whoever is near (`sewers_rattle`).
//!
//! Nobody stays down for good: a breath runs out (the shared step brings them up; the last few seconds, the
//! manhole over them coughs), and for the showdown the sewer floods.

use std::collections::BTreeMap;

use crate::sim::consts::*;
use crate::sim::sewer::sewer_flooded;
use crate::sim::step::air_left;

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::state::model::lid_byte;
use crate::room::msg::{hole_event, icon, ServerMsg};

#[derive(Debug, Clone, Default)]
pub struct SewersRt {
    /// The manholes whose lids are off, with which way the lid fell (256ths of a turn).
    pub open: BTreeMap<usize, u8>,
    /// When each open lid goes back on (room ms).
    pub lid_back: BTreeMap<usize, f64>,
    /// When each raccoon down there went down (room ms).
    pub down_at: BTreeMap<i32, f64>,
    /// When each raccoon short of breath down there coughs next (room ms).
    pub cough_at: BTreeMap<i32, f64>,
    pub flooded: bool,
}

impl TownRoom {
    pub fn sewer_is_open(&self, i: usize) -> bool {
        self.sewers.open.contains_key(&i)
    }

    pub fn is_flooded(&self) -> bool {
        let r = &self.round;
        sewer_flooded(r.phase, r.entrants, r.alive, r.zone.stage)
    }

    /// Down there long enough that only they (and whoever watches them) get their updates: those around saw the
    /// dive (`BIN_REVEAL_MS`), or it has set off along a pipe already (which pipe, and which way, is the secret).
    pub fn sewer_secret(&self, sid: i32) -> bool {
        let Some(p) = self.players.get(&sid) else { return false };
        p.motion.mode == mode::SEWER && (p.motion.vx != 0.0 || self.now - self.sewers.down_at.get(&sid).copied().unwrap_or(f64::NEG_INFINITY) >= BIN_REVEAL_MS)
    }

    /// `sid`'s step went down manhole `i` (dove in, or fell into the open hole): its lid rattles shut over them.
    pub fn sewers_on_dive(&mut self, sid: i32, i: i32) {
        self.sewers.down_at.insert(sid, self.now);
        let Some(m) = self.hole(i) else { return };
        self.broadcast_near(&ServerMsg::Manhole { m: i, s: sid, e: hole_event::IN }, m.0, m.1, NEAR_EVENTS, Some(sid));
    }

    /// `sid`'s step climbed out of manhole `i`: the lid flies off (the way they hopped), and they're back in
    /// everyone's sight.
    pub fn sewers_on_climb(&mut self, sid: i32, i: i32) {
        self.sewers.down_at.remove(&sid);
        self.reveal(sid);
        let Some(p) = self.players.get(&sid) else { return };
        let yaw = p.motion.vx.atan2(p.motion.vz) + std::f64::consts::PI;
        self.sewers_open(i, yaw);
        let Some(m) = self.hole(i) else { return };
        self.broadcast_near(&ServerMsg::Manhole { m: i, s: sid, e: hole_event::OUT }, m.0, m.1, NEAR_EVENTS, Some(sid));
    }

    fn hole(&self, i: i32) -> Option<(f64, f64)> {
        usize::try_from(i).ok().and_then(|i| self.town.sewer.manholes.get(i)).map(|m| (m.x, m.z))
    }

    /// The manholes `sid` just scurried under: they rattle and puff for whoever is near (not for them: their
    /// client did it).
    pub fn sewers_rattle(&mut self, sid: i32, holes: &[u32]) {
        for &i in holes {
            if let Some(m) = self.hole(i as i32) {
                self.broadcast_near(&ServerMsg::Manhole { m: i as i32, s: NOBODY, e: hole_event::RATTLE }, m.0, m.1, NEAR_EVENTS, Some(sid));
            }
        }
    }

    /// Lid `i` off, lying toward `yaw`, for `MANHOLE_OPEN_MS` (again, if it was off already).
    pub fn sewers_open(&mut self, i: i32, yaw: f64) {
        if self.hole(i).is_none() {
            return;
        }
        let i = i as usize;
        self.sewers.open.insert(i, lid_byte(yaw));
        self.sewers.lid_back.insert(i, self.now + MANHOLE_OPEN_MS);
    }

    /// Whoever is under a manhole within `MANHOLE_BLAST_R` of a stink bomb going off at (x, z) is gassed out:
    /// up out of it (the lid flies), dazed. `by` gets the credit for what follows.
    pub fn sewers_blast(&mut self, x: f64, z: f64, by: i32) {
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            let Some(p) = self.players.get(&sid) else { continue };
            if p.motion.mode != mode::SEWER || p.motion.vx != 0.0 {
                continue;
            }
            let Some(m) = self.hole(p.motion.lz as i32) else { continue };
            if (m.0 - x).powi(2) + (m.1 - z).powi(2) > MANHOLE_BLAST_R.powi(2) {
                continue;
            }
            let name = p.name.clone();
            self.sewers_eject(sid, (m.0 - x).atan2(m.1 - z), true);
            if by != NOBODY && by != sid {
                self.br_note_hit(sid, by);
                if let Some(f) = self.roster.get(&by) {
                    let text = format!("{} gassed {name} out of the sewer!", f.name);
                    self.feed(text, icon::FUMES);
                }
            }
        }
    }

    /// Up out of the manhole they're under (or last passed), flung along `yaw`, and (`dazed`) knocked flat a
    /// moment: gassed out, or the round's over. Not their step's doing: their client corrects.
    pub fn sewers_eject(&mut self, sid: i32, yaw: f64, dazed: bool) {
        let Some(p) = self.players.get_mut(&sid) else { return };
        if p.motion.mode != mode::SEWER {
            return;
        }
        let i = p.motion.lz as i32;
        let m = usize::try_from(i).ok().and_then(|i| self.town.sewer.manholes.get(i)).map(|m| (m.x, m.z));
        let s = &mut p.motion;
        s.mode = if dazed { mode::KNOCKED } else { mode::FOOT };
        s.veh = -1;
        if let Some(m) = m {
            s.x = m.0;
            s.z = m.1;
        }
        s.y = 0.05;
        s.vx = yaw.sin() * SEWER_POP_SPEED * 1.4;
        s.vz = yaw.cos() * SEWER_POP_SPEED * 1.4;
        s.vy = SEWER_POP_UP;
        s.lx = 0.0;
        s.lz = 0.0;
        s.grounded = false;
        s.coyote = 0;
        s.timer = if dazed { ticks(0.8) } else { 0 };
        self.sewers.down_at.remove(&sid);
        self.reveal(sid);
        if let Some(m) = m {
            self.sewers_open(i, yaw + std::f64::consts::PI);
            self.broadcast_near(&ServerMsg::Manhole { m: i, s: sid, e: hole_event::OUT }, m.0, m.1, NEAR_EVENTS, None);
        }
    }

    pub fn sewers_forget(&mut self, sid: i32) {
        self.sewers.down_at.remove(&sid);
        self.sewers.cough_at.remove(&sid);
    }

    /// Lids go back on once their time is up; the breathless cough; a flood washes everyone out.
    pub fn sewers_step(&mut self) {
        let now = self.now;
        let flooded = self.is_flooded();
        if flooded && !self.sewers.flooded {
            self.feed("The sewer is flooding!".into(), icon::MANHOLE);
        }
        self.sewers.flooded = flooded;
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            let Some(p) = self.players.get(&sid) else { continue };
            if p.motion.mode != mode::SEWER {
                continue;
            }
            if flooded {
                let yaw = p.motion.yaw;
                self.sewers_eject(sid, yaw, false);
                continue;
            }
            if air_left(p.motion.stench) > SEWER_COUGH_S || now < self.sewers.cough_at.get(&sid).copied().unwrap_or(0.0) {
                continue;
            }
            self.sewers.cough_at.insert(sid, now + SEWER_COUGH_MS);
            // (from the manhole they're under, or last passed)
            let i = p.motion.lz as i32;
            if let Some(m) = self.hole(i) {
                self.broadcast_near(&ServerMsg::Manhole { m: i, s: NOBODY, e: hole_event::COUGH }, m.0, m.1, NEAR_EVENTS, Some(sid));
            }
        }
        let open: Vec<usize> = self.sewers.open.keys().copied().collect();
        for i in open {
            let back = *self.sewers.lid_back.entry(i).or_insert(now + MANHOLE_OPEN_MS);
            if now < back {
                continue;
            }
            self.sewers.lid_back.remove(&i);
            self.sewers.open.remove(&i);
            self.holes_st.remove(hole_eid(i as i32));
        }
    }

    /// A new round: every lid back on.
    pub fn sewers_reset(&mut self) {
        let open: Vec<usize> = self.sewers.open.keys().copied().collect();
        for i in open {
            self.holes_st.remove(hole_eid(i as i32));
        }
        self.sewers.open.clear();
        self.sewers.lid_back.clear();
        self.sewers.down_at.clear();
        self.sewers.cough_at.clear();
        self.sewers.flooded = false;
    }
}
