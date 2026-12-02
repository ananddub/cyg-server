// Townsfolk: reckoned poses, being run over, drawing.
import { Predict } from "../net/Predict.ts";
import { CAR_TYPES, NPC_HIT_R, NpcState, TICK_RATE } from "../shared/constants.js";
import { circleObb } from "../shared/map.js";
import { stepNpcReckon, wrapAngle, type RunOver } from "../shared/kinematics.js";
import { sfx } from "./Sfx.js";
import { type CharState } from "./views/CharacterView.js";
import type { Game } from "./Game.js";
import { BARKS, FLIGHT_CATCH_UP, FLIGHT_GIVE_UP, FLIGHT_SUBSTEP, NPC_XYZ, NpcEntry, NpcFlight } from "./gameTypes.js";
import { lodAt } from "./players.js";

/** The instant townsfolk are drawn at: `Predict` reckons them to the clock's render timeline. */
export function npcTime(gm: Game): number {
  const c = gm.room.clock;
  return c.renderNow?.() ?? c.serverNow();
}

/**
 * Our car ran someone over (predicted): they take off, with the bang, the moment our car is
 * drawn getting to them (`renderNpcs`), along the very flight the server gives them.
 */
export function ranOver(gm: Game, h: RunOver & { t: number }) {
  gm.stats.ranOver++;
  const ne = gm.npcs.get(h.key);
  // (lifted off the ground, as `Pedestrians.launch` does)
  const t0 = h.t + (h.at * 1000) / TICK_RATE;
  const f: NpcFlight = {
    x: h.x, y: Math.max(h.y, 0.05), z: h.z, vx: h.vx, vy: h.vy, vz: h.vz, t0, t: t0,
    off: false, lag: 0, wait: null, pose0: ne?.npc.state === NpcState.KO ? "lying" : "move", mine: true, born: performance.now(),
  };
  if (!ne) return bang(gm, f, true);
  ne.flight = f;
  ne.blend = null;
}

/** The car hits them: the thump, and they're off. */
export function takeOff(gm: Game, ne: NpcEntry, f: NpcFlight) {
  f.off = true;
  ne.view.event("flatten");
  bang(gm, f, f.mine);
}

export function bang(gm: Game, at: { x: number; y: number; z: number }, mine: boolean) {
  gm.fx.hitPuff(at.x, at.y + 0.6, at.z);
  gm.fx.pancake(at.x, at.y + 0.6, at.z);
  sfx.punch(at.x, at.z);
  sfx.boing(at.x, at.z);
  if (mine) gm.shake(0.25);
}

/** Is car `id`, as drawn here, touching someone at (x, z)? One not drawn here at all is. */
export function carAt(gm: Game, id: number, x: number, z: number): boolean {
  const e = gm.cars.get(id);
  if (!e?.active) return true;
  const t = CAR_TYPES[e.car.kind];
  return circleObb(x, z, NPC_HIT_R + 0.1, e.pose.x, e.pose.z, e.pose.yaw, t.halfW, t.halfL);
}

/** Our flight `f`, stepped on to `time` (server ms). */
export function stepFlight(gm: Game, f: NpcFlight, time: number): NpcFlight {
  while (f.t < time) {
    const ms = Math.min(FLIGHT_SUBSTEP, time - f.t);
    stepNpcReckon(f, ms / 1000);
    f.t += ms;
  }
  return f;
}

/**
 * Our flight hands over to the server's reckon of them (flying there too now, or never
 * launched at all: `hit` false, and no bang if they hadn't taken off yet): drawn from where
 * ours got to, easing onto theirs.
 */
export function handOver(gm: Game, ne: NpcEntry, time: number, hit = true) {
  if (hit && !ne.flight!.off) takeOff(gm, ne, ne.flight!);
  const f = stepFlight(gm, ne.flight!, time - ne.flight!.lag);
  const p = gm.predict.readAt(ne.npc, NPC_XYZ, time, gm.npcRead);
  ne.blend = { x: f.x - p.x, y: f.y - p.y, z: f.z - p.z, age: 0 };
  ne.flight = null;
  if (gm.stats.handover.length >= 64) gm.stats.handover.shift();
  gm.stats.handover.push(Math.hypot(ne.blend.x, ne.blend.y, ne.blend.z));
}

