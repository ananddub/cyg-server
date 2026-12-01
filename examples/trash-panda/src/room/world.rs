//! The server's answer to "what did this player see?" (port of `ServerWorld.ts`): every car pose (where it was and which way it faced) the shared
//! step reads comes from the lag-compensation rewind of the acting client, so the server reaches the same
//! verdict (landing on a roof, bumping a car, stealing it) the client predicted from its own interpolated view.

use crate::room::host::Host;
use std::cell::Cell;

use smallvec::SmallVec;
use crate::sim::consts::*;
use crate::sim::step::{in_pickup_reach, in_snatch_reach, SeenCar, SeenManhole, SeenNpc, SeenPickup, WorldView};
use crate::sim::train::CarPose;

use crate::room::game::TownRoom;
use crate::state::ids::*;

/// How far a car can have moved between what a client saw and now (broad-phase margin).
const REWIND_SLACK: f64 = 30.0 * (MAX_REWIND_MS / 1000.0);
/// How far a townsperson can have run between what a client saw and now (broad-phase margin).
const NPC_SLACK: f64 = NPC_RUN_SPEED * (MAX_REWIND_MS / 1000.0);

pub struct ServerWorld<'a> {
    room: &'a TownRoom,
    sid: i32,
    /// The trash can the acting player just tried to dive into while someone else hides in it (-1: none).
    taken: Cell<i32>,
}

impl<'a> ServerWorld<'a> {
    pub fn new(room: &'a TownRoom, sid: i32) -> Self {
        ServerWorld { room, sid, taken: Cell::new(-1) }
    }

    pub fn taken(&self) -> i32 {
        self.taken.get()
    }

    fn seen_car(&self, id: i32) -> Option<SeenCar> {
        let car = self.room.car(id)?;
        let t = CAR_TYPES[car.kind];
        // our own car is wherever we are: no rewind for it
        // (and turned the way it was: a car cornering is a different box a round trip ago)
        let (x, z, yaw) = if car.driver == self.sid {
            (car.x, car.z, car.yaw)
        } else {
            match self.room.host.rewind_at(car_eid(id), self.sid) {
                Some(v) => (f64::from(v.x), f64::from(v.z), self.room.host.rewind_yaw_at(car_eid(id), self.sid).map_or(car.yaw, f64::from)),
                None => (car.x, car.z, car.yaw),
            }
        };
        Some(SeenCar {
            pose: CarPose { x, z, yaw, vx: car.vx, vz: car.vz, half_l: t.half_l, half_w: t.half_w, roof: t.roof },
            id,
            kind: car.kind,
            driven: car.driver != NOBODY,
            wreck: car.state == 2,
        })
    }

    fn full(&self) -> bool {
        self.room.players.get(&self.sid).is_none_or(|p| p.hp >= PLAYER_MAX_HP as i32)
    }
}

