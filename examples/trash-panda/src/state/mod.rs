//! What is synced to clients. The simulation lives in plain runtime structs (`model`); each tick
//! the room projects them onto these (`TownRoom::publish`), and the trackers diff and send.
//!
//! `players`, `cars`, `npcs` and `grenades` are whole-entity secret (`view_entity`): a client is
//! only sent the ones its `StateView` shows it (the 64 m / 80 m interest radius, minus whoever
//! hides in a trash can or down the sewer). The rest goes to everyone.

use engine_sdk::StateSync;

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
pub struct PlayerSt {
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    #[sync(unreliable)]
    pub z: f32,
    #[sync(unreliable)]
    pub vx: f32,
    #[sync(unreliable)]
    pub vy: f32,
    #[sync(unreliable)]
    pub vz: f32,
    /// Facing, world yaw (never wrapped, so it lerps).
    #[sync(unreliable)]
    pub yaw: f32,
    pub mode: u8,
    /// Car id (driving / roof), train slot, trash can or -1.
    pub veh: i16,
    #[sync(unreliable)]
    pub lx: f32,
    #[sync(unreliable)]
    pub ly: f32,
    #[sync(unreliable)]
    pub lz: f32,
    #[sync(unreliable)]
    pub lyaw: f32,
    #[sync(unreliable)]
    pub steer: f32,
    #[sync(unreliable)]
    pub yaw_rate: f32,
    pub grounded: bool,
    pub weapon: u8,
    pub ammo1: u16,
    pub ammo2: u16,
    pub ammo3: u16,
    pub ammo4: u16,
    pub cd: u8,
    pub timer: u16,
    pub zoomies: u16,
    pub charge: u8,
    /// Only its owner needs these.
    #[sync(view = 1)]
    pub coyote: u8,
    #[sync(view = 1)]
    pub stench: u16,
    pub aim: f32,
    pub name: String,
    pub look: u32,
    pub hp: u8,
    /// Bumped by every server-side teleport: the client resets its prediction.
    pub life: u16,
    /// Whose surroundings this client is sent (own id, or whoever it spectates).
    #[sync(view = 1)]
    pub aoi: i32,
}

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
pub struct CarSt {
    pub id: u16,
    pub kind: u8,
    pub paint: u32,
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    #[sync(unreliable)]
    pub z: f32,
    #[sync(unreliable)]
    pub vx: f32,
    #[sync(unreliable)]
    pub vz: f32,
    #[sync(unreliable)]
    pub yaw: f32,
    #[sync(unreliable)]
    pub steer: f32,
    pub lights: u8,
    /// Player id, -1 empty, -2 traffic AI.
    pub driver: i32,
    pub hp: u8,
    /// 0 ok, 1 burning, 2 wreck.
    pub state: u8,
    pub siren: bool,
}

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
pub struct NpcSt {
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    #[sync(unreliable)]
    pub z: f32,
    #[sync(unreliable)]
    pub vx: f32,
    #[sync(unreliable)]
    pub vy: f32,
    #[sync(unreliable)]
    pub vz: f32,
    #[sync(unreliable)]
    pub yaw: f32,
    pub state: u8,
    pub look: u32,
}

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
pub struct GrenadeSt {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub vx: f32,
    pub vy: f32,
    pub vz: f32,
    pub owner: i32,
    pub seq: u32,
    pub born_ms: f64,
}

/// Loot: in its can (`loose` false) or lying about / carried by a gull.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct PickupSt {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub kind: u8,
    pub active: bool,
    pub loose: bool,
    pub carrier: i32,
    pub ox: f32,
    pub oy: f32,
    pub oz: f32,
    pub at: f64,
}

/// A trash can: only its lid. Who hides in it is never sent.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct BinSt {
    pub lid_off: bool,
    pub lid_yaw: f32,
}

/// A lamp post that was knocked over (standing ones aren't sent): which way it fell, 256ths of a turn.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct PoleSt {
    pub fall: u8,
}

/// A manhole whose lid is off: which way the lid fell, 256ths of a turn.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct HoleSt {
    pub lid: u8,
}

/// Who's in the room and how they're doing (always sent to everyone).
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct RosterSt {
    pub name: String,
    pub look: u32,
    pub connected: bool,
    pub status: u8,
    pub place: u8,
    pub wins: u16,
    pub killed_by: i32,
    pub round_kills: u8,
    pub kills: u16,
    pub deaths: u16,
    pub score: u32,
}

/// The round, and the fumes: the circle closing from (x0, z0, r0) to (x1, z1, r1) between
/// `shrink_at` and `done_at` (room ms). Only the current and the next circle are ever sent.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct RoundSt {
    pub phase: u8,
    pub number: u16,
    pub go_at: f64,
    pub ends_at: f64,
    pub stop_at: f64,
    pub pace: f32,
    pub entrants: u8,
    pub alive: u8,
    pub winner: i32,
    pub winner_name: String,
    pub zx0: f32,
    pub zz0: f32,
    pub zr0: f32,
    pub zx1: f32,
    pub zz1: f32,
    pub zr1: f32,
    pub shrink_at: f64,
    pub done_at: f64,
    pub zstage: u8,
}

/// Garbage Day: the truck (its car id), the dumpster's spot, the phase since room ms `at`.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct GarbageSt {
    pub phase: u8,
    pub x: f32,
    pub z: f32,
    pub yaw: f32,
    pub at: f64,
    pub truck: u16,
}
