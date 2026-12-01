//! Loose loot (port of `Loot.ts`): loot that isn't sitting in its loot can. A gull snatches it out of a can
//! (the can is empty until it refills, as when a raccoon loots it) and carries it about in its feet, then lets
//! go of it somewhere; the golden dumpster bursts open with a fountain of it. Either way it flies in from
//! (ox, oy, oz) and lands at (x, y, z) at `at`, where anyone can grab it once (it never comes back), until it's
//! been lying there too long or the fumes get to it.
//!
//! Keyed from `LOOSE_KEY0` in the same `pickups` map as the cans (so the shared step grabs it the same way).

use std::collections::{BTreeMap, BTreeSet};

use crate::sim::consts::LOOSE_TTL_MS;
use crate::sim::step::{drop_landing, GrenadeLike};

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::state::model::{PickupRt, LOOSE_KEY0};

#[derive(Debug, Clone, Default)]
pub struct LootRt {
    pub seq: u32,
    /// When each loose one goes for good (room ms): taken (a moment after, so clients see it confirmed), or left lying.
    pub gone_at: BTreeMap<u32, f64>,
    /// Taken already (it waits out its moment inactive, never to come back).
    pub taken: BTreeSet<u32>,
}

impl TownRoom {
    /// A new loose `kind`, flying from `from` to `to`, landing at room ms `at`; or carried by gull `carrier`.
    pub fn loot_add(&mut self, kind: i32, from: (f64, f64, f64), to: (f64, f64, f64), at: f64, carrier: i32) -> u32 {
        self.loot.seq += 1;
        let key = LOOSE_KEY0 + self.loot.seq;
        self.pickups.insert(key, PickupRt { x: to.0, y: to.1, z: to.2, kind, active: false, loose: true, carrier, ox: from.0, oy: from.1, oz: from.2, at });
        // (in a gull's feet it doesn't go stale: only lying about)
        self.loot.gone_at.insert(key, if carrier != NOBODY { f64::INFINITY } else { at + LOOSE_TTL_MS });
        key
    }

    /// Gull `sid` snatched pickup `key`: out of its can (which empties), or a loose one off the street.
    pub fn loot_snatch(&mut self, sid: i32, key: u32) {
        let Some(pk) = self.pickups.get_mut(&key) else { return };
        if !pk.active || pk.carrier != NOBODY {
            return;
        }
        if pk.loose {
            pk.active = false;
            pk.carrier = sid;
            // (it won't lie about: it's in someone's feet now)
            self.loot.gone_at.insert(key, f64::INFINITY);
            return;
        }
        let kind = pk.kind;
        let Some(p) = self.players.get(&sid) else { return };
        let at = (p.motion.x, p.motion.y, p.motion.z);
        self.empty_can(key);
        let now = self.now;
        self.loot_add(kind, at, at, now, sid);
    }

    /// What gull `sid` carries, if anything (its key).
    pub fn loot_carried(&self, sid: i32) -> Option<u32> {
        self.pickups.iter().find(|(_, pk)| pk.carrier == sid).map(|(k, _)| *k)
    }

    /// Gull `sid` let go of what it carries, at `launch`: it falls, and lands where `drop_landing` says.
    pub fn loot_drop(&mut self, sid: i32, launch: GrenadeLike) {
        let Some(key) = self.loot_carried(sid) else { return };
        let town = self.town.clone();
        let (to, t) = drop_landing(&town, &launch);
        let now = self.now;
        let Some(pk) = self.pickups.get_mut(&key) else { return };
        pk.carrier = NOBODY;
        pk.ox = launch.x;
        pk.oy = launch.y;
        pk.oz = launch.z;
        pk.x = to.x;
        pk.y = to.y;
        pk.z = to.z;
        pk.at = now + t * 1000.0;
        let at = pk.at;
        self.loot.gone_at.insert(key, at + LOOSE_TTL_MS);
    }

    /// Someone grabbed loose `key` (the shared step did): gone, once clients have seen it go.
    pub fn loot_take(&mut self, key: u32) {
        let now = self.now;
        let Some(pk) = self.pickups.get_mut(&key) else { return };
        pk.active = false;
        self.loot.taken.insert(key);
        self.loot.gone_at.insert(key, now + 1000.0);
    }

    /// Landed ones become grabbable; old, gassed and taken ones go.
    pub fn loot_step(&mut self) {
        let now = self.now;
        let mut gone: Vec<u32> = Vec::new();
        let keys: Vec<u32> = self.pickups.iter().filter(|(_, pk)| pk.loose).map(|(k, _)| *k).collect();
        for key in keys {
            let pk = &self.pickups[&key];
            if now >= self.loot.gone_at.get(&key).copied().unwrap_or(0.0) {
                gone.push(key);
                continue;
            }
            if pk.active || pk.carrier != NOBODY || self.loot.taken.contains(&key) || now < pk.at {
                continue;
            }
            // (landed in the fumes: gone)
            if !self.pickup_allowed(pk) {
                gone.push(key);
                continue;
            }
            self.pickups.get_mut(&key).unwrap().active = true;
        }
        for key in gone {
            self.loot_remove(key);
        }
    }

    fn loot_remove(&mut self, key: u32) {
        self.pickups.remove(&key);
        self.pickups_st.remove(pickup_eid(key as i32));
        self.loot.gone_at.remove(&key);
        self.loot.taken.remove(&key);
    }

    /// A new round: no loose loot about.
    pub fn loot_reset(&mut self) {
        let loose: Vec<u32> = self.pickups.iter().filter(|(_, pk)| pk.loose).map(|(k, _)| *k).collect();
        for key in loose {
            self.loot_remove(key);
        }
    }
}
