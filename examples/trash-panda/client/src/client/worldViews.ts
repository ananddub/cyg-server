// Static-ish world views drawn each frame: sewer, garbage, pickups, poles, bushes, bins.
import { CAR_TYPES, GarbagePhase, Mode, POLE_R, SEWER_SPEED } from "../shared/constants.js";
import { circleObb } from "../shared/map.js";
import { type GameState } from "../shared/schema.js";
import { type Part } from "./icons.js";
import { sfx } from "./Sfx.js";
import { type CarAtPole } from "./world/PolesView.js";
import type { Game } from "./Game.js";
import { PICKUP_LIFT, PickupEntry } from "./gameTypes.js";

/** The manholes, and the sewer's map round us (or whoever we watch) while down there. */
export function renderSewer(gm: Game, dt: number, watching: boolean) {
  let under: { x: number; z: number; edge: number } | null = null;
  const st = gm.me.state;
  if (!watching && st.mode === Mode.Sewer) {
    const d = gm.players.get(gm.room.sessionId)?.drawn;
    under = { x: d?.x ?? st.x, z: d?.z ?? st.z, edge: st.veh };
    sfx.setSewer(true, Math.min(1, Math.abs(st.vx) / SEWER_SPEED));
  } else {
    sfx.setSewer(false);
    const tp = watching ? gm.players.get(gm.watching) : undefined;
    if (tp?.active && tp.p.mode === Mode.Sewer) under = { x: gm.predict.value(tp.p, "x"), z: gm.predict.value(tp.p, "z"), edge: tp.p.veh };
  }
  const fx = gm.rig.focus.x, fz = gm.rig.focus.z;
  gm.sewer.update(dt, under, (x, z) => (x - fx) ** 2 + (z - fz) ** 2 < 80 * 80);
}

/** Garbage Day: the golden dumpster (on the truck, coming down, padlocked, burst open), the truck's lift with it. */
export function renderGarbage(gm: Game, dt: number) {
  const g = gm.room.state.garbage;
  if (!g) return;
  const truck = gm.cars.get(g.truck);
  const socket = truck?.active && truck.view.root.visible ? truck.view.socket() : null;
  const lift = gm.garbageView.update(dt, g, gm.room.clock.serverNow(), socket);
  if (truck?.active) truck.view.setLift(lift);
  if (g.phase !== gm.garbagePhase) {
    const was = gm.garbagePhase;
    gm.garbagePhase = g.phase;
    if (g.phase === GarbagePhase.Coming && was === GarbagePhase.None) { sfx.garbageDay(); gm.garbageBanner = performance.now() + 3200; }
  }
}

export function renderPickups(gm: Game, dt: number) {
  const t = gm.elapsed;
  const now = gm.room.clock.serverNow();
  for (const [key, pe] of gm.pickups) {
    const pk = gm.room.state.pickups.get(key);
    if (!pk) continue;
    if (pk.loose) { renderLoose(gm, pe, pk, now, t, dt); continue; }
    const hidden = !pk.active || gm.pickupEvents.has(key);
    // a looted can stays, lid flung open, until it refills
    pe.item.visible = !hidden;
    if (pe.lid) {
      const want = hidden ? 1 : 0;
      if (pe.open !== want) {
        pe.open = want > pe.open ? Math.min(1, pe.open + dt * 6) : Math.max(0, pe.open - dt * 2);
        // flips open with a bounce, closes gently
        const k = pe.open, bounce = want ? Math.sin(k * Math.PI) * 0.25 : 0;
        pe.lid.rotation.set(-1.9 * k - bounce, 0, 0);
      }
    }
    if (hidden) continue;
    pe.item.position.set(pk.x, pk.y + 1.05 + (PICKUP_LIFT[pk.kind] ?? 0) + Math.sin(t * 3 + pk.x) * 0.12, pk.z);
    pe.item.rotation.set(0, t * 2, 0);
    if (Math.random() < dt * 1.5) gm.fx.sparkle(pk.x, pk.y + 0.4, pk.z);
  }
}

