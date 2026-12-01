//! Traffic (port of `Traffic.ts`): AI cars on the lanes, parked cars, free bodies (coasting, flying,
//! wrecks) and the recycling of abandoned ones.

use std::rc::Rc;

use crate::sim::consts::*;
use crate::sim::geom::{line_at, Line, LinePoint};
use crate::sim::lanes::connector;
use crate::sim::step::{coast_car, collide_car_static, wrap_angle, CoastPose, CoastSpin};

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::state::model::Ai;
use crate::room::msg::ServerMsg;
use crate::room::poles::PoleView;

/// Arc length along `l` of the point nearest (x, z), looking between arc lengths `s0` and `s1`.
pub fn nearest_on(l: &Line, x: f64, z: f64, s0: f64, s1: f64) -> f64 {
    let (pts, cum) = (&l.pts, &l.cum);
    let mut best = s0.min(l.len).max(0.0);
    let mut best_d = f64::INFINITY;
    for i in 1..pts.len() {
        if cum[i] < s0 || cum[i - 1] > s1 {
            continue;
        }
        let (a, b) = (pts[i - 1], pts[i]);
        let (dx, dz) = (b.x - a.x, b.z - a.z);
        let l2 = dx * dx + dz * dz;
        let mut t = if l2 > 0.0 { ((x - a.x) * dx + (z - a.z) * dz) / l2 } else { 0.0 };
        t = t.clamp(0.0, 1.0);
        let (px, pz) = (a.x + dx * t - x, a.z + dz * t - z);
        let d = px * px + pz * pz;
        if d < best_d {
            best_d = d;
            best = cum[i - 1] + (cum[i] - cum[i - 1]) * t;
        }
    }
    best
}

fn at(l: &Line, s: f64) -> LinePoint {
    let mut p = LinePoint::default();
    line_at(l, s, &mut p);
    p
}

impl TownRoom {
    pub fn traffic_populate(&mut self) {
        for i in 0..AI_TRAFFIC {
            let kind = if i % 7 == 3 { 2 } else if i % 5 == 1 { 1 } else if i % 9 == 4 { 3 } else { 0 };
            let id = self.new_car(kind, 0.0, 0.0, 0.0);
            let seed = i * 7 + (self.rand() * 5.0).floor() as usize;
            self.place_on_lane(id, seed);
        }
        let town = self.town.clone();
        for (i, s) in town.city.parking.iter().take(PARKED_CARS).enumerate() {
            let kind = if i % 6 == 2 { 3 } else if i % 4 == 1 { 1 } else { 0 };
            self.new_car(kind, s.x, s.z, s.yaw);
        }
    }

    /// A new round: AI cars back onto the lanes, parked cars back home (repaired, wrecks repainted). Car ids, and
    /// so the synced entities, stay the same.
    pub fn traffic_reset_all(&mut self) {
        let town = self.town.clone();
        for i in 0..self.cars.len() {
            if self.cars[i].truck {
                // (the garbage truck goes home with Garbage Day's reset)
                continue;
            }
            let t = CAR_TYPES[self.cars[i].kind];
            if self.cars[i].state == 2 {
                let paint = t.paint[(self.rand() * t.paint.len() as f64) as usize % t.paint.len()];
                self.cars[i].paint = paint;
            }
            let id = self.cars[i].id;
            self.cars[i].siren = false;
            self.cars[i].siren_until = 0.0;
            if id as usize <= AI_TRAFFIC {
                let seed = (id as usize - 1) * 7 + (self.rand() * 5.0).floor() as usize;
                self.place_on_lane(id, seed);
                continue;
            }
            // parked cars were created after the AI ones, in parking-spot order
            let home = town.city.parking.get(id as usize - AI_TRAFFIC - 1);
            let now = self.now;
            let car = &mut self.cars[i];
            if let Some(h) = home {
                car.x = h.x;
                car.z = h.z;
                car.yaw = h.yaw;
            }
            car.y = 0.0;
            car.vx = 0.0;
            car.vz = 0.0;
            car.steer = 0.0;
            car.driver = NOBODY;
            car.state = 0;
            car.hp = CAR_MAX_HP;
            car.vy = 0.0;
            car.yaw_rate = 0.0;
            car.ai = None;
            car.idle_since = now;
            car.burn_until = 0.0;
            car.wreck_until = 0.0;
            car.last_hit_by = NOBODY;
        }
    }

