//! The room's wire messages: everything the server tells clients (`ServerMsg`) and the few things
//! clients tell it besides input frames (`ClientMsg`). Names mirror the original game's Colyseus
//! messages (`honk`, `taunt`, `spectate`, `gull`, `shot`, `boom`…), with sessions as player ids.

use engine_sdk::CygMessage;

#[derive(CygMessage, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    /// A line of the kill feed (`icon`: which model/glyph goes with it).
    Feed { text: String, icon: String },
    /// Round event: 0 warmup, 1 countdown, 2 go, 3 victory. `winner`/`name` only with victory.
    Round { event: u8, number: u16, winner: i32, name: String },
    /// `s` was knocked out of the round in place `place` with `alive` still in.
    Out { s: i32, place: u8, alive: u8 },
    /// A knock-out: `killer`/`ks` (name, id; "" and -1: nobody), the victim, the weapon, and the car kind (-1: none).
    Kill { killer: String, ks: i32, victim: String, vs: i32, weapon: String, car: i32 },
    /// Final standings of a round, best first.
    Standings { ids: Vec<i32>, places: Vec<u8>, kills: Vec<u8> },
    /// Car `id` honked.
    Honk { id: i32 },
    /// `s` taunts; `can` (their trash can) or `manhole` (the one over them) rattle, else -1.
    Taunt { s: i32, can: i32, manhole: i32 },
    /// A shot: the aim only (cm, 1/10000 rad), everyone traces the pellets themselves.
    Shot { s: i32, weapon: u8, ox: i32, oy: i32, oz: i32, yaw: i32, pitch: i32 },
    /// Your shot (input `t`) hit something.
    Hit { t: u32 },
    Punch { s: i32 },
    /// You knocked a townsperson about for `pts`.
    Ko { x: f32, z: f32, pts: i32 },
    /// An explosion (`car`: a fireball rather than a stink cloud).
    Boom { x: f32, y: f32, z: f32, r: f32, car: bool },
    /// A townsperson hit by a car (`n`, `c` car id, launch `l` = x y z vx vy vz at room ms `t`), or a player flattened (`s`).
    Splat { x: f32, y: f32, z: f32, n: i32, c: i32, t: f64, s: i32, l: Vec<f32> },
    Crash { x: f32, z: f32, big: bool },
    /// Trash can `c` was hit by `b`; `s` popped out (-1: nobody); the hit's direction.
    Bin { c: i32, s: i32, b: i32, x: f32, z: f32 },
    /// `s` hopped out of can `c` facing `y`.
    Unhide { s: i32, c: i32, y: f32 },
    /// The can you tried is taken.
    Taken { c: i32 },
    /// Someone tried your can.
    Knock { c: i32 },
    /// Manhole `m`: 0 in, 1 out, 2 rattle, 3 cough (`s`: who, -1 when anonymous).
    Manhole { m: i32, s: i32, e: u8 },
    /// `s` hatched as a gull at (x, y, z).
    Gull { s: i32, x: f32, y: f32, z: f32 },
    /// A gull's dropping let go (cm and cm/s).
    Poop { s: i32, x: i32, y: i32, z: i32, vx: i32, vy: i32, vz: i32 },
    Shoo { s: i32, b: i32 },
    /// A dropping landed on `v` (`h`: it counts; else it slides off).
    Pooped { v: i32, b: i32, x: f32, y: f32, z: f32, h: bool },
    /// Garbage Day: 0 the truck beeps.
    Garbage { e: u8 },
}

/// What a client says besides input frames.
#[derive(CygMessage, Debug, Clone, PartialEq)]
pub enum ClientMsg {
    /// H: honk the car you drive (a siren toggle on pest control and the garbage truck).
    Honk,
    /// A spectator chose whom to watch.
    Spectate { target: i32 },
    /// V, out of the round: fly about as a gull (`on`), or watch someone instead.
    Gull { on: bool },
    /// T: a butt-wiggle and a chitter.
    Taunt,
    #[cfg(feature = "dev")]
    DbgTp { x: f32, z: f32, y: f32, yaw: f32, with_yaw: bool },
    #[cfg(feature = "dev")]
    DbgRide { slot: i32, u: f32 },
    #[cfg(feature = "dev")]
    DbgZoomies { s: f32 },
    #[cfg(feature = "dev")]
    DbgHp { hp: i32 },
    #[cfg(feature = "dev")]
    DbgAmmo { w: i32, n: i32 },
    #[cfg(feature = "dev")]
    DbgGarbage,
    #[cfg(feature = "dev")]
    DbgKo,
    #[cfg(feature = "dev")]
    DbgGull,
    #[cfg(feature = "dev")]
    DbgSewer { i: i32 },
    /// phase: 0 warmup, 1 countdown, 2 live (GO now), -1 leave as is; skip: fast-forward the fumes (ms).
    #[cfg(feature = "dev")]
    DbgRound { phase: i32, skip: f32 },
}

/// Feed icons.
pub mod icon {
    pub const RACCOON: &str = "raccoon";
    pub const FUMES: &str = "fumes";
    pub const BIN: &str = "bin";
    pub const MANHOLE: &str = "manhole";
    pub const GARBAGE: &str = "car_garbage";
    pub const DUMPSTER: &str = "dumpster_gold";
}

/// `ServerMsg::Round::event`.
pub mod round_event {
    pub const WARMUP: u8 = 0;
    pub const COUNTDOWN: u8 = 1;
    pub const GO: u8 = 2;
    pub const VICTORY: u8 = 3;
}

/// `ServerMsg::Manhole::e`.
pub mod hole_event {
    pub const IN: u8 = 0;
    pub const OUT: u8 = 1;
    pub const RATTLE: u8 = 2;
    pub const COUGH: u8 = 3;
}
