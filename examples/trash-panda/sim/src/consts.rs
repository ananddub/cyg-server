//! Gameplay constants shared by the server simulation and the client predictor (port of `constants.ts`).
//! Anything the deterministic step reads lives here (or in `town`/`train`), so both sides integrate
//! with exactly the same numbers.
#![allow(clippy::excessive_precision)]

pub const TICK_RATE: f64 = 30.0;
pub const PATCH_RATE_MS: f64 = 33.0;
pub const INTERP_DELAY_MS: f64 = 100.0;
pub const MAX_REWIND_MS: f64 = 600.0;
pub const MAX_PLAYERS: usize = 16;

// ---- world
pub const MAP_HALF: f64 = 165.0;
pub const ROAD_HALF: f64 = 5.0;
pub const CORRIDOR_HALF: f64 = 7.5;
pub const LANE_OFFSET: f64 = 2.5;

// ---- physics
pub const GRAVITY: f64 = 24.0;
pub const PLAYER_RADIUS: f64 = 0.35;
pub const PLAYER_HEIGHT: f64 = 1.3;
pub const WALK_SPEED: f64 = 5.0;
pub const RUN_SPEED: f64 = 8.0;
pub const JUMP_VELOCITY: f64 = 9.3;
pub const STEP_UP: f64 = 0.45;
pub const CLIMB_REACH: f64 = 1.45;
pub const CLIMB_PUSH: f64 = 0.35;
pub const CLIMB_SETTLE: f64 = 0.25;
pub const LEDGE_IN: f64 = PLAYER_RADIUS + 0.05;
pub const LEDGE_REACH: f64 = 1.7;
pub const COYOTE_STEPS: i32 = 4;
pub const FALL_DAZE_H: f64 = 7.0;
pub const FALL_DAZE: f64 = 1.0;
pub const CAR_ENTER_Y: f64 = 1.2;
pub const CAR_CLEAR: f64 = 2.4;

// ---- player modes
pub mod mode {
    pub const FOOT: i32 = 0;
    pub const DRIVING: i32 = 1;
    pub const ROOF: i32 = 2;
    pub const TRAIN: i32 = 3;
    pub const KNOCKED: i32 = 4;
    pub const DEAD: i32 = 5;
    pub const HIDDEN: i32 = 6;
    pub const WALL: i32 = 7;
    pub const SEWER: i32 = 8;
    pub const GULL: i32 = 9;
}

// ---- manholes (the sewer)
pub const MANHOLE_REACH: f64 = 1.2;
pub const MANHOLE_FALL_R: f64 = 0.4;
pub const SEWER_SPEED: f64 = 12.0;
pub const SEWER_ACCEL: f64 = 40.0;
pub const SEWER_Y: f64 = -1.2;
pub const SEWER_POP_UP: f64 = 9.5;
pub const SEWER_POP_SPEED: f64 = 3.0;
pub const SEWER_SETTLE: f64 = 0.3;
pub const MANHOLE_OPEN_MS: f64 = 8000.0;
pub const MANHOLE_BLAST_R: f64 = 3.0;
pub const SEWER_AIR_S: f64 = 15.0;
pub const SEWER_AIR_REFILL: i32 = 3;
pub const SEWER_AIR_MIN_S: f64 = 4.0;
pub const SEWER_GASP_DAZE: f64 = 1.2;
pub const SEWER_COUGH_S: f64 = 4.0;
pub const SEWER_COUGH_MS: f64 = 700.0;

// ---- seagulls
pub const GULL_SPEED: f64 = 13.0;
pub const GULL_ACCEL: f64 = 3.5;
pub const GULL_CLIMB: f64 = 7.0;
pub const GULL_DIVE: f64 = 10.0;
pub const GULL_CLEAR: f64 = 1.0;
pub const GULL_CEIL: f64 = 42.0;
pub const GULL_R: f64 = 0.45;
pub const GULL_HATCH_MS: f64 = 3200.0;
pub const GULL_POOP_S: f64 = 2.0;
pub const POOP_IMMUNE_MS: f64 = 4000.0;
pub const POOP_R: f64 = 0.3;
pub const GULL_SHOO_S: f64 = 1.2;
pub const GULL_SNATCH_R: f64 = 1.6;
pub const GULL_SNATCH_DOWN: f64 = 2.6;

