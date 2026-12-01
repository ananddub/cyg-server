//! Server-driven townsfolk (port of `Pedestrians.ts`): stroll the sidewalks, panic at gunfire, fly when hit.

use crate::sim::consts::*;
use crate::sim::step::{step_npc_flight, wrap_angle, NpcBody, RunOver};

use crate::room::game::TownRoom;
use crate::state::model::{Brain, NpcRt};

impl TownRoom {
    pub fn peds_populate(&mut self) {
        for _ in 0..NPC_COUNT {
            let look = (self.rand() * 4294967295.0).floor() as u32;
            self.npcs.push(NpcRt { look, ..Default::default() });
            let i = self.npcs.len() - 1;
            self.peds_place_at_random_node(i);
        }
    }

    /// A new round: everyone back on the sidewalks, calm.
    pub fn peds_reset_all(&mut self) {
        for i in 0..self.npcs.len() {
            self.npcs[i].brain = Brain::default();
            self.peds_place_at_random_node(i);
        }
    }

    fn peds_place_at_random_node(&mut self, i: usize) {
        let town = self.town.clone();
        let nav = &town.city.nav;
        if nav.is_empty() {
            return;
        }
        // during a round, somewhere outside the fumes if we can find it
        let mut node = (self.rand() * nav.len() as f64) as usize % nav.len();
        for _ in 0..12 {
            if !self.outside(nav[node].x, nav[node].z) {
                break;
            }
            node = (self.rand() * nav.len() as f64) as usize % nav.len();
        }
        let n = &nav[node];
        let to = n.links[(self.rand() * n.links.len() as f64) as usize % n.links.len()];
        let t = self.rand();
        let m = &nav[to];
        let npc = &mut self.npcs[i];
        npc.brain.from = node;
        npc.brain.to = to;
        npc.x = n.x + (m.x - n.x) * t;
        npc.z = n.z + (m.z - n.z) * t;
        npc.y = 0.0;
        npc.vx = 0.0;
        npc.vy = 0.0;
        npc.vz = 0.0;
        npc.state = npc_state::WALK;
    }

    pub fn peds_step(&mut self, dt: f64) {
        let now = self.now;
        let town = self.town.clone();
        let nav = &town.city.nav;
        if nav.is_empty() {
            return;
        }
        let zone = self.round.zs;
        for i in 0..self.npcs.len() {
            // caught in the fumes: run for the middle (away from a point out past the edge), and if they're
            // still in it after a while, they're gone
            let (nx, nz, state) = (self.npcs[i].x, self.npcs[i].z, self.npcs[i].state);
            if state <= npc_state::FLEE && self.outside(nx, nz) {
                let n = &mut self.npcs[i];
                if n.brain.gassed == 0.0 {
                    n.brain.gassed = now;
                }
                if now - n.brain.gassed > 8000.0 {
                    n.state = npc_state::HIDDEN;
                    n.brain.until = now + 3000.0;
                    n.brain.gassed = 0.0;
                    continue;
                }
                if n.state == npc_state::WALK || now > n.brain.until - 4000.0 {
                    let (dx, dz) = (n.x - zone.x, n.z - zone.z);
                    let d = dx.hypot(dz).max(1e-12);
                    n.state = npc_state::FLEE;
                    n.brain.until = now + 5000.0;
                    n.brain.danger_x = n.x + (dx / d) * 30.0;
                    n.brain.danger_z = n.z + (dz / d) * 30.0;
                    // heading further out? turn around now
                    let t = &nav[n.brain.to];
                    if (t.x - zone.x).hypot(t.z - zone.z) > d {
                        std::mem::swap(&mut n.brain.to, &mut n.brain.from);
                    }
                }
            } else {
                self.npcs[i].brain.gassed = 0.0;
            }
            match self.npcs[i].state {
                npc_state::WALK | npc_state::FLEE => {
                    let n = &mut self.npcs[i];
                    if n.state == npc_state::FLEE && now > n.brain.until {
                        n.state = npc_state::WALK;
                    }
                    let speed = if n.state == npc_state::FLEE { NPC_RUN_SPEED } else { NPC_WALK_SPEED };
                    let t = &nav[n.brain.to];
                    let (mut dx, mut dz) = (t.x - n.x, t.z - n.z);
                    let d = dx.hypot(dz);
                    if d < 0.5 {
                        self.peds_choose_next(i);
                        continue;
                    }
                    dx /= d;
                    dz /= d;
                    n.vx = dx * speed;
                    n.vz = dz * speed;
                    n.x += n.vx * dt;
                    n.z += n.vz * dt;
                    n.yaw += wrap_angle(dx.atan2(dz) - n.yaw) * (10.0 * dt).min(1.0);
                }
                npc_state::FLYING => {
                    // (a run-over's flight is stepped to `flown_to` already: it goes on from there)
                    let b = &mut self.npcs[i].brain;
                    let span = if b.flown_to != 0.0 { dt.min((now - b.flown_to) / 1000.0) } else { dt };
                    if span <= 0.0 {
                        continue;
                    }
                    b.flown_to = 0.0;
                    self.peds_fly(i, span);
                }
                npc_state::KO => {
                    let n = &mut self.npcs[i];
                    if now > n.brain.until {
                        n.state = npc_state::HIDDEN;
                        n.brain.until = now + 3000.0;
                    }
                }
                npc_state::HIDDEN => {
                    if now > self.npcs[i].brain.until {
                        self.peds_place_at_random_node(i);
                    }
                }
                _ => {}
            }
        }
    }

