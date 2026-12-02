// Stink bombs: throwing, fizzling, drawing.
import { GRENADE_CHARGE_STEPS, Mode } from "../shared/constants.js";
import { GRENADE_FUSE_SUBSTEPS, GRENADE_SUBSTEP, grenadeLaunch, grenadePath, newGrenadePath, type GrenadeLike } from "../shared/kinematics.js";
import { sfx } from "./Sfx.js";
import { type CharState } from "./views/CharacterView.js";
import type { Game } from "./Game.js";
import { RELEASE_S, Throw, onPathAt, pathAt } from "./gameTypes.js";

/**
 * Our step let go of a stink bomb (a live step; `throws`' optimistic feedback): it's in the
 * air at once, on its exact path, and the arm comes over with a whoosh. The server's grenade
 * takes over when it arrives; if it doesn't, the ghost fizzles (`throws`' onReject).
 */
export function onThrow(gm: Game, t: Throw) {
  gm.stats.thrown++;
  gm.pendingThrows.add(t);
  const l = t.launch;
  const handle = gm.grenadeSpawns.spawn({ ...l, seq: t.tick, acc: 0 });
  handle.data.at = gm.room.clock.serverNow();
  handle.data.path = grenadePath(l);
  handle.data.t0 = 0;
  handle.data.shown = true;
  t.handle = handle;
  const pe = gm.players.get(gm.room.sessionId);
  const paw = pe?.view.corkAt({ x: 0, y: 0, z: 0 }) ?? pe?.cork;
  if (paw) handle.data.from = { ...paw };
  pe?.view.event("throw", t.power);
  sfx.toss(t.power);
  gm.hud.windupEnded("throw");
  gm.shake(0.06 + 0.12 * t.power);
  for (let i = 0; i < 3; i++) gm.fx.stinkWisp(l.x, l.y, l.z, 1);
}

/** A predicted stink bomb the server never threw: it fizzles out where it had got to. */
export function fizzle(gm: Game, g: GrenadeLike) {
  gm.fx.fizzle(g.x, g.y, g.z);
  sfx.fizzle();
}

/**
 * Every stink bomb, on the timeline it belongs to:
 * - ours, predicted: between the ghost's last two sub-steps;
 * - ours, the server's: reckoned ahead by our measured input lead (`spawnTime`), so it carries
 *   on from the ghost without a jump;
 * - everyone else's: interpolated on the same 100 ms-behind timeline their thrower is drawn
 *   at, and only from the moment it was thrown on it, so it leaves their paw as their arm comes
 *   over (which is when we swing that arm).
 */
export function renderGrenades(gm: Game, dt: number) {
  const list = gm.grenadeList;
  list.length = 0;
  const clock = gm.room.clock;
  const now = clock.serverNow();
  const me = gm.room.sessionId;
  for (const e of gm.grenadeSpawns.entries()) {
    const d = e.data, g = e.server;
    let x: number, y: number, z: number, t: number;
    if (g && g.owner !== me) {
      t = (gm.remoteTime - g.bornMs) / 1000;
      if (t < 0) continue;
      x = gm.phys.value(g, "x"); y = gm.phys.value(g, "y"); z = gm.phys.value(g, "z");
      if (!d.shown) {
        d.shown = true;
        const pe = gm.players.get(g.owner);
        if (t < 0.15 && pe?.active && pe.drawn) {
          pe.view.event("throw", pe.windup || 0.6);
          sfx.toss(pe.windup || 0.6, pe.drawn.x, pe.drawn.z);
          pe.windup = 0;
          if (pe.cork) d.from = pe.cork;
        }
      }
    } else if (e.state === "pending" && d.path) {
      // ours, only predicted so far: on its exact path, at its flight time
      t = (now - d.at) / 1000;
      ({ x, y, z } = pathAt(d.path, t, gm.pathPos));
    } else if (g) {
      // ours, the server's now. It's on our path, bit for bit, unless we mispredicted the
      // throw: then while every snapshot of it agrees, we keep drawing our exact path;
      // otherwise the SDK's reckon of the server's, ahead by our measured input lead.
      // (Thrown by us without our predicting it, it's reckoned to server-present: no lead.)
      t = (now - (d.at || g.bornMs)) / 1000;
      const snap = clock.lastServerTime();
      if (d.checkedAt !== snap) {
        d.checkedAt = snap;
        d.onPath = !!d.path && d.at > 0 && onPathAt(g, d.path, (snap - g.bornMs) / 1000);
      }
      if (d.onPath) ({ x, y, z } = pathAt(d.path!, t, gm.pathPos));
      else { x = gm.grenadeSpawns.value(e, "x"); y = gm.grenadeSpawns.value(e, "y"); z = gm.grenadeSpawns.value(e, "z"); }
    } else continue;
    if (!d.path && g) {
      // seen without a throw of ours to go by: where it'll go off, from the first state we have
      d.t0 = Math.max(0, (clock.lastServerTime() - g.bornMs) / 1000);
      d.path = grenadePath(g, newGrenadePath(), GRENADE_FUSE_SUBSTEPS - Math.round(d.t0 / GRENADE_SUBSTEP));
    }
    // out of the paw that threw it (cocked behind the head) as the arm comes over
    if (d.from && t < RELEASE_S) {
      const k = Math.max(0, t) / RELEASE_S, s = k * k * (3 - 2 * k), f = d.from;
      x = f.x + (x - f.x) * s; y = f.y + (y - f.y) * s; z = f.z + (z - f.z) * s;
    }
    list.push({ id: e.id, x, y, z, t, path: d.path, t0: d.t0 });
  }
  const fx = gm.rig.focus.x, fz = gm.rig.focus.z;
  gm.grenadesView.update(dt, list, (x, z) => (x - fx) ** 2 + (z - fz) ** 2 < 60 * 60);
}