/**
 * Loose loot: in a gull's feet (it carries it, drawn by the gull: hidden here), flying (from where
 * we saw it set off, to where it lands at its `at`: a fountain out of the golden dumpster arcs up,
 * a gull's drop just falls), or lying on the street, bobbing like loot does, till it's taken.
 */
export function renderLoose(gm: Game, pe: PickupEntry, pk: { x: number; y: number; z: number; ox: number; oy: number; oz: number; at: number; carrier: string; active: boolean; kind: number }, now: number, t: number, dt: number) {
  const item = pe.item;
  if (pk.carrier || gm.pickupEvents.has(pe.key)) { item.visible = false; pe.fly = null; return; }
  item.visible = true;
  if (now < pk.at) {
    // setting off: from the gull's feet as drawn (if it was a gull's), else where the server says
    if (!pe.fly) {
      let from = { x: pk.ox, y: pk.oy, z: pk.oz };
      for (const q of gm.players.values()) {
        if (q.gull?.root.visible && q.drawn && Math.hypot(q.drawn.x - pk.ox, q.drawn.z - pk.oz) < 3) { from = { x: q.drawn.x, y: q.drawn.y - 0.4, z: q.drawn.z }; break; }
      }
      pe.fly = { t0: now, ...from };
    }
    const f = pe.fly, k = Math.max(0, Math.min(1, (now - f.t0) / Math.max(1, pk.at - f.t0)));
    // (an arc as high as the fountain needs; a drop from a gull falls, faster and faster)
    const arc = Math.max(0, 2.6 - (f.y - pk.y));
    const y = f.y + (pk.y - f.y) * (arc > 0 ? k : k * k) + arc * 4 * k * (1 - k);
    item.position.set(f.x + (pk.x - f.x) * k, y + 0.3, f.z + (pk.z - f.z) * k);
    item.rotation.set(t * 7, t * 5, 0);
    return;
  }
  if (pe.fly) {
    pe.fly = null;
    gm.fx.dustPuff(pk.x, pk.y, pk.z, 4);
    sfx.clink(pk.x, pk.z, 0.6);
  }
  item.position.set(pk.x, pk.y + 0.45 + Math.sin(t * 3 + pk.x) * 0.1, pk.z);
  item.rotation.set(0, t * 2, 0);
  if (pk.active && Math.random() < dt * 2.5) gm.fx.sparkle(pk.x, pk.y + 0.1, pk.z, 0xffe066);
}

/** Lamp posts falling over: someone else's knock waits for their car, as we draw it, to get to the post. */
export function renderPoles(gm: Game, dt: number) {
  gm.poles.update(dt, (x, z) => {
    let at: CarAtPole = null;
    for (const e of gm.cars.values()) {
      if (!e.active) continue;
      const t = CAR_TYPES[e.car.kind], p = e.pose;
      if (circleObb(x, z, POLE_R + 0.2, p.x, p.z, p.yaw, t.halfW, t.halfL)) return "touching";
      // within 12 m and closing on it at over 1 m/s
      const dx = x - p.x, dz = z - p.z, d2 = dx * dx + dz * dz;
      if (d2 < 144 && p.vx * dx + p.vz * dz > Math.sqrt(d2)) at = "closing";
    }
    return at;
  });
}

/**
 * Street furniture the cars we draw go through: knocked flying here, back on its spot later.
 * `hiding`: the can we (or whoever we watch) hide in; `me`: our raccoon as drawn.
 */
export function renderKnocks(gm: Game, dt: number, hiding: number, me: { x: number; y: number; z: number } | null) {
  const cars = gm.drawnCars;
  cars.length = 0;
  for (const e of gm.cars.values()) {
    if (e.active) cars.push({ kind: e.car.kind, x: e.pose.x, y: e.pose.y, z: e.pose.z, yaw: e.pose.yaw, vx: e.pose.vx, vz: e.pose.vz, mine: e.mine });
  }
  gm.knock.update(dt, cars, gm.me.state.mode === Mode.Foot ? me : null, hiding, gm.rig.focus);
  if (gm.knock.bumped > 0) gm.shake(gm.knock.bumped);
}