    /// Put car `id` on a lane as AI traffic, using `seed` to pick the spot (inside the fumes' circle, if it can).
    pub fn place_on_lane(&mut self, id: i32, seed: usize) {
        for k in 0..12 {
            self.place_at(id, seed + k * 131);
            let Some(c) = self.car(id) else { return };
            if !self.outside(c.x, c.z) {
                return;
            }
        }
    }

    fn place_at(&mut self, id: i32, seed: usize) {
        let town = self.town.clone();
        // somewhere along the middle half of a lane long enough, not on top of another car
        let ok: Vec<usize> = town.lanes.iter().enumerate().filter(|(_, l)| l.line.len > 20.0).map(|(i, _)| i).collect();
        if ok.is_empty() {
            return;
        }
        let mut lane = ok[seed % ok.len()];
        let mut s = 0.0;
        for k in 0..8usize {
            lane = ok[(seed + k * 37) % ok.len()];
            let l = &town.lanes[lane].line;
            s = l.len * (0.25 + 0.5 * ((seed as f64 * 0.618 + k as f64 * 0.31) % 1.0));
            let p = at(l, s);
            let clear = self.cars.iter().all(|o| o.id == id || (o.x - p.x).powi(2) + (o.z - p.z).powi(2) >= 81.0);
            if clear {
                break;
            }
        }
        let p = at(&town.lanes[lane].line, s);
        let next = self.choose_next(lane);
        let now = self.now;
        let Some(car) = self.car_mut(id) else { return };
        car.x = p.x;
        car.z = p.z;
        car.y = 0.0;
        car.yaw = p.dx.atan2(p.dz);
        car.vx = 0.0;
        car.vz = 0.0;
        car.driver = NPC_DRIVER;
        car.state = 0;
        car.hp = CAR_MAX_HP;
        car.vy = 0.0;
        car.yaw_rate = 0.0;
        car.ai = Some(Ai { lane, s, next, check_x: car.x, check_z: car.z, check_at: now, ..Default::default() });
        car.burn_until = 0.0;
        car.wreck_until = 0.0;
        car.last_hit_by = NOBODY;
    }

    /// Which lane to turn into at the end of `lane`: straight on twice as often as a turn, never back unless it's
    /// a dead end. During a round, only lanes that end well inside the fumes' circle, or failing that the one that
    /// ends nearest its middle.
    fn choose_next(&mut self, lane: usize) -> usize {
        let town = self.town.clone();
        let l = &town.lanes[lane];
        let e = at(&l.line, l.line.len);
        let mut options: Vec<usize> = Vec::new();
        for &n in &l.next {
            let s = at(&town.lanes[n].line, 0.0);
            let straight = e.dx * s.dx + e.dz * s.dz > 0.85;
            options.push(n);
            if straight {
                options.push(n);
            }
        }
        if options.is_empty() {
            return lane;
        }
        if self.live() {
            let z = self.round.zs;
            let depth = |n: usize| {
                let end = &town.city.roads.nodes[town.lanes[n].to];
                (end.x - z.x).hypot(end.z - z.z) - z.r
            };
            let safe: Vec<usize> = options.iter().copied().filter(|&n| depth(n) <= -8.0).collect();
            options = if safe.is_empty() { vec![options.iter().copied().reduce(|a, b| if depth(a) <= depth(b) { a } else { b }).unwrap()] } else { safe };
        }
        options[(self.rand() * options.len() as f64) as usize % options.len()]
    }

    fn conn(&mut self, a: usize, b: usize) -> Rc<Line> {
        if let Some(c) = self.conns.get(&(a, b)) {
            return c.clone();
        }
        let c = Rc::new(connector(&self.town.lanes, a, b));
        self.conns.insert((a, b), c.clone());
        c
    }

    /// The line we're driving along now: our lane, or the curve from it into the next one.
    fn piece(&mut self, ai: &Ai) -> Rc<Line> {
        if ai.turning {
            self.conn(ai.lane, ai.next)
        } else {
            Rc::new(self.town.lanes[ai.lane].line.clone())
        }
    }