/**
 * Winding up a stink bomb (ours, or the watched raccoon's): the meter over their head, and
 * for ours the aim arc and ring, the stretching sound, and the camera leaning toward where
 * it'll land. Returns that lean (m).
 */
export function renderWindup(gm: Game, dt: number, meS: CharState | null, watching: boolean): { x: number; z: number; pull: number; rest: { x: number; y: number; z: number } | null } {
  const st = gm.me.state;
  const pe = watching ? gm.players.get(gm.watching) : gm.players.get(gm.room.sessionId);
  const drawn = watching ? (pe?.active ? pe.drawn : null) : meS;
  const k = drawn?.windup ?? 0;
  // the meter, over the head (over the roof, driving): placed once the camera has moved
  const m = gm.meterAt;
  m.k = drawn ? k : 0;
  if (drawn && k > 0) { m.x = drawn.x; m.y = drawn.y + (!watching && st.mode === Mode.Driving ? 2.7 : 2.2); m.z = drawn.z; }
  const full = k >= 1;
  if (!watching && full && gm.lastWindup < 1) sfx.ready();
  gm.lastWindup = watching ? 0 : k;
  sfx.setWindup(!watching && k > 0, k, full);

  // ours: where it'd go if we let go now (the power the next step would let go with)
  const peek: { x: number; z: number; pull: number; rest: { x: number; y: number; z: number } | null } = { x: 0, z: 0, pull: 0, rest: null };
  const winding = !watching && st.charge > 0 && meS && st.mode !== Mode.Hidden && st.mode !== Mode.Dead && st.mode !== Mode.Knocked;
  if (winding && meS) {
    const launch = grenadeLaunch({ x: meS.x, y: meS.y, z: meS.z, vx: st.vx, vz: st.vz, mode: st.mode }, gm.aimYaw, st.charge / GRENADE_CHARGE_STEPS);
    // (the path is only worked out again when the throw would be a different one)
    const a = gm.aimLaunch;
    if (!a || a.x !== launch.x || a.y !== launch.y || a.z !== launch.z || a.vx !== launch.vx || a.vy !== launch.vy || a.vz !== launch.vz) {
      grenadePath(launch, gm.aimPath);
      gm.aimLaunch = launch;
    }
    const path = gm.aimPath;
    gm.throwView.update(dt, path, k, full);
    // Lean toward where it lands, so we and the ring are both on screen (with the pull-back as
    // it's wound up). The camera looks down toward the top of the screen, so the ground below
    // the middle shows less: half way across the screen, more of the way down it, less up it.
    const e = (path.n - 1) * 3;
    const vx = path.xyz[e] - meS.x, vz = path.xyz[e + 2] - meS.z, len = Math.hypot(vx, vz) || 1;
    const up = gm.rig.up, u = (vx * up.x + vz * up.z) / len, lean = 0.5 - 0.1 * u;
    peek.x = vx * lean;
    peek.z = vz * lean;
    // (up or down the screen there's less room than across it)
    peek.pull = Math.abs(u) * Math.min(1, len / 26);
    peek.rest = { x: path.xyz[e], y: path.xyz[e + 1], z: path.xyz[e + 2] };
  } else gm.throwView.update(dt, null);
  return peek;
}
