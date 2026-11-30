/**
 * The room's wire protocol, decoded: the flat entity-id blocks of `room/src/ids.rs`, the field
 * tables of `room/src/state.rs` (wire name → the client's name), and the typed `ServerMsg` variants
 * of `room/src/msg.rs` reshaped into the message objects the game was written against.
 *
 * Pure data and functions (no wasm, no DOM): the unit and E2E tests use it as is.
 */


/** A block of ids per kind of entity (`SPAN` each). A player's id is the client id itself. */
export const SPAN = 0x1_0000;

export type Kind = "players" | "cars" | "npcs" | "grenades" | "pickups" | "bins" | "poles" | "manholes" | "roster";

/** Block number → kind. Blocks 9+ are the singletons. */
export const KIND_OF_BLOCK: Kind[] = ["players", "cars", "npcs", "grenades", "pickups", "bins", "poles", "manholes", "roster"];
export const ROUND_ID = 9 * SPAN;
export const GARBAGE_ID = 9 * SPAN + 1;

export const kindOf = (eid: number): Kind | "round" | "garbage" | null => {
  if (eid < 0) return null;
  if (eid === ROUND_ID) return "round";
  if (eid === GARBAGE_ID) return "garbage";
  return KIND_OF_BLOCK[Math.floor(eid / SPAN)] ?? null;
};
/** The index inside the kind's block (the map key is its string). */
export const indexOf = (eid: number) => eid % SPAN;
export const eidOf = (kind: Kind, index: number) => KIND_OF_BLOCK.indexOf(kind) * SPAN + index;

/** `ServerMsg` / `ids.rs` "nobody" and "traffic AI" markers. */
export const NOBODY = -1;
export const NPC_DRIVER = -2;

/**
 * How a wire value becomes the client's:
 *  - `n`: as is (number / string); `b`: boolean; `id`: a player id → string ("" nobody); `drv`: a car's driver
 *    (`-1` "", `-2` "npc", else the id as a string); `aoi`: as `id`.
 */
export type Conv = "n" | "b" | "id" | "drv" | "u";
export type Field = readonly [client: string, wire: string, conv?: Conv];

export const PLAYER_FIELDS: Field[] = [
  ["x", "x"], ["y", "y"], ["z", "z"], ["vx", "vx"], ["vy", "vy"], ["vz", "vz"], ["yaw", "yaw"],
  ["mode", "mode"], ["veh", "veh"], ["lx", "lx"], ["ly", "ly"], ["lz", "lz"], ["lyaw", "lyaw"],
  ["steer", "steer"], ["yawRate", "yaw_rate"], ["grounded", "grounded", "b"], ["weapon", "weapon"],
  ["ammo1", "ammo1"], ["ammo2", "ammo2"], ["ammo3", "ammo3"], ["ammo4", "ammo4"],
  ["cd", "cd"], ["timer", "timer"], ["zoomies", "zoomies"], ["charge", "charge"],
  ["coyote", "coyote"], ["stench", "stench"], ["aim", "aim"], ["name", "name"], ["look", "look", "u"],
  ["hp", "hp"], ["life", "life"], ["aoi", "aoi", "id"],
];
export const CAR_FIELDS: Field[] = [
  ["id", "id"], ["kind", "kind"], ["paint", "paint", "u"], ["x", "x"], ["y", "y"], ["z", "z"], ["vx", "vx"], ["vz", "vz"],
  ["yaw", "yaw"], ["steer", "steer"], ["lights", "lights"], ["driver", "driver", "drv"], ["hp", "hp"],
  ["state", "state"], ["siren", "siren", "b"],
];
export const NPC_FIELDS: Field[] = [
  ["x", "x"], ["y", "y"], ["z", "z"], ["vx", "vx"], ["vy", "vy"], ["vz", "vz"], ["yaw", "yaw"], ["state", "state"], ["look", "look", "u"],
];
export const GRENADE_FIELDS: Field[] = [
  ["x", "x"], ["y", "y"], ["z", "z"], ["vx", "vx"], ["vy", "vy"], ["vz", "vz"], ["owner", "owner", "id"], ["seq", "seq"], ["bornMs", "born_ms"],
];
export const PICKUP_FIELDS: Field[] = [
  ["x", "x"], ["y", "y"], ["z", "z"], ["kind", "kind"], ["active", "active", "b"], ["loose", "loose", "b"],
  ["carrier", "carrier", "id"], ["ox", "ox"], ["oy", "oy"], ["oz", "oz"], ["at", "at"],
];
export const BIN_FIELDS: Field[] = [["lidOff", "lid_off", "b"], ["lidYaw", "lid_yaw"]];
export const ROSTER_FIELDS: Field[] = [
  ["name", "name"], ["look", "look", "u"], ["connected", "connected", "b"], ["status", "status"], ["place", "place"],
  ["wins", "wins"], ["killedBy", "killed_by", "id"], ["roundKills", "round_kills"], ["kills", "kills"],
  ["deaths", "deaths"], ["score", "score"],
];
export const ROUND_FIELDS: Field[] = [
  ["phase", "phase"], ["number", "number"], ["goAt", "go_at"], ["endsAt", "ends_at"], ["stopAt", "stop_at"],
  ["pace", "pace"], ["entrants", "entrants"], ["alive", "alive"], ["winner", "winner", "id"], ["winnerName", "winner_name"],
];
export const ZONE_FIELDS: Field[] = [
  ["x0", "zx0"], ["z0", "zz0"], ["r0", "zr0"], ["x1", "zx1"], ["z1", "zz1"], ["r1", "zr1"],
  ["shrinkAt", "shrink_at"], ["doneAt", "done_at"], ["stage", "zstage"],
];
export const GARBAGE_FIELDS: Field[] = [
  ["phase", "phase"], ["x", "x"], ["z", "z"], ["yaw", "yaw"], ["at", "at"], ["truck", "truck"],
];

