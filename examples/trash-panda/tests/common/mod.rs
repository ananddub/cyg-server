//! A native rig around `TownRoom` with a recording `MockHost`.
#![allow(dead_code)]

use engine_sdk::{Client, Vec3};
use trash_panda::room::host::MockHost;
use trash_panda::state::ids::*;
use trash_panda::room::msg::ServerMsg;
use trash_panda::room::TownRoom;
use trash_panda::sim::consts::*;
use trash_panda::sim::step::InputLike;

pub const DT: f64 = 1.0 / TICK_RATE;
pub const TICK_MS: f64 = 1000.0 / TICK_RATE;

pub struct Rig {
    pub room: TownRoom,
    pub host: MockHost,
}

impl Rig {
    /// One raw wire frame, decoded by `CygInput` and stepped exactly as the `#[cyg::room]` macro does.
    pub fn frame(&mut self, sid: i32, number: u32, payload: &[u8]) {
        if let Some(cmd) = <trash_panda::sim::predict::Cmd as engine_sdk::CygInput>::decode_input(payload) {
            self.room.step_input(Client::new(sid), number, &cmd);
        }
    }

    pub fn new() -> Rig {
        let host = MockHost::new();
        let room = TownRoom::new(host.clone());
        Rig { room, host }
    }

    /// A room that stays in warmup (no rounds): the free-for-all.
    pub fn warmup() -> Rig {
        let mut r = Rig::new();
        r.room.round.opts.enabled = false;
        r
    }

    pub fn join(&mut self, id: i32) -> bool {
        self.room.join(id, &format!("p{id}"), Some(0))
    }

    /// Run `n` fixed steps, the clock advancing by one tick each.
    pub fn tick(&mut self, n: usize) {
        for _ in 0..n {
            self.host.advance(TICK_MS);
            self.room.step(DT);
        }
    }

    /// Move the room clock on without stepping (the room's own `now` follows).
    pub fn advance(&mut self, ms: f64) {
        self.host.advance(ms);
        self.room.now = self.host.0.borrow().clock_ms;
    }

    /// Tick until `f` holds (at most `max` steps); true if it did.
    pub fn tick_until(&mut self, max: usize, f: impl Fn(&TownRoom) -> bool) -> bool {
        for _ in 0..max {
            if f(&self.room) {
                return true;
            }
            self.tick(1);
        }
        f(&self.room)
    }

    /// Put player `id` at (x, z) on foot, standing still (a test hook, not a game move).
    pub fn place(&mut self, id: i32, x: f64, z: f64) {
        let p = self.room.players.get_mut(&id).unwrap();
        p.motion.x = x;
        p.motion.z = z;
        p.motion.y = 0.0;
        p.motion.vx = 0.0;
        p.motion.vy = 0.0;
        p.motion.vz = 0.0;
        p.motion.mode = mode::FOOT;
        p.motion.grounded = true;
        p.motion.veh = -1;
    }

    /// After a test teleported things about: who sees what, what is synced, and what the lag compensation remembers.
    pub fn refresh(&mut self) {
        let ids: Vec<i32> = self.room.players.keys().copied().collect();
        for id in ids {
            self.room.interest_update(id);
        }
        self.room.publish();
        self.room.record_rewind();
        self.host.clear();
    }

    pub fn motion(&self, id: i32) -> trash_panda::sim::step::PlayerMotion {
        self.room.players[&id].motion
    }

    pub fn msgs(&self) -> Vec<ServerMsg> {
        self.host.0.borrow().sent.iter().map(|(_, m)| m.clone()).collect()
    }

    pub fn count(&self, f: impl Fn(&ServerMsg) -> bool) -> usize {
        self.host.count(f)
    }

    pub fn visible(&self, viewer: i32, eid: i32) -> bool {
        self.room.view.is_visible(Client::new(viewer), eid)
    }

    /// Everything of the room that client `pid` would be sent as a snapshot, as bytes.
    pub fn snapshot_bytes(&self, pid: i32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(self.room.players_st.snapshot_for_client(&self.room.view, pid));
        out.extend(self.room.cars_st.snapshot_for_client(&self.room.view, pid));
        out.extend(self.room.npcs_st.snapshot_for_client(&self.room.view, pid));
        out.extend(self.room.grenades_st.snapshot_for_client(&self.room.view, pid));
        out
    }
}

pub fn input() -> InputLike {
    InputLike::default()
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

pub fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

pub fn round_event(m: &ServerMsg) -> Option<u8> {
    match m {
        ServerMsg::Round { event, .. } => Some(*event),
        _ => None,
    }
}

pub fn pid_range_ok(eid: i32) -> bool {
    kind_of(eid).is_some()
}