    /// The point `d` m further along our way from `s`: through the turn and on into the next lane.
    fn ahead(&mut self, ai: &Ai, d: f64) -> LinePoint {
        let mut line = self.piece(ai);
        let mut s = ai.s + d;
        if s > line.len {
            s -= line.len;
            if !ai.turning {
                line = self.conn(ai.lane, ai.next);
                if s > line.len {
                    s -= line.len;
                    line = Rc::new(self.town.lanes[ai.next].line.clone());
                }
            } else {
                line = Rc::new(self.town.lanes[ai.next].line.clone());
            }
        }
        at(&line, s)
    }

    pub fn traffic_step(&mut self, dt: f64) {
        let now = self.now;
        let mut ai_count = 0;
        // what an AI car might stop for (`blocked`), read once; each car's entry follows it as it moves
        let mut pos: Vec<(f64, f64)> = self.cars.iter().map(|c| (c.x, c.z)).collect();
        for k in 0..self.cars.len() {
            if self.step_car(k, &pos, dt, now) {
                ai_count += 1;
            }
            pos[k] = (self.cars[k].x, self.cars[k].z);
        }

        // keep the streets busy: recycle abandoned cars nobody is looking at
        if ai_count < AI_TRAFFIC {
            for k in 0..self.cars.len() {
                let c = &self.cars[k];
                if c.driver != NOBODY || c.state != 0 || c.ai.is_some() || c.truck {
                    continue;
                }
                if now - c.idle_since < 25000.0 || self.has_riders(c.id) {
                    continue;
                }
                if !self.far_from_players(c.x, c.z, 60.0) {
                    continue;
                }
                let id = c.id;
                let seed = (self.rand() * 1000.0).floor() as usize;
                self.place_on_lane(id, seed);
                let c = &mut self.cars[k];
                let (cx, cz) = (c.x, c.z);
                if !self.far_from_players(cx, cz, 40.0) {
                    let c = &mut self.cars[k];
                    c.driver = NOBODY;
                    c.ai = None;
                    c.idle_since = now;
                    continue;
                }
                break;
            }
        }
    }

    /// One car's step (`k`: its index). True if it's AI traffic.
    fn step_car(&mut self, k: usize, pos: &[(f64, f64)], dt: f64, now: f64) -> bool {
        if self.cars[k].home {
            return false;
        }
        let id = self.cars[k].id;
        if self.cars[k].state == 2 {
            self.free_body(k, dt);
            let c = &self.cars[k];
            if !c.truck && now >= c.wreck_until && !self.has_riders(id) && self.far_from_players(c.x, c.z, 45.0) {
                self.respawn_wreck(k);
            }
            return false;
        }
        if self.cars[k].state == 1 && now >= self.cars[k].burn_until {
            self.explode_car(id);
            return false;
        }
        let c = &mut self.cars[k];
        if c.siren && now > c.siren_until {
            c.siren = false;
        }
        if c.driver != NOBODY && c.driver != NPC_DRIVER {
            return false;
        }
        // (Garbage Day drives the truck)
        if c.truck && c.driver == NPC_DRIVER {
            return false;
        }
        // (the AI brakes in `drive`; nobody's feet are on the pedals of a free car)
        if c.lights != 0 {
            c.lights = 0;
        }
        if c.driver == NPC_DRIVER && c.ai.is_some() {
            if c.y > 0.01 || c.vy != 0.0 {
                self.free_body(k, dt);
            } else {
                self.drive(k, pos, dt);
            }
            return true;
        }
        self.free_body(k, dt);
        false
    }

    pub fn has_riders(&self, id: i32) -> bool {
        self.players.values().any(|p| (p.motion.mode == mode::ROOF || p.motion.mode == mode::DRIVING) && p.motion.veh == id)
    }

    /// No player still in the game near (x, z) (spectators' parked bodies don't count).
    pub fn far_from_players(&self, x: f64, z: f64, d: f64) -> bool {
        !self.players.iter().any(|(sid, p)| p.motion.mode != mode::DEAD && self.is_playing(*sid) && (p.motion.x - x).powi(2) + (p.motion.z - z).powi(2) < d * d)
    }