    /// One step of a flight: off walls, bouncing, and lying KO once it's over.
    fn peds_fly(&mut self, i: usize, dt: f64) {
        let town = self.town.clone();
        let now = self.now;
        let n = &mut self.npcs[i];
        n.yaw += 9.0 * dt;
        let mut body = NpcBody { x: n.x, y: n.y, z: n.z, vx: n.vx, vy: n.vy, vz: n.vz };
        let landed = step_npc_flight(&town, &mut body, dt);
        n.x = body.x;
        n.y = body.y;
        n.z = body.z;
        n.vx = body.vx;
        n.vy = body.vy;
        n.vz = body.vz;
        if landed {
            n.state = npc_state::KO;
            n.brain.until = now + 6000.0;
        }
    }

    fn peds_choose_next(&mut self, i: usize) {
        let town = self.town.clone();
        let nav = &town.city.nav;
        let at = self.npcs[i].brain.to;
        let node = &nav[at];
        let r = self.rand();
        let mut next = node.links[(r * node.links.len() as f64) as usize % node.links.len()];
        let fleeing = self.npcs[i].state == npc_state::FLEE;
        let b = &self.npcs[i].brain;
        if fleeing {
            // run to whichever neighbour is farthest from the danger
            let mut best = -1.0;
            for &l in &node.links {
                let m = &nav[l];
                let d = (m.x - b.danger_x).powi(2) + (m.z - b.danger_z).powi(2);
                if d > best {
                    best = d;
                    next = l;
                }
            }
        } else if next == b.from && node.links.len() > 1 {
            let r2 = self.rand();
            if r2 < 0.8 {
                let pos = node.links.iter().position(|&l| l == next).unwrap_or(0);
                next = node.links[(pos + 1) % node.links.len()];
            }
        }
        let b = &mut self.npcs[i].brain;
        b.from = at;
        b.to = next;
    }

    /// Everyone within `radius` of (x, z) panics.
    pub fn peds_scare(&mut self, x: f64, z: f64, radius: f64) {
        let now = self.now;
        let town = self.town.clone();
        let nav = &town.city.nav;
        for i in 0..self.npcs.len() {
            let n = &self.npcs[i];
            if n.state > npc_state::FLEE || (n.x - x).powi(2) + (n.z - z).powi(2) > radius * radius {
                continue;
            }
            let extra = self.rand() * 3000.0;
            let n = &mut self.npcs[i];
            n.state = npc_state::FLEE;
            n.brain.until = now + 5000.0 + extra;
            n.brain.danger_x = x;
            n.brain.danger_z = z;
            // turn around right away if we're walking toward the danger
            let t = &nav[n.brain.to];
            if (t.x - x).powi(2) + (t.z - z).powi(2) < (n.x - x).powi(2) + (n.z - z).powi(2) {
                std::mem::swap(&mut n.brain.to, &mut n.brain.from);
            }
        }
    }

    /// Send townsperson `i` flying.
    pub fn peds_launch(&mut self, i: usize, vx: f64, vy: f64, vz: f64) {
        let Some(n) = self.npcs.get_mut(i) else { return };
        n.state = npc_state::FLYING;
        n.vx = vx;
        n.vy = vy;
        n.vz = vz;
        n.y = n.y.max(0.05);
    }

    /// Send `i` flying from the run-over `h` as of `age_ms` before the end of this tick: already that far into
    /// the flight. A driver's client drew this very flight from that instant on, so this way it carries on
    /// along the same path for them.
    pub fn peds_launch_from(&mut self, i: usize, h: &RunOver, age_ms: f64) {
        let now = self.now;
        let Some(n) = self.npcs.get_mut(i) else { return };
        n.x = h.x;
        n.y = h.y;
        n.z = h.z;
        self.peds_launch(i, h.vx, h.vy, h.vz);
        let step = 1.0 / TICK_RATE;
        let mut left = age_ms.min(MAX_REWIND_MS) / 1000.0;
        while left > 1e-6 && self.npcs[i].state == npc_state::FLYING {
            self.peds_fly(i, step.min(left));
            left -= step;
        }
        self.npcs[i].brain.flown_to = now - age_ms.min(0.0);
    }

    /// The AI driver of a stolen car tumbles out and runs off screaming.
    pub fn peds_eject_driver(&mut self, car: i32) {
        let Some(c) = self.car(car) else { return };
        let (cx, cz, yaw) = (c.x, c.z, c.yaw);
        let Some(pick) = self.npcs.iter().position(|n| n.state == npc_state::HIDDEN) else { return };
        let (lx, lz) = (yaw.cos(), -yaw.sin());
        let town = self.town.clone();
        let n = &mut self.npcs[pick];
        n.x = cx + lx * 1.6;
        n.z = cz + lz * 1.6;
        n.y = 0.0;
        // join the nearest sidewalk node
        let mut best = 0;
        let mut best_d = f64::INFINITY;
        for (i, v) in town.city.nav.iter().enumerate() {
            let d = (v.x - n.x).powi(2) + (v.z - n.z).powi(2);
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        n.brain.from = best;
        n.brain.to = best;
        n.brain.danger_x = cx;
        n.brain.danger_z = cz;
        self.peds_launch(pick, lx * 5.0, 4.0, lz * 5.0);
    }
}
