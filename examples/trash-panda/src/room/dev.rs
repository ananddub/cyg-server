//! Test/dev hooks (the original's `dbg_*` messages). The handlers always exist (tests drive them); the wire
//! entry points are only routed with the `dev` feature.

use crate::sim::consts::*;
use crate::sim::step::{add_ammo, get_ammo};
use crate::sim::train::TRAIN_SLOTS;

use crate::room::game::TownRoom;

impl TownRoom {
    /// Teleport yourself. With `yaw` while driving, the car comes along (and faces `yaw`).
    pub fn dbg_tp(&mut self, sid: i32, x: f64, z: f64, y: Option<f64>, yaw: Option<f64>) {
        if !x.is_finite() || !z.is_finite() {
            return;
        }
        let Some(p) = self.players.get_mut(&sid) else { return };
        p.life = p.life.wrapping_add(1);
        let driving = p.motion.mode == mode::DRIVING;
        let veh = p.motion.veh;
        if driving {
            if let Some(yaw) = yaw.filter(|v| v.is_finite()) {
                let s = &mut p.motion;
                s.x = x;
                s.z = z;
                s.y = 0.0;
                s.yaw = yaw;
                s.vx = 0.0;
                s.vy = 0.0;
                s.vz = 0.0;
                s.steer = 0.0;
                s.yaw_rate = 0.0;
                if let Some(c) = self.car_mut(veh) {
                    c.x = x;
                    c.z = z;
                    c.y = 0.0;
                    c.yaw = yaw;
                    c.vx = 0.0;
                    c.vz = 0.0;
                }
                return;
            }
        }
        // (a gull stays a gull: up where it was, or at `y`)
        if p.motion.mode == mode::GULL {
            let s = &mut p.motion;
            s.x = x;
            s.z = z;
            s.y = y.unwrap_or(s.y);
            s.vx = 0.0;
            s.vy = 0.0;
            s.vz = 0.0;
            s.timer = 0;
            return;
        }
        if driving {
            self.release_car(sid);
        }
        let s = &mut self.players.get_mut(&sid).unwrap().motion;
        s.x = x;
        s.z = z;
        s.y = y.unwrap_or(0.0);
        s.vx = 0.0;
        s.vy = 0.0;
        s.vz = 0.0;
        s.mode = mode::FOOT;
        s.veh = -1;
        s.grounded = true;
        s.charge = 0;
        s.coyote = 0;
        s.timer = 0;
    }

    /// Stand on a train roof: car `slot`, at train coordinate `u` (0 at the train's nose, negative toward its tail).
    pub fn dbg_ride(&mut self, sid: i32, slot: i32, u: f64) {
        if slot < 0 || slot as usize >= TRAIN_SLOTS || !u.is_finite() || !self.players.contains_key(&sid) {
            return;
        }
        if self.players[&sid].motion.mode == mode::DRIVING {
            self.release_car(sid);
        }
        let p = self.players.get_mut(&sid).unwrap();
        p.life = p.life.wrapping_add(1);
        let s = &mut p.motion;
        s.charge = 0;
        s.mode = mode::TRAIN;
        s.veh = slot;
        s.lx = 0.0;
        s.ly = TRAIN_ROOF;
        s.lz = u;
        s.lyaw = 0.0;
        s.vx = 0.0;
        s.vy = 0.0;
        s.vz = 0.0;
        s.grounded = true;
    }

    /// Give yourself the zoomies for `s` seconds (0 ends them).
    pub fn dbg_zoomies(&mut self, sid: i32, s: f64) {
        if let Some(p) = self.players.get_mut(&sid) {
            if p.motion.mode != mode::DEAD && s.is_finite() {
                p.motion.zoomies = ticks(s).clamp(0, 0xffff);
            }
        }
    }

    /// Set your own health (to get knocked out quickly in a scripted round).
    pub fn dbg_hp(&mut self, sid: i32, hp: i32) {
        if let Some(p) = self.players.get_mut(&sid) {
            if p.motion.mode != mode::DEAD {
                p.hp = hp.clamp(1, PLAYER_MAX_HP as i32);
            }
        }
    }

    /// Set your ammo for weapon `w` (1-4) to `n`.
    pub fn dbg_ammo(&mut self, sid: i32, w: i32, n: i32) {
        if !(weapon::PISTOL..=weapon::GRENADE).contains(&w) {
            return;
        }
        if let Some(p) = self.players.get_mut(&sid) {
            let have = get_ammo(&p.motion, w) as i32;
            add_ammo(&mut p.motion, w, n - have);
        }
    }

    /// Knock yourself out (in a live round: out of it, a gull soon).
    pub fn dbg_ko(&mut self, sid: i32) {
        self.damage_player(sid, 999.0, None, "zone", -1);
    }

    /// Out of the round: hatch as a gull now.
    pub fn dbg_gull(&mut self, sid: i32) {
        self.gulls_toggle(sid, true);
    }

    /// Down manhole `i`, as if you'd dived in.
    pub fn dbg_sewer(&mut self, sid: i32, i: i32) {
        let Some(m) = usize::try_from(i).ok().and_then(|i| self.town.sewer.manholes.get(i)).map(|m| (m.x, m.z, m.edge, m.s)) else { return };
        let Some(p) = self.players.get(&sid) else { return };
        if p.motion.mode == mode::DEAD || p.motion.mode == mode::GULL {
            return;
        }
        if p.motion.mode == mode::DRIVING {
            self.release_car(sid);
        }
        let p = self.players.get_mut(&sid).unwrap();
        p.life = p.life.wrapping_add(1);
        let s = &mut p.motion;
        s.mode = mode::SEWER;
        s.veh = m.2 as i32;
        s.lx = m.3;
        s.lz = f64::from(i);
        s.vx = 0.0;
        s.vy = 0.0;
        s.vz = 0.0;
        s.x = m.0;
        s.z = m.1;
        s.charge = 0;
        s.timer = 0;
        self.sewers_on_dive(sid, i);
    }

    /// Drive the round: `phase` 0 warmup, 1 countdown, 2 live (GO now); `skip_ms` fast-forwards the fumes.
    pub fn dbg_round(&mut self, phase: i32, skip_ms: f64) {
        match phase {
            0 => self.to_warmup(),
            1 => self.start_countdown(),
            2 if self.round.phase == round_phase::COUNTDOWN => {
                self.round.go_at = self.now;
                self.round.ends_at = self.now;
            }
            _ => {}
        }
        if skip_ms.is_finite() && skip_ms != 0.0 {
            self.skip_zone(skip_ms);
        }
    }
}