export const FIELDS: Record<Kind, Field[]> = {
  players: PLAYER_FIELDS, cars: CAR_FIELDS, npcs: NPC_FIELDS, grenades: GRENADE_FIELDS, pickups: PICKUP_FIELDS,
  bins: BIN_FIELDS, roster: ROSTER_FIELDS,
  // (poles and manholes are one `u8` each: `fall` / `lid`, the map value itself)
  poles: [["v", "fall"]], manholes: [["v", "lid"]],
};

/** A wire value as the client's. */
export function convert(v: unknown, conv: Conv | undefined): unknown {
  switch (conv) {
    case "b": return !!v;
    // (u32 fields — outfits, paint — come back as the signed int the wire decoder reads them as)
    case "u": return typeof v === "number" ? v >>> 0 : v;
    case "id": return typeof v === "number" && v >= 0 ? String(v) : "";
    case "drv": return v === NPC_DRIVER ? "npc" : typeof v === "number" && v >= 0 ? String(v) : "";
    default: return v;
  }
}

/** The state's number of the NPC id behind a map key / message `n` (-1: none). */
const key = (n: unknown): string | undefined => (typeof n === "number" && n >= 0 ? String(n) : undefined);
const sid = (n: unknown): string => (typeof n === "number" && n >= 0 ? String(n) : "");

const ROUND_EVENTS = ["warmup", "countdown", "go", "victory"];
const HOLE_EVENTS = ["in", "out", "rattle", "cough"];

/** What `room.onEnum` hands over for a `ServerMsg` variant. */
export interface EnumMsg { type: string; [field: string]: any }

/**
 * A `ServerMsg` the way the game's handlers take it: `[name, payload]` (the original Colyseus
 * message name and shape: ids as strings, arrays for `shot` / `poop`, `undefined` for "none").
 */