// ---- trash cans
pub const BIN_REACH: f64 = 1.3;
pub const BIN_HOP_SPEED: f64 = 3.6;
pub const BIN_HOP_UP: f64 = 8.0;
pub const BIN_POP_SPEED: f64 = 3.5;
pub const BIN_POP_UP: f64 = 10.0;
pub const BIN_POP_DAZE: f64 = 0.4;
pub const BIN_LID_MS: f64 = 15000.0;
pub const BIN_REVEAL_MS: f64 = 700.0;

// ---- vehicles
#[derive(Debug, Clone, Copy)]
pub struct CarType {
    pub name: &'static str,
    pub model: &'static str,
    pub half_w: f64,
    pub half_l: f64,
    pub roof: f64,
    pub max_speed: f64,
    pub accel: f64,
    pub axle: f64,
    pub grip: f64,
    pub paint: &'static [u32],
}

pub const CAR_COLORS: [u32; 8] = [0xff6b6b, 0x4ecdc4, 0xffd166, 0x9b7bff, 0x06d6a0, 0xff9f68, 0x5aa9ff, 0xff7eb6];

pub const CAR_TYPES: [CarType; 5] = [
    CarType { name: "hatchback", model: "car_hatch", half_w: 1.0, half_l: 1.9, roof: 1.45, max_speed: 25.0, accel: 14.0, axle: 1.22, grip: 1.0, paint: &CAR_COLORS },
    CarType { name: "taxi", model: "car_taxi", half_w: 1.0, half_l: 2.1, roof: 1.5, max_speed: 26.0, accel: 14.0, axle: 1.38, grip: 1.0, paint: &[0xffd23f] },
    CarType { name: "pest control car", model: "car_pest", half_w: 1.0, half_l: 2.1, roof: 1.5, max_speed: 30.0, accel: 17.0, axle: 1.38, grip: 1.06, paint: &[0xf6f3ee] },
    CarType { name: "ice-cream van", model: "car_van", half_w: 1.1, half_l: 2.4, roof: 2.2, max_speed: 20.0, accel: 10.0, axle: 1.55, grip: 0.92, paint: &[0xff8fb1] },
    CarType { name: "garbage truck", model: "car_garbage", half_w: 1.25, half_l: 3.3, roof: 2.8, max_speed: 19.0, accel: 8.0, axle: 2.0, grip: 0.95, paint: &[0x3fae5a] },
];
pub const CAR_GARBAGE: usize = 4;
pub const CAR_REVERSE_SPEED: f64 = 9.0;
pub const CAR_MAX_HP: f64 = 100.0;
pub const CAR_FUSE_MS: f64 = 2600.0;

pub mod car_light {
    pub const BRAKE: i32 = 1;
    pub const REVERSE: i32 = 2;
    pub const HANDBRAKE: i32 = 4;
}

pub const CAR_SUBSTEPS: usize = 4;
pub const CAR_MU_FRONT: f64 = 1.45;
pub const CAR_MU_REAR: f64 = 1.35;
pub const CAR_SLIP_PEAK: f64 = 0.15;
pub const CAR_TYRE_TAIL: f64 = 0.8;
pub const CAR_SLIP_REF: f64 = 2.0;
pub const CAR_LONG_SHARE: f64 = 0.5;
pub const CAR_LOAD_SHIFT: f64 = 0.13;
pub const CAR_BRAKE: f64 = 25.0;
pub const CAR_BRAKE_FRONT: f64 = 0.62;
pub const CAR_REVERSE_HOLD: i32 = 6;
pub const CAR_COAST: f64 = 3.5;
pub const CAR_HANDBRAKE_GRIP: f64 = 0.4;
pub const CAR_HANDBRAKE_DRAG: f64 = 0.55;
pub const CAR_SPIN_GRIP: f64 = 0.25;
pub const CAR_STEER_MAX: f64 = 0.72;
pub const CAR_STEER_MIN: f64 = 0.17;
pub const CAR_STEER_FALL: f64 = 11.0;
pub const CAR_STEER_WIND: f64 = 6.0;
pub const CAR_STEER_RETURN: f64 = 10.0;
pub const CAR_COUNTER: f64 = 0.75;
pub const CAR_COUNTER_FROM: f64 = 0.08;
pub const CAR_YAW_DAMP: f64 = 1.0;
pub const CAR_HIT_SPIN: f64 = 0.45;