    fn respawn_wreck(&mut self, k: usize) {
        let t = CAR_TYPES[self.cars[k].kind];
        let paint = t.paint[(self.rand() * t.paint.len() as f64) as usize % t.paint.len()];
        self.cars[k].paint = paint;
        let id = self.cars[k].id;
        let seed = (self.rand() * 1000.0).floor() as usize;
        self.place_on_lane(id, seed);
    }

    // ------------------------------------------------------------------ AI driving
    fn drive(&mut self, k: usize, pos: &[(f64, f64)], dt: f64) {
        let now = self.now;
        let town = self.town.clone();
        let Some(mut ai) = self.cars[k].ai.take() else { return };
        let (cx, cz) = (self.cars[k].x, self.cars[k].z);
        // how far along our way we are: the nearest point of the line we're on, a little behind to a little
        // ahead of where we were
        let mut line = self.piece(&ai);
        ai.s = nearest_on(&line, cx, cz, ai.s - 3.0, ai.s + 6.0);
        // (on the curve, but already nearer the lane it leads into: carry on along that)
        if ai.turning {
            let nl = &town.lanes[ai.next].line;
            let p = at(&line, ai.s);
            let dc = (p.x - cx).powi(2) + (p.z - cz).powi(2);
            let q = at(nl, nearest_on(nl, cx, cz, 0.0, 4.0));
            if (q.x - cx).powi(2) + (q.z - cz).powi(2) < dc - 0.01 {
                ai.s = line.len;
            }
        }
        if ai.s >= line.len - 0.3 {
            if !ai.turning {
                ai.turning = true;
                ai.s = 0.0;
            } else {
                ai.lane = ai.next;
                ai.turning = false;
                ai.s = 0.0;
                ai.next = self.choose_next(ai.lane);
            }
            line = self.piece(&ai);
            ai.s = nearest_on(&line, cx, cz, 0.0, 6.0);
        }
        // slower into a bend: how much the way turns over the next 14 m
        let a = self.ahead(&ai, 2.0);
        let b = self.ahead(&ai, 14.0);
        let bend = wrap_angle(b.dx.atan2(b.dz) - a.dx.atan2(a.dz)).abs();
        // pure pursuit toward a carrot 7 m ahead on our way (nearer through a turn, not to cut its corner)
        let c = self.ahead(&ai, if ai.turning || bend > 0.6 { 4.0 } else { 7.0 });
        let desired = (c.x - cx).atan2(c.z - cz);
        let err = wrap_angle(desired - self.cars[k].yaw);

        let kind = self.cars[k].kind;
        let mut target = if err.abs() > 0.35 { 6.0 } else if bend > 0.6 { 7.0 } else if kind == 2 { 13.0 } else { 11.0 };

        // look ahead for anything in our way
        if now > ai.ignore_until {
            match self.blocked(k, pos) {
                Some(by_player) => {
                    target = 0.0;
                    ai.blocked_for += dt;
                    if by_player && now > ai.honk_at {
                        let (x, z, id) = (self.cars[k].x, self.cars[k].z, self.cars[k].id);
                        self.broadcast_near(&ServerMsg::Honk { id }, x, z, NEAR_EVENTS, None);
                        ai.honk_at = now + 2500.0 + self.rand() * 2000.0;
                    }
                    if ai.blocked_for > 2.5 {
                        ai.ignore_until = now + 1500.0;
                        ai.blocked_for = 0.0;
                    }
                }
                None => ai.blocked_for = 0.0,
            }
        }

        let acc = if target > ai.speed { 5.0 } else { 14.0 };
        let car = &mut self.cars[k];
        if target < ai.speed - 0.5 {
            car.lights = car_light::BRAKE;
        }
        ai.speed += (target - ai.speed).clamp(-acc * dt, acc * dt);
        let max_turn = 1.9 * dt * (ai.speed / 3.0).min(1.0);
        car.yaw += err.clamp(-max_turn, max_turn);
        car.vx = car.yaw.sin() * ai.speed;
        car.vz = car.yaw.cos() * ai.speed;
        car.x += car.vx * dt;
        car.z += car.vz * dt;
        car.steer = (err * 2.0).clamp(-1.0, 1.0);
        let mut pose = CoastPose { x: car.x, y: car.y, z: car.z, vx: car.vx, vz: car.vz, yaw: car.yaw };
        {
            let mut poles = PoleView { town: &town, down: &mut self.poles.down };
            collide_car_static(&town, &mut pose, car.kind, None, Some(&mut poles));
        }
        car.x = pose.x;
        car.z = pose.z;
        car.vx = pose.vx;
        car.vz = pose.vz;
        car.yaw = pose.yaw;
        self.garbage_push_out(k);

        // hardly moved in 4 s (wedged somewhere, not just waiting behind someone): after 8 s of that, with
        // nobody around to see, it's put somewhere else
        if now - ai.check_at > 4000.0 {
            let (x, z, id) = (self.cars[k].x, self.cars[k].z, self.cars[k].id);
            let moved = (x - ai.check_x).hypot(z - ai.check_z);
            ai.stuck_for = if moved < 2.0 && ai.blocked_for == 0.0 { ai.stuck_for + (now - ai.check_at) / 1000.0 } else { 0.0 };
            ai.check_x = x;
            ai.check_z = z;
            ai.check_at = now;
            if ai.stuck_for >= 8.0 && self.far_from_players(x, z, 60.0) {
                let seed = (self.rand() * 1000.0).floor() as usize;
                self.cars[k].ai = Some(ai);
                self.place_on_lane(id, seed);
                return;
            }
        }
        self.cars[k].ai = Some(ai);
    }

