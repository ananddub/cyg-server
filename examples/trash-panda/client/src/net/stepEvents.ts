/**
 * What a predicted step DID, read off the two raccoons around it.
 *
 * The Rust step (`trash_panda_predict.wasm`) returns only the next 27 fields, not the event bits the
 * old TypeScript step handed back. The game wants those for its immediate feedback (a jump's sound,
 * a shot's muzzle flash, a loot can vanishing), so they are recovered here from the state change:
 * every one of them leaves a mark in the 27 fields (`cd` set, ammo spent, `charge` released, the
 * mode changed…). Pure functions on plain objects; the E2E test pins them against the real step.
 */
import { FALL_DAZE_H, GRAVITY, GRENADE_CHARGE_STEPS, MANHOLE_REACH, Mode, PICKUP_FOOD, Weapon } from "../shared/constants.js";
import {
  EV_CLIMB, EV_COUPLE, EV_CRASH, EV_DAZE, EV_ENTER, EV_EXIT, EV_FALL_OFF, EV_FIRE, EV_HIDE, EV_JUMP, EV_LAND, EV_PICKUP, EV_POOP, EV_PUNCH, EV_ROOF_LAND,
  EV_SEWER, EV_THROW, EV_TRAIN_HIT, EV_UNHIDE, EV_UNSEWER, EV_WALL, grenadeLaunch, inPickupReach,
  type GrenadeLike, type PlayerSim,
} from "../shared/kinematics.js";
import { nearestManhole } from "../shared/sewer.js";
import type { PlayerInput } from "../shared/schema.js";
import type { WorldPickup } from "./PredictWasm.ts";

/** A hard landing dazes from this fall speed (m/s): the step's own `FALL_DAZE_VY`. */
const FALL_DAZE_VY = Math.sqrt(2 * GRAVITY * FALL_DAZE_H);

export interface StepEvents {
  /** `EV_*` bits. */
  ev: number;
  /** The loot can grabbed (`WorldPickup.id`), or -1. */
  picked: number;
  /** The manhole gone down / come up, or -1. */
  hole: number;
  /** A gull's dropping, as it falls. */
  poop: GrenadeLike | null;
  /** A stink bomb let go of. */
  thrown: GrenadeLike | null;
}

/**
 * `prev` → `next` under `cmd`. `pickups`: the loot the step was given (to name what was grabbed);
 * `hpFull`: snacks are only grabbed when hurt.
 */
export function stepEvents(prev: PlayerSim, next: PlayerSim, cmd: PlayerInput, pickups: readonly WorldPickup[] = [], hpFull = false): StepEvents {
  let ev = 0;
  let picked = -1;
  let hole = -1;
  let poop: GrenadeLike | null = null;
  let thrown: GrenadeLike | null = null;
  const pm = prev.mode, nm = next.mode;
  const onFoot = nm === Mode.Foot && pm === Mode.Foot;

  // ---- mode changes
  if (pm === Mode.Foot && nm === Mode.Driving) ev |= EV_ENTER;
  if (pm === Mode.Driving && nm === Mode.Foot) ev |= EV_EXIT;
  if (pm !== Mode.Hidden && nm === Mode.Hidden) ev |= EV_HIDE;
  if (pm === Mode.Hidden && nm !== Mode.Hidden) ev |= EV_UNHIDE;
  if (pm !== Mode.Sewer && nm === Mode.Sewer) { ev |= EV_SEWER; hole = nearestManhole(prev.x, prev.z, MANHOLE_REACH + 1); }
  if (pm === Mode.Sewer && nm !== Mode.Sewer) { ev |= EV_UNSEWER; hole = nearestManhole(next.x, next.z, MANHOLE_REACH + 1); }
  if (pm === Mode.Foot && nm === Mode.Wall) ev |= EV_WALL;
  if (pm === Mode.Wall && nm === Mode.Foot && !next.grounded) ev |= EV_FALL_OFF;
  if (pm === Mode.Train && nm === Mode.Train && prev.veh !== next.veh) ev |= EV_COUPLE;
  if ((pm === Mode.Foot || pm === Mode.Roof || pm === Mode.Train) && nm === Mode.Knocked) ev |= EV_TRAIN_HIT;

  // ---- moving
  if (onFoot || (pm === Mode.Roof && nm === Mode.Roof)) {
    if ((prev.grounded || prev.coyote > 0) && !next.grounded && next.vy > Math.max(2, prev.vy + 2)) ev |= EV_JUMP;
    if (!prev.grounded && next.grounded) ev |= nm === Mode.Roof ? EV_ROOF_LAND : EV_LAND;
    // a fall hard enough to see stars
    if (next.timer > prev.timer && !prev.grounded && next.grounded && -prev.vy >= FALL_DAZE_VY - 0.5) ev |= EV_DAZE;
    // up a ledge in one step: a hop onto something higher, without a jump
    if (next.grounded && prev.grounded && next.y - prev.y > 0.6) ev |= EV_CLIMB;
  }
  // driving: running into something takes most of the speed in a step
  if (pm === Mode.Driving && nm === Mode.Driving) {
    const sp = (p: PlayerSim) => Math.hypot(p.vx, p.vz);
    if (sp(prev) - sp(next) > 5) ev |= EV_CRASH;
  }

  // ---- weapons
  const spent = prev.ammo1 - next.ammo1 + (prev.ammo2 - next.ammo2) + (prev.ammo3 - next.ammo3);
  if (prev.charge > 0 && next.charge === 0 && prev.ammo4 - next.ammo4 === 1) {
    // let go of a wound-up stink bomb: from where it was let go (the new place), as far as it was wound up
    thrown = grenadeLaunch(next, cmd.aim, Math.min(1, prev.charge / GRENADE_CHARGE_STEPS));
    ev |= EV_THROW;
  } else if (next.cd > prev.cd && next.cd > 0 && cmd.fire && nm !== Mode.Gull) {
    if (next.weapon === Weapon.Fists && prev.weapon === Weapon.Fists) ev |= EV_PUNCH;
    else if (spent > 0) ev |= EV_FIRE;
  }
  // a gull's dropping: the click sets its cooldown (ammo is untouched)
  if (nm === Mode.Gull && pm === Mode.Gull && cmd.fire && next.cd > prev.cd) {
    ev |= EV_POOP;
    poop = { x: next.x, y: next.y - 0.25, z: next.z, vx: next.vx * 0.8, vy: Math.min(next.vy, 0) - 1.5, vz: next.vz * 0.8 };
  }

  // ---- loot cans: ammo or a coffee, or a snack in reach (the server heals: hp isn't in the step)
  if (nm !== Mode.Dead && nm !== Mode.Driving && nm !== Mode.Hidden && nm !== Mode.Sewer && nm !== Mode.Gull) {
    const gained = next.ammo1 > prev.ammo1 || next.ammo2 > prev.ammo2 || next.ammo3 > prev.ammo3 || next.ammo4 > prev.ammo4 || next.zoomies > prev.zoomies;
    for (const pk of pickups) {
      if ((pk.x - next.x) ** 2 + (pk.z - next.z) ** 2 > 1.5 * 1.5 || pk.flags & 1) continue;
      if (!inPickupReach(next, pk.x, pk.y, pk.z)) continue;
      if (pk.kind === PICKUP_FOOD ? hpFull : !gained) continue;
      picked = pk.id;
      ev |= EV_PICKUP;
      break;
    }
  }
  return { ev, picked, hole, poop, thrown };
}