export function adaptServerMsg(m: EnumMsg): [string, any] | null {
  switch (m.type) {
    case "Feed": return ["feed", { text: m.text, i: m.icon }];
    case "Round": return ["round", { e: ROUND_EVENTS[m.event] ?? "warmup", n: m.name || undefined, s: m.winner >= 0 ? String(m.winner) : undefined, number: m.number }];
    case "Out": return ["out", { s: sid(m.s), p: m.place, n: m.alive }];
    case "Kill": return ["kill", { k: m.killer, ks: sid(m.ks), v: m.victim, vs: sid(m.vs), w: m.weapon, c: m.car >= 0 ? m.car : undefined }];
    case "Standings": return ["standings", { ids: (m.ids as number[]).map(String), places: m.places, kills: m.kills }];
    case "Honk": return ["honk", { id: m.id }];
    case "Taunt": return ["taunt", { s: sid(m.s), c: m.can >= 0 ? m.can : undefined, m: m.manhole >= 0 ? m.manhole : undefined }];
    case "Shot": return ["shot", [sid(m.s), m.weapon, m.ox, m.oy, m.oz, m.yaw, m.pitch]];
    case "Hit": return ["hit", { t: m.t }];
    case "Punch": return ["punch", { s: sid(m.s) }];
    case "Ko": return ["ko", { x: m.x, z: m.z, pts: m.pts }];
    case "Boom": return ["boom", { x: m.x, y: m.y, z: m.z, r: m.r, c: m.car ? 1 : 0 }];
    case "Splat": return ["splat", { x: m.x, y: m.y, z: m.z, n: key(m.n), c: m.c >= 0 ? m.c : undefined, t: m.t, s: m.s >= 0 ? String(m.s) : undefined, l: m.l }];
    case "Crash": return ["crash", { x: m.x, z: m.z, big: m.big ? 1 : 0 }];
    case "Bin": return ["bin", { c: m.c, s: sid(m.s), b: sid(m.b), x: m.x, z: m.z }];
    case "Unhide": return ["unhide", { s: sid(m.s), c: m.c, y: m.y }];
    case "Taken": return ["taken", { c: m.c }];
    case "Knock": return ["knock", { c: m.c }];
    case "Manhole": return ["manhole", { m: m.m, s: sid(m.s), e: HOLE_EVENTS[m.e] ?? "rattle" }];
    case "Gull": return ["gull", { s: sid(m.s), x: m.x, y: m.y, z: m.z }];
    case "Poop": return ["poop", [sid(m.s), m.x, m.y, m.z, m.vx, m.vy, m.vz]];
    case "Shoo": return ["shoo", { s: sid(m.s), b: sid(m.b) }];
    case "Pooped": return ["pooped", { v: sid(m.v), b: sid(m.b), x: m.x, y: m.y, z: m.z, h: m.h ? 1 : 0 }];
    case "Garbage": return ["garbage", { e: m.e === 0 ? "beep" : String(m.e) }];
    default: return null;
  }
}

/** `button` bits of `Cmd::Frame::buttons` (`sim/src/predict.rs`). */
export const BUTTON = { FIRE: 1, JUMP: 2, SPRINT: 4, USE: 8, NADE: 16, EYE: 32 } as const;

/** The i8 of a ×100 stick, as the server sanitizes it. */
const i8 = (v: number) => Math.max(-127, Math.min(127, Math.round(v)));

/**
 * The arguments of `room.input.Frame(mx, mz, throttle, steer, aim, pitch, buttons, weapon)`, i.e. one
 * `Cmd::Frame`. `aim` is a world yaw in rad (f32), `pitch` 1/AIM_Q rad (i16).
 */
export function frameArgs(d: { mx: number; mz: number; throttle: number; steer: number; aim: number; pitch: number; eye: boolean; fire: boolean; nade: boolean; jump: boolean; sprint: boolean; use: boolean; weapon: number }): [number, number, number, number, number, number, number, number] {
  const buttons = (d.fire ? BUTTON.FIRE : 0) | (d.jump ? BUTTON.JUMP : 0) | (d.sprint ? BUTTON.SPRINT : 0) | (d.use ? BUTTON.USE : 0) | (d.nade ? BUTTON.NADE : 0) | (d.eye ? BUTTON.EYE : 0);
  return [i8(d.mx), i8(d.mz), i8(d.throttle), i8(d.steer), d.aim, Math.max(-32768, Math.min(32767, Math.round(d.pitch))), buttons, d.weapon & 0xff];
}