    /// What's in front of car `k`: `Some(true)` a player, `Some(false)` something else, `None` a clear road.
    fn blocked(&self, k: usize, pos: &[(f64, f64)]) -> Option<bool> {
        let car = &self.cars[k];
        let (fx, fz) = (car.yaw.sin(), car.yaw.cos());
        let t = CAR_TYPES[car.kind];
        let (cx, cz) = (car.x, car.z);
        let (near, far) = (t.half_l - 0.5, t.half_l + 7.0);
        let test = |x: f64, z: f64| {
            let (dx, dz) = (x - cx, z - cz);
            let a = dx * fx + dz * fz;
            let l = dx * -fz + dz * fx;
            a > near && a < far && l.abs() < 1.7
        };
        for p in self.players.values() {
            if !test(p.motion.x, p.motion.z) {
                continue;
            }
            let m = p.motion.mode;
            if m == mode::DEAD || m == mode::GULL || m == mode::SEWER || p.motion.y > 2.5 {
                continue;
            }
            if m == mode::DRIVING && p.motion.veh == car.id {
                continue;
            }
            return Some(true);
        }
        // the golden dumpster, down by the kerb
        if self.garbage_in_the_way(car.x, car.z, car.yaw, t.half_l) {
            return Some(false);
        }
        if pos.iter().enumerate().any(|(i, &(x, z))| i != k && test(x, z)) {
            return Some(false);
        }
        if self.npcs.iter().any(|n| n.state <= npc_state::FLEE && test(n.x, n.z)) {
            return Some(false);
        }
        None
    }

    // ------------------------------------------------------------------ free bodies
    /// A car nobody drives: it coasts, slides, flies and lands (shared with the client).
    pub fn free_body(&mut self, k: usize, dt: f64) {
        let town = self.town.clone();
        let car = &mut self.cars[k];
        let mut pose = CoastPose { x: car.x, y: car.y, z: car.z, vx: car.vx, vz: car.vz, yaw: car.yaw };
        let mut spin = CoastSpin { vy: car.vy, yaw_rate: car.yaw_rate };
        {
            let mut poles = PoleView { town: &town, down: &mut self.poles.down };
            coast_car(&town, &mut pose, car.kind, &mut spin, dt, Some(&mut poles));
        }
        car.x = pose.x;
        car.y = pose.y;
        car.z = pose.z;
        car.vx = pose.vx;
        car.vz = pose.vz;
        car.yaw = pose.yaw;
        car.vy = spin.vy;
        car.yaw_rate = spin.yaw_rate;
        self.garbage_push_out(k);
    }
}