pub const POLE_KNOCK_SPEED: f64 = 4.0;
pub const POLE_KNOCK_LOSS: f64 = 2.5;
pub const POLE_R: f64 = 0.18;

// ---- trains
pub const TRAIN_COUNT: usize = 2;
pub const TRAIN_CARS: usize = 4;
pub const TRAIN_SPEED: f64 = 11.0;
pub const TRAIN_HALF_W: f64 = 1.3;
pub const TRAIN_ROOF: f64 = 3.0;
pub const LOCO_LENGTH: f64 = 7.5;
pub const WAGON_LENGTH: f64 = 8.0;
pub const TRAIN_GAP: f64 = 0.6;
pub const TRAIN_EDGE: f64 = 0.15;
pub const TRAIN_COUPLE_HYST: f64 = 0.2;
pub const TRAIN_BRIDGE: f64 = TRAIN_GAP / 2.0 + 0.7;
pub const TRAIN_AIR_REACH: f64 = 2.0;
pub const TRAIN_DISMOUNT_PUSH: f64 = 3.0;
pub const TRAIN_HIT_SPEED: f64 = 3.0;
pub const ROOF_LAND_EDGE: f64 = 0.1;

// ---- weapons
pub mod weapon {
    pub const FISTS: i32 = 0;
    pub const PISTOL: i32 = 1;
    pub const SMG: i32 = 2;
    pub const SHOTGUN: i32 = 3;
    pub const GRENADE: i32 = 4;
}

#[derive(Debug, Clone, Copy)]
pub struct WeaponDef {
    pub name: &'static str,
    pub cooldown: i32,
    pub damage: f64,
    pub range: f64,
    pub pellets: i32,
    pub spread: f64,
    pub pickup_ammo: i32,
    pub knockback: f64,
}

pub const GUN_RANGE: f64 = 90.0;

pub const WEAPONS: [WeaponDef; 5] = [
    WeaponDef { name: "Paw Slap", cooldown: 12, damage: 18.0, range: 1.6, pellets: 1, spread: 0.0, pickup_ammo: 0, knockback: 7.0 },
    WeaponDef { name: "Pop-Gun", cooldown: 8, damage: 22.0, range: GUN_RANGE, pellets: 1, spread: 0.0, pickup_ammo: 36, knockback: 2.0 },
    WeaponDef { name: "Cap Blaster", cooldown: 3, damage: 10.0, range: GUN_RANGE, pellets: 1, spread: 0.005, pickup_ammo: 120, knockback: 1.0 },
    WeaponDef { name: "Trash Blunderbuss", cooldown: 24, damage: 11.0, range: 18.0, pellets: 7, spread: 0.07, pickup_ammo: 18, knockback: 6.0 },
    WeaponDef { name: "Stink Bomb", cooldown: 20, damage: 95.0, range: 6.5, pellets: 1, spread: 0.0, pickup_ammo: 4, knockback: 14.0 },
];

pub const GRENADE_FUSE_MS: f64 = 1900.0;
pub const GRENADE_THROW_UP: f64 = 7.5;
pub const GRENADE_RADIUS: f64 = 0.12;
pub const GRENADE_CHARGE_STEPS: i32 = TICK_RATE as i32;
pub const GRENADE_MIN_DIST: f64 = 3.0;
pub const GRENADE_MAX_DIST: f64 = 26.0;

