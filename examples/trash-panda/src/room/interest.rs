//! Interest management (port of `Interest.ts`): each client only receives the players, cars, pedestrians and
//! grenades near what it's looking at: its own player, or whoever it spectates. Entities enter a client's
//! `StateView` within `AOI_IN` metres and leave beyond `AOI_OUT`; positional events (shots, crashes, honks…)
//! are sent only to clients looking from nearby.
//!
//! A raccoon hiding in a trash can isn't sent to anyone (but whoever spectates them) once those around have
//! seen the dive (`bin_secret`): hiding is the server keeping a secret, not the clients agreeing not to draw
//! someone. They come back the moment they're out. The same goes for a raccoon down the sewer. A gull is sent
//! its own surroundings, like a raccoon still in the round: it's somewhere in the town, not watching someone.

use crate::room::host::Host;
use std::collections::BTreeMap;

use engine_sdk::Client;
use crate::sim::consts::*;

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::room::msg::ServerMsg;

#[derive(Debug, Clone, Default)]
pub struct InterestRt {
    /// Spectator → who they asked to watch.
    pub targets: BTreeMap<i32, i32>,
    /// Where each client is looking from, as of the last pass.
    pub centres: BTreeMap<i32, (f64, f64)>,
    pub tick: u32,
}

const IN2: f64 = AOI_IN * AOI_IN;
const OUT2: f64 = AOI_OUT * AOI_OUT;

impl TownRoom {
    /// Is `sid` kept a secret (hiding in a trash can, or down the sewer, long enough)?
    pub fn is_secret(&self, sid: i32) -> bool {
        self.bin_secret(sid) || self.sewer_secret(sid)
    }

    /// A spectator picked someone to watch: their view moves there right away.
    pub fn spectate(&mut self, sid: i32, target: i32) {
        if !self.players.contains_key(&target) {
            return;
        }
        self.interest.targets.insert(sid, target);
        self.interest_update(sid);
    }

    /// Whose surroundings client `sid` is sent.
    pub fn watching(&self, sid: i32) -> i32 {
        let r = &self.round;
        if r.phase == round_phase::VICTORY && r.winner != NOBODY && self.players.contains_key(&r.winner) {
            return r.winner;
        }
        // a gull (or one about to hatch where it fell) is somewhere in town itself
        if self.players.get(&sid).is_some_and(|p| p.motion.mode == mode::GULL) || self.gulls_hatching(sid) {
            return sid;
        }
        if self.roster.get(&sid).is_some_and(|i| i.status != player_status::PLAYING) {
            if let Some(&t) = self.interest.targets.get(&sid) {
                if self.is_playing(t) && self.players.contains_key(&t) {
                    return t;
                }
            }
            // nobody picked (yet): anyone still in
            if let Some((&q, _)) = self.roster.iter().find(|(q, i)| i.status == player_status::PLAYING && self.players.contains_key(q)) {
                return q;
            }
        }
        sid
    }

    pub fn interest_join(&mut self, sid: i32) {
        let c = Client::new(sid);
        // each client sees its own player, with the fields only its owner gets
        self.view.show(c, sid);
        self.view.allow_tag(c, sid, OWNER);
        self.interest_update(sid);
    }

    pub fn interest_leave(&mut self, sid: i32) {
        self.interest.targets.remove(&sid);
        self.interest.centres.remove(&sid);
        self.interest.targets.retain(|_, t| *t != sid);
    }

    pub fn interest_step(&mut self) {
        self.interest.tick = self.interest.tick.wrapping_add(1);
        if self.interest.tick % AOI_EVERY != 0 {
            return;
        }
        let ids: Vec<i32> = self.players.keys().copied().filter(|sid| self.roster.get(sid).is_some_and(|i| i.connected)).collect();
        for sid in ids {
            self.interest_update(sid);
        }
    }