export function renderNpcs(gm: Game, dt: number) {
  const time = npcTime(gm);
  for (const ne of gm.npcs.values()) {
    if (!ne.active) continue;
    const n = ne.npc;
    const fl = ne.flight;
    if (fl && !fl.off) {
      // someone else's car: once it's drawn getting to them, their flight starts from the top
      if (fl.wait && (performance.now() > fl.wait.until || carAt(gm, fl.wait.car, fl.x, fl.z))) {
        fl.lag = Math.max(0, time - fl.t);
        fl.wait = null;
      }
      // (ours as our car is drawn getting to them: the step that hit them ran ahead of it)
      if (!fl.wait && time - fl.lag >= fl.t) takeOff(gm, ne, fl);
    } else if (fl && fl.lag > 0) fl.lag = Math.max(0, fl.lag - dt * 1000 * FLIGHT_CATCH_UP);
    // the server's flight takes over once ours is in the present and they fly there too: in
    // a word from it since the launch, which we draw past (`Predict` can't reckon back). A
    // rejected one hands back from `runOvers`; the give-up backs up a verdict that never came.
    const ours = fl !== null || ne.blend !== null;
    const last = gm.room.clock.lastServerTime();
    const theirs = n.state === NpcState.Flying && fl !== null && last >= fl.t0 && time >= last;
    if (fl && ((fl.off && fl.lag === 0 && theirs) || performance.now() - fl.born > FLIGHT_GIVE_UP)) handOver(gm, ne, time);
    if (n.state !== ne.lastState) {
      if (n.state === NpcState.Hidden || ne.lastState === NpcState.Hidden) {
        gm.fx.poof(gm.predict.value(n, "x"), 0, gm.predict.value(n, "z"));
      }
      if (n.state === NpcState.Flying && ne.lastState <= NpcState.Flee && !ours) sfx.boing(n.x, n.z);
      if (n.state === NpcState.Flee && ne.lastState === NpcState.Walk) {
        // a yelp and a panicked shout over their head (one at a time: a fleeing crowd isn't a wall of text)
        const s = gm.view3d.worldToScreen(gm.tmp.set(ne.drawn.x, 2.3, ne.drawn.z), gm.screen);
        if (s && s.x > 0 && s.y > 0 && s.x < gm.app.screen.width && s.y < gm.app.screen.height) {
          sfx.eek(ne.drawn.x, ne.drawn.z);
          const now = performance.now();
          if (now > gm.barkAt) {
            gm.barkAt = now + 650;
            gm.hud.popup([BARKS[(Math.random() * BARKS.length) | 0]], s.x, s.y, 0xff5d8f);
          } else gm.hud.popup(["!"], s.x, s.y, 0xff5d8f);
        }
      }
      ne.lastState = n.state;
    }
    let x: number, y: number, z: number;
    const cur = ne.flight;
    const f = cur?.off ? stepFlight(gm, cur, time - cur.lag) : null;
    // (not off yet: as they were, where they were hit)
    const held = cur && !cur.off ? cur : null;
    if (f) {
      x = f.x; y = f.y; z = f.z;
    } else if (held) {
      x = held.x; y = ne.drawn.y; z = held.z;
    } else if (ne.blend) {
      const p = gm.predict.readAt(n, NPC_XYZ, time, gm.npcRead);
      const b = ne.blend;
      x = p.x + b.x; y = p.y + b.y; z = p.z + b.z;
      // eased out quickly; dropped once it's gone, and `Predict`'s own easing of the same jump too
      const k = Math.exp(-dt / 0.07);
      b.x *= k; b.y *= k; b.z *= k; b.age += dt;
      if (b.age > 0.4 && Math.abs(b.x) + Math.abs(b.y) + Math.abs(b.z) < 0.01) ne.blend = null;
    } else {
      x = gm.predict.value(n, "x"); y = gm.predict.value(n, "y"); z = gm.predict.value(n, "z");
    }
    ne.drawn.x = x; ne.drawn.y = y; ne.drawn.z = z;
    const far = (x - gm.rig.focus.x) ** 2 + (z - gm.rig.focus.z) ** 2 > 110 * 110;
    // (ours spins as the server's does)
    if (f) ne.yaw += 9 * dt;
    else if (!held) ne.yaw += wrapAngle(n.yaw - ne.yaw) * Math.min(1, dt * 10);
    const vx = f ? f.vx : held ? 0 : n.vx, vy = f ? f.vy : held ? 0 : n.vy, vz = f ? f.vz : held ? 0 : n.vz;
    const pose: CharState["pose"] = n.state === NpcState.Hidden || far ? "hidden"
      : f ? "ragdoll" : held ? held.pose0 : n.state === NpcState.Flying ? "ragdoll" : n.state === NpcState.KO ? "lying" : "move";
    ne.view.setLod(lodAt(gm, x, z));
    ne.view.update(dt, { x, y, z, yaw: ne.yaw, speed: Math.hypot(vx, vz), vy, pose, aiming: false, vx, vz, panic: n.state === NpcState.Flee });
  }
}