pub const PLAYER_MAX_HP: f64 = 100.0;
pub const RESPAWN_MS: f64 = 3500.0;
pub const PICKUP_RESPAWN_MS: f64 = 14000.0;
pub const PICKUP_FOOD: i32 = 5;
pub const FOOD_HP: f64 = 40.0;
pub const FOOD_RESPAWN_MS: f64 = 25000.0;
pub const PICKUP_ZOOMIES: i32 = 6;
pub const ZOOMIES_MS: f64 = 15000.0;
pub const ZOOMIES_SPEED: f64 = 11.0;
pub const ZOOMIES_RESPAWN_MS: f64 = 30000.0;
pub const WALL_SPEED: f64 = 5.0;
pub const WALL_PUSH: f64 = 0.7;
pub const WALL_STICK: f64 = 0.1;
pub const WALL_TOP_REACH: f64 = 1.0;
pub const WALL_KICK_OUT: f64 = 5.0;
pub const WALL_KICK_UP: f64 = 7.0;
pub const WALL_KICK_SETTLE: f64 = 0.25;

// ---- battle royale
pub mod round_phase {
    pub const WARMUP: i32 = 0;
    pub const COUNTDOWN: i32 = 1;
    pub const LIVE: i32 = 2;
    pub const VICTORY: i32 = 3;
}
pub mod player_status {
    pub const PLAYING: i32 = 0;
    pub const OUT: i32 = 1;
    pub const WAITING: i32 = 2;
}
pub const ROUND_MIN_PLAYERS: usize = 2;
pub const ROUND_COUNTDOWN_MS: f64 = 5000.0;
pub const ROUND_VICTORY_MS: f64 = 5000.0;
pub const KILL_HEAL: f64 = 20.0;
pub const KILL_CREDIT_MS: f64 = 10000.0;
pub const PARK_X: f64 = -162.0;
pub const PARK_Z: f64 = -162.0;

// ---- Garbage Day
pub const GARBAGE_AT_S: f64 = 10.0;
pub const GARBAGE_SPEED: f64 = 12.0;
pub const GARBAGE_BEEP_S: f64 = 2.2;
pub const GARBAGE_LOWER_MS: f64 = 1600.0;
pub const GARBAGE_LOCK_MS: f64 = 8000.0;
pub const DUMPSTER_HW: f64 = 1.0;
pub const DUMPSTER_HD: f64 = 0.65;
pub const DUMPSTER_H: f64 = 1.4;
pub const GARBAGE_LOOT: [i32; 9] = [3, 3, 2, 4, 4, 5, 5, 6, 1];
pub const GARBAGE_LOOT_R: [f64; 2] = [2.6, 5.8];
pub const LOOSE_FLIGHT_MS: f64 = 700.0;
pub const LOOSE_TTL_MS: f64 = 90000.0;
pub mod garbage_phase {
    pub const NONE: i32 = 0;
    pub const COMING: i32 = 1;
    pub const LOWERING: i32 = 2;
    pub const LOCKED: i32 = 3;
    pub const OPEN: i32 = 4;
}

// ---- interest management
pub const AOI_IN: f64 = 64.0;
pub const AOI_OUT: f64 = 80.0;
pub const AOI_EVERY: u32 = 3;
pub const NEAR_EVENTS: f64 = 90.0;
pub const NEAR_BOOMS: f64 = 160.0;
pub const TAUNT_MS: f64 = 1500.0;

// ---- NPCs
pub const NPC_COUNT: usize = 34;
pub const NPC_WALK_SPEED: f64 = 1.6;
pub const NPC_RUN_SPEED: f64 = 5.5;
pub const NPC_HIT_R: f64 = 0.4;
pub const RUN_OVER_SPEED: f64 = 4.5;
pub const RUN_OVER_CLOSING: f64 = 2.0;
pub const RUN_OVER_LOSS: f64 = 1.5;
pub const LOOSE_KNOCK_SPEED: f64 = 2.0;
pub mod npc_state {
    pub const WALK: i32 = 0;
    pub const FLEE: i32 = 1;
    pub const FLYING: i32 = 2;
    pub const KO: i32 = 3;
    pub const HIDDEN: i32 = 4;
}
pub const AI_TRAFFIC: usize = 16;
pub const PARKED_CARS: usize = 14;

/// Seconds → fixed steps (`Math.round(seconds * TICK_RATE)`).
#[inline]
pub fn ticks(seconds: f64) -> i32 {
    js_round(seconds * TICK_RATE) as i32
}

/// `Math.round`: ties toward +infinity.
#[inline]
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// `Math.sign`.
#[inline]
pub fn js_sign(x: f64) -> f64 {
    if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { x }
}