    /// Bring one client's view up to date: what's within `AOI_IN` of what it watches comes in, what's beyond
    /// `AOI_OUT` goes out, and whoever is keeping a secret is never in (but for those watching them).
    pub fn interest_update(&mut self, sid: i32) {
        if !self.players.contains_key(&sid) {
            return;
        }
        let client = Client::new(sid);
        let watched = self.watching(sid);
        // (so the client can draw where its view is: the minimap's rings)
        if let Some(own) = self.players.get_mut(&sid) {
            own.aoi = watched;
        }
        if !self.players.contains_key(&watched) {
            return;
        }
        let (cx, cz) = self.live_pos(watched);
        self.interest.centres.insert(sid, (cx, cz));
        let consider = |view: &engine_sdk::StateView, eid: i32, x: f64, z: f64| {
            let d2 = (x - cx).powi(2) + (z - cz).powi(2);
            d2 <= IN2 || (d2 <= OUT2 && view.is_visible(client, eid))
        };

        let mut ids: Vec<i32> = Vec::with_capacity(64);
        ids.push(sid);
        for qsid in self.players.keys().copied() {
            if qsid == sid {
                continue;
            }
            if qsid != watched && self.is_secret(qsid) {
                continue;
            }
            let (x, z) = self.live_pos(qsid);
            if consider(&self.view, qsid, x, z) {
                ids.push(qsid);
            }
        }
        for c in &self.cars {
            if consider(&self.view, car_eid(c.id), c.x, c.z) {
                ids.push(car_eid(c.id));
            }
        }
        for (i, n) in self.npcs.iter().enumerate() {
            if consider(&self.view, npc_eid(i as i32), n.x, n.z) {
                ids.push(npc_eid(i as i32));
            }
        }
        for g in &self.grenades {
            let eid = grenade_eid(g.key as i32);
            if consider(&self.view, eid, g.g.x, g.g.z) {
                ids.push(eid);
            }
        }
        self.view.set_visible(client, &ids);
        self.view.allow_tag(client, sid, OWNER);
    }

    /// Where client `sid` was last looking from (its view's centre), if it has been placed yet.
    pub fn centre_of(&self, sid: i32) -> Option<(f64, f64)> {
        self.interest.centres.get(&sid).copied()
    }

    /// A new entity at (x, z) (a grenade): into every view near it now, not at the next pass.
    pub fn add_near(&mut self, eid: i32, x: f64, z: f64) {
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            if let Some(&(cx, cz)) = self.interest.centres.get(&sid) {
                if (x - cx).powi(2) + (z - cz).powi(2) > IN2 {
                    continue;
                }
            }
            self.view.show(Client::new(sid), eid);
        }
    }

    /// Out of a trash can (or up out of the sewer): back into every view near them now, not at the next pass.
    pub fn reveal(&mut self, pid: i32) {
        let Some(p) = self.players.get(&pid) else { return };
        let (px, pz) = (p.motion.x, p.motion.z);
        let ids: Vec<i32> = self.players.keys().copied().collect();
        for sid in ids {
            if let Some(&(cx, cz)) = self.interest.centres.get(&sid) {
                if (px - cx).powi(2) + (pz - cz).powi(2) > IN2 {
                    continue;
                }
            }
            if !self.view.is_visible(Client::new(sid), pid) {
                self.view.show(Client::new(sid), pid);
            }
        }
    }

    /// Send a positional event only to clients looking from within `radius` of (x, z).
    pub fn broadcast_near(&self, msg: &ServerMsg, x: f64, z: f64, radius: f64, except: Option<i32>) {
        let r2 = radius * radius;
        for (&sid, _) in &self.players {
            if Some(sid) == except || !self.roster.get(&sid).is_some_and(|i| i.connected) {
                continue;
            }
            // no centre yet (just joined): send rather than drop
            if let Some(&(cx, cz)) = self.interest.centres.get(&sid) {
                if (x - cx).powi(2) + (z - cz).powi(2) > r2 {
                    continue;
                }
            }
            self.host.send(sid, msg);
        }
    }
}
