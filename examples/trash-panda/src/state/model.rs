//! The simulation's own state: plain structs the systems mutate (`f64`, like the shared step).
//! `TownRoom::publish` projects them onto the synced `state` types once per tick.

use std::collections::VecDeque;

use crate::sim::step::{GrenadeLike, InputLike, PlayerMotion};

use crate::state::ids::NOBODY;

/// One buffered input frame.
#[derive(Debug, Clone, Copy)]
pub struct Queued {
    pub cmd: InputLike,
    /// Shot leaves from the crosshair's line over the raccoon's back, not the gun.
    pub eye: bool,
    /// The client's command number (its `seq`).
    pub number: u32,
    /// Room ms (integer) the frame was stamped with: the instant trains are evaluated at.
    pub stamp: f64,
}

/// A raccoon: the shared step's 27 fields plus what only the server owns.
#[derive(Debug, Clone)]
pub struct Player {
    pub motion: PlayerMotion,
    pub hp: i32,
    pub life: u16,
    pub aim: f64,
    pub name: String,
    pub look: u32,
    /// Whose surroundings this client is sent.
    pub aoi: i32,
    pub inputs: VecDeque<Queued>,
    pub last_number: u32,
    /// The last input's reckon stamp (see `train::smooth_stamp`).
    pub last_stamp: Option<f64>,
    /// Room ms this raccoon respawns at (outside a round).
    pub respawn_at: Option<f64>,
    pub taunt_at: f64,
    /// `car_light` bits of the last input of a driver (their car shows them).
    pub lights: i32,
}

impl Player {
    pub fn new(name: String, look: u32) -> Self {
        Player {
            motion: PlayerMotion { veh: -1, ..Default::default() },
            hp: crate::sim::consts::PLAYER_MAX_HP as i32,
            life: 0,
            aim: 0.0,
            name,
            look,
            aoi: NOBODY,
            inputs: VecDeque::new(),
            last_number: 0,
            last_stamp: None,
            respawn_at: None,
            taunt_at: 0.0,
            lights: 0,
        }
    }
}

/// Who's in the room and how they're doing.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub name: String,
    pub look: u32,
    pub connected: bool,
    /// `consts::player_status`.
    pub status: i32,
    pub place: i32,
    pub wins: i32,
    pub killed_by: i32,
    pub round_kills: i32,
    pub kills: i32,
    pub deaths: i32,
    pub score: i64,
}

/// A traffic AI car's driving state.
#[derive(Debug, Clone, Default)]
pub struct Ai {
    /// The lane we're on (index into `town.lanes`), and how far along it (m).
    pub lane: usize,
    pub s: f64,
    /// The lane we'll turn into at its end, and whether we're on the curve into it yet.
    pub next: usize,
    pub turning: bool,
    pub speed: f64,
    pub blocked_for: f64,
    pub ignore_until: f64,
    pub honk_at: f64,
    pub check_x: f64,
    pub check_z: f64,
    pub check_at: f64,
    pub stuck_for: f64,
}

#[derive(Debug, Clone)]
pub struct CarRt {
    pub id: i32,
    pub kind: usize,
    pub paint: u32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
    pub yaw: f64,
    pub steer: f64,
    pub lights: i32,
    /// Player id, `NOBODY` or `NPC_DRIVER`.
    pub driver: i32,
    pub hp: f64,
    /// 0 ok, 1 burning, 2 wreck.
    pub state: i32,
    pub siren: bool,
    // ---- the free body
    pub vy: f64,
    pub yaw_rate: f64,
    pub ai: Option<Ai>,
    pub idle_since: f64,
    pub burn_until: f64,
    pub wreck_until: f64,
    pub last_hit_by: i32,
    pub siren_until: f64,
    /// The garbage truck: Garbage Day drives it, never the traffic AI.
    pub truck: bool,
    /// ...and while it waits off the map between days nothing moves it at all.
    pub home: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Brain {
    pub from: usize,
    pub to: usize,
    pub until: f64,
    pub danger_x: f64,
    pub danger_z: f64,
    /// Since when (room ms) caught in the fumes; 0 when not.
    pub gassed: f64,
    /// Room ms a run-over's flight is already stepped to (0: none).
    pub flown_to: f64,
}

#[derive(Debug, Clone, Default)]
pub struct NpcRt {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    pub yaw: f64,
    /// `consts::npc_state`.
    pub state: i32,
    pub look: u32,
    pub brain: Brain,
}

#[derive(Debug, Clone)]
pub struct GrenadeRt {
    pub key: u32,
    pub g: GrenadeLike,
    pub owner: i32,
    pub seq: u32,
    pub born_ms: f64,
}

#[derive(Debug, Clone, Default)]
pub struct PickupRt {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub kind: i32,
    pub active: bool,
    pub loose: bool,
    pub carrier: i32,
    pub ox: f64,
    pub oy: f64,
    pub oz: f64,
    pub at: f64,
}

/// A loose pickup's key starts here (the cans use their index into `city.pickups`).
pub const LOOSE_KEY0: u32 = 1000;

/// Radians to the byte a fallen post / lid is sent as (256ths of a turn).
pub fn lid_byte(yaw: f64) -> u8 {
    (((yaw / (std::f64::consts::PI * 2.0)) * 256.0).round() as i64 & 255) as u8
}