impl WorldView for ServerWorld<'_> {
    fn cars(&self, x: f64, z: f64, r: f64, f: &mut impl FnMut(&SeenCar)) {
        let r2 = (r + 3.0) * (r + 3.0);
        let broad = (r + 3.0 + REWIND_SLACK).powi(2);
        for car in &self.room.cars {
            if (car.x - x).powi(2) + (car.z - z).powi(2) > broad {
                continue;
            }
            if let Some(c) = self.seen_car(car.id) {
                if (c.pose.x - x).powi(2) + (c.pose.z - z).powi(2) <= r2 {
                    f(&c);
                }
            }
        }
        // the golden dumpster, once it's down: solid, and you can stand on it (it never moves: no rewind)
        if let Some(crate_) = self.room.garbage_crate() {
            if (crate_.pose.x - x).powi(2) + (crate_.pose.z - z).powi(2) <= r2 {
                f(&crate_);
            }
        }
    }

    /// A car to stand on: wrecks are only scenery.
    fn car(&self, id: i32) -> Option<SeenCar> {
        self.seen_car(id).filter(|c| !c.wreck)
    }

    fn car_kind(&self, id: i32) -> usize {
        self.room.car(id).map_or(0, |c| c.kind)
    }

    /// A full loot can within reach (a snack only if the acting player isn't at full health).
    fn pickup(&self, x: f64, y: f64, z: f64) -> Option<SeenPickup> {
        for (&key, pk) in &self.room.pickups {
            if (x - pk.x).powi(2) + (z - pk.z).powi(2) > 1.5 * 1.5 {
                continue;
            }
            if !pk.active || (pk.kind == PICKUP_FOOD && self.full()) {
                continue;
            }
            if in_pickup_reach(x, y, z, pk.x, pk.y, pk.z) {
                return Some(SeenPickup { id: key, kind: pk.kind });
            }
        }
        None
    }

    /// The trash can within reach, if its lid is on and it's empty (an occupied one is noted in `taken`).
    fn bin(&self, x: f64, y: f64, z: f64) -> i32 {
        let i = self.room.town.nearest_bin(x, y, z, BIN_REACH);
        if i < 0 || self.room.bin_lid_off(i) {
            return -1;
        }
        let who = self.room.bin_occupant(i);
        if who != NOBODY && who != self.sid {
            self.taken.set(i);
            return -1;
        }
        i
    }

    /// Standing lamp posts: as they are now (a post someone just knocked over is down for everyone after them).
    fn poles(&self, x: f64, z: f64, r: f64, out: &mut SmallVec<[u32; 8]>) {
        let mut near: Vec<u32> = Vec::new();
        self.room.town.poles_near(x, z, r, &mut near);
        out.extend(near.into_iter().filter(|i| !self.room.pole_down(*i)));
    }

    /// Townsfolk a car can hit (on their feet or lying KO now), where the acting player saw them (rewound).
    fn npcs(&self, x: f64, z: f64, r: f64, _time: f64, out: &mut SmallVec<[SeenNpc; 8]>) {
        let broad = (r + NPC_SLACK).powi(2);
        for (i, npc) in self.room.npcs.iter().enumerate() {
            if npc.state > npc_state::FLEE && npc.state != npc_state::KO {
                continue;
            }
            if (npc.x - x).powi(2) + (npc.z - z).powi(2) > broad {
                continue;
            }
            let (px, py, pz) = match self.room.host.rewind_at(npc_eid(i as i32), self.sid) {
                Some(v) => (f64::from(v.x), f64::from(v.y), f64::from(v.z)),
                None => (npc.x, npc.y, npc.z),
            };
            if (px - x).powi(2) + (pz - z).powi(2) <= r * r {
                out.push(SeenNpc { key: i as u32, x: px, y: py, z: pz });
            }
        }
    }

    /// The manhole nearest (x, z) within `r`, and whether its lid is off (as it is now: lids are the server's).
    /// None while the sewer's flooded.
    fn manhole(&self, x: f64, z: f64, r: f64) -> Option<SeenManhole> {
        if self.room.is_flooded() {
            return None;
        }
        let i = self.room.town.nearest_manhole(x, z, r);
        if i < 0 {
            return None;
        }
        Some(SeenManhole { i: i as usize, open: self.room.sewer_is_open(i as usize) })
    }

    /// Loot under a gull's feet: in a can or loose on the street, and in nobody else's feet.
    fn snatch(&self, x: f64, y: f64, z: f64) -> Option<SeenPickup> {
        let mut best = None;
        let mut best_d = f64::INFINITY;
        for (&key, pk) in &self.room.pickups {
            if (x - pk.x).powi(2) + (z - pk.z).powi(2) > GULL_SNATCH_R * GULL_SNATCH_R {
                continue;
            }
            if !pk.active || pk.carrier != NOBODY || !in_snatch_reach(x, y, z, pk.x, pk.y, pk.z, GULL_SNATCH_R) {
                continue;
            }
            let d = (pk.x - x).powi(2) + (pk.z - z).powi(2);
            if d < best_d {
                best_d = d;
                best = Some(SeenPickup { id: key, kind: pk.kind });
            }
        }
        best
    }
}
