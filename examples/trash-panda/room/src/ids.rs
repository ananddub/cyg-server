//! One wire id space for every synced entity: the client's state decoder keys entities by one flat
//! `i32`, so each kind of entity gets a block of `SPAN` ids of its own. A player's id is the
//! client id itself (always `< SPAN`), the rest are `BASE + index`.

/// How many ids each block holds.
pub const SPAN: i32 = 0x1_0000;
pub const CAR_BASE: i32 = SPAN;
pub const NPC_BASE: i32 = 2 * SPAN;
pub const GRENADE_BASE: i32 = 3 * SPAN;
pub const PICKUP_BASE: i32 = 4 * SPAN;
pub const BIN_BASE: i32 = 5 * SPAN;
pub const POLE_BASE: i32 = 6 * SPAN;
pub const HOLE_BASE: i32 = 7 * SPAN;
pub const ROSTER_BASE: i32 = 8 * SPAN;
/// The singleton entities (`round`, `garbage`).
pub const ROUND_ID: i32 = 9 * SPAN;
pub const GARBAGE_ID: i32 = 9 * SPAN + 1;
/// One past the last id in use.
pub const ID_END: i32 = 10 * SPAN;

/// "Nobody": no driver, no carrier, no killer.
pub const NOBODY: i32 = -1;
/// The driver of an AI car.
pub const NPC_DRIVER: i32 = -2;

/// `StateView` tag of the fields only an entity's owner is sent (`coyote`, `stench`, `aoi`).
pub const OWNER: u8 = 1;

/// The kinds of synced entity, one per id block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Player,
    Car,
    Npc,
    Grenade,
    Pickup,
    Bin,
    Pole,
    Manhole,
    Roster,
    Singleton,
}

pub const fn car_eid(id: i32) -> i32 {
    CAR_BASE + id % SPAN
}
pub const fn npc_eid(i: i32) -> i32 {
    NPC_BASE + i % SPAN
}
pub const fn grenade_eid(seq: i32) -> i32 {
    GRENADE_BASE + seq % SPAN
}
pub const fn pickup_eid(key: i32) -> i32 {
    PICKUP_BASE + key % SPAN
}
pub const fn bin_eid(i: i32) -> i32 {
    BIN_BASE + i % SPAN
}
pub const fn pole_eid(i: i32) -> i32 {
    POLE_BASE + i % SPAN
}
pub const fn hole_eid(i: i32) -> i32 {
    HOLE_BASE + i % SPAN
}
pub const fn roster_eid(id: i32) -> i32 {
    ROSTER_BASE + id % SPAN
}

/// Which kind of entity a wire id names (`None`: not an id this room hands out).
pub fn kind_of(eid: i32) -> Option<Kind> {
    if eid < 0 || eid >= ID_END {
        return None;
    }
    Some(match eid / SPAN {
        0 => Kind::Player,
        1 => Kind::Car,
        2 => Kind::Npc,
        3 => Kind::Grenade,
        4 => Kind::Pickup,
        5 => Kind::Bin,
        6 => Kind::Pole,
        7 => Kind::Manhole,
        8 => Kind::Roster,
        _ => Kind::Singleton,
    })
}

/// Is `client` an id a player entity can carry?
pub const fn valid_player_id(id: i32) -> bool {
    id >= 0 && id < SPAN
}