/** The bushes, shaken by whoever's drawn in them on foot and the cars (posed by `renderKnocks`). */
export function renderBushes(gm: Game, dt: number) {
  const ws = gm.walkers;
  ws.length = 0;
  for (const pe of gm.players.values()) {
    const d = pe.drawn;
    if (!pe.active || !d || !pe.view.root.visible || d.pose === "sit" || d.pose === "hidden" || d.pose === "wall") continue;
    ws.push({ x: d.x, y: d.y, z: d.z, vx: d.vx ?? Math.sin(d.yaw) * d.speed, vz: d.vz ?? Math.cos(d.yaw) * d.speed });
  }
  for (const ne of gm.npcs.values()) {
    if (ne.active && ne.view.root.visible) ws.push({ x: ne.drawn.x, y: ne.drawn.y, z: ne.drawn.z, vx: 0, vz: 0 });
  }
  gm.bushes.update(dt, ws, gm.drawnCars, gm.rig.focus);
}

/**
 * The trash cans: lids from the synced state, and a hider peeking out of ours (or our
 * target's). Returns the can that is (-1 for none).
 */
export function renderBins(gm: Game, dt: number, watching: boolean): number {
  let peek: { i: number; yaw: number } | null = null;
  if (!watching && gm.me.state.mode === Mode.Hidden) peek = { i: gm.me.state.veh, yaw: gm.aimYaw };
  else if (watching) {
    const tp = gm.players.get(gm.watching);
    if (tp?.active && tp.p.mode === Mode.Hidden) peek = { i: tp.p.veh, yaw: gm.predict.value(tp.p, "aim") };
  }
  const fx = gm.rig.focus.x, fz = gm.rig.focus.z;
  const cam = gm.view3d.camera.position;
  gm.bins.update(dt, gm.room.state.bins ?? null, peek, { x: cam.x, z: cam.z }, (x, z) => (x - fx) ** 2 + (z - fz) ** 2 < 90 * 90);
  return peek?.i ?? -1;
}

/**
 * The golden dumpster's marker over it (or at the screen's edge, pointing the way): how far, and
 * what it's doing. Shown from the moment the truck sets off until a little after it bursts.
 */
export function updateGarbageMarker(gm: Game, g: GameState["garbage"] | undefined, meX: number, meZ: number) {
  const now = gm.room.clock.serverNow();
  if (!g || g.phase === GarbagePhase.None || (g.phase === GarbagePhase.Open && now - g.at > 6000)) { gm.hud.setMarker(null); return; }
  const spot = gm.garbageView.spot;
  const x = spot?.x ?? g.x, y = (spot?.y ?? 1.4) + 1.2, z = spot?.z ?? g.z;
  const dist = Math.round(Math.hypot(x - meX, z - meZ));
  const left = Math.max(0, Math.ceil((g.at - now) / 1000));
  const parts: Part[] = g.phase === GarbagePhase.Coming ? [{ icon: "dumpster_gold" }, "golden dumpster", `${dist} m`]
    : g.phase === GarbagePhase.Lowering ? [{ icon: "dumpster_gold" }, "coming down!", `${dist} m`]
    : g.phase === GarbagePhase.Locked ? [{ icon: "dumpster_gold" }, `opens in ${left}`, `${dist} m`]
    : [{ icon: "dumpster_gold" }, "LOOT!"];
  // behind the camera worldToScreen has nothing: its mirror image through the camera, which setMarker flips back
  const ray = gm.rig.rayAt(gm.app.screen.width / 2, gm.app.screen.height / 2), o = ray.origin, f = ray.direction;
  const ahead = (x - o.x) * f.x + (y - o.y) * f.y + (z - o.z) * f.z > 0;
  const s = gm.view3d.worldToScreen(ahead ? gm.tmp.set(x, y, z) : gm.tmp.set(2 * o.x - x, 2 * o.y - y, 2 * o.z - z), gm.screen);
  if (!s) { gm.hud.setMarker(null); return; }
  gm.hud.setMarker(parts, s.x, s.y, ahead);
}
