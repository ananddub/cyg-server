// Players and the gull: simulated bodies, drawing, labels, state drawing.
import { encodeWorld } from "../net/PredictWasm.ts";
import { sid } from "../net/wire.ts";
import { CAR_TYPES, GRENADE_CHARGE_STEPS, INTERP_DELAY_MS, Mode, PLAYER_MAX_HP, PlayerStatus, RoundPhase, TICK_RATE, TRAIN_ROOF, Weapon } from "../shared/constants.js";
import { CITY, groundHeight, rayPrism, segmentClear } from "../shared/map.js";
import { RACCOON_TOP } from "../shared/hitscan.js";
import { SIM_FIELDS } from "../shared/schema.js";
import { EV_DAZE, EV_WALL, localToWorld, wrapAngle, type PlayerSim } from "../shared/kinematics.js";
import { TRAIN_SLOTS, trainCarPose, trainPointWorld } from "../shared/train.js";
import { instance } from "./assets.js";
import { sfx } from "./Sfx.js";
import { type CharState } from "./views/CharacterView.js";
import { GullView } from "./views/GullView.js";
import type { Game } from "./Game.js";
import { BARE_WORLD, CLIMB_GLIDE_MS, Discrete, PlayerEntry, TRAIN_BLEND_S, TRAIN_HIT_GRACE } from "./gameTypes.js";

/** Where a remote player stands in the physics view (what the server's rewind sees). */
export function physPlayer(gm: Game, pe: PlayerEntry, reckonTime: number): { x: number; y: number; z: number } | null {
  const d = pe.tl.at(gm.remoteTime) ?? pe.p;
  const p = pe.p;
  // in a car or a trash can: that's what gets hit; down the sewer, nothing can
  if (d.mode === Mode.Driving || d.mode === Mode.Hidden || d.mode === Mode.Sewer) return null;
  if (d.mode === Mode.Train) {
    // train riders: (lx, U) on the timetable train, at the instant the server rewinds to
    const w = trainPointWorld(d.veh, reckonTime, gm.phys.value(p, "lx"), gm.phys.value(p, "lz"), { x: 0, z: 0 });
    return { x: w.x, y: gm.phys.value(p, "y"), z: w.z };
  }
  if (d.mode === Mode.Roof) {
    const ce = gm.cars.get(d.veh);
    if (!ce) return null;
    const pl = { x: gm.phys.value(ce.car, "x"), z: gm.phys.value(ce.car, "z"), yaw: gm.phys.value(ce.car, "yaw") };
    const w = localToWorld(pl, gm.phys.value(p, "lx"), gm.phys.value(p, "lz"), { x: 0, z: 0 });
    return { x: w.x, y: gm.phys.value(p, "y"), z: w.z };
  }
  const r = gm.phys.pose(p, POS_FIELDS, posRead);
  return { x: r.x, y: r.y, z: r.z };
}

const POS_FIELDS = ["x", "y", "z"] as const;
const posRead = { x: 0, y: 0, z: 0 };

export function renderPlayers(gm: Game, dt: number) {
  const now = performance.now();
  for (let slot = 0; slot < TRAIN_SLOTS; slot++) trainCarPose(slot, gm.renderNow, gm.sightTrains[slot]);
  for (const [sid, pe] of gm.players) {
    const status = gm.room.state.roster.get(sid)?.status ?? PlayerStatus.Playing;
    // back in a round: the tombstone goes
    if (status === PlayerStatus.Playing && pe.tomb) {
      gm.fx.poof(pe.tomb.position.x, 0, pe.tomb.position.z);
      pe.tomb.destroy({ children: true });
      pe.tomb = null;
      pe.outAt = 0;
    }
    if (!pe.active) continue;
    const isMe = sid === gm.room.sessionId;
    // out of the round, flying about as a gull (its tombstone stays where its raccoon fell)
    const disc = isMe ? gm.me.state : (pe.tl.at(gm.remoteTime) ?? pe.p);
    if (disc.mode === Mode.Gull) { renderGull(gm, sid, pe, isMe, disc.veh, dt); continue; }
    if (pe.gull) pe.gull.root.visible = false;
    // waiting for the next round: not in the game at all
    if (status === PlayerStatus.Waiting) { pe.view.root.visible = false; pe.drawn = null; continue; }
    const st = renderState(gm, sid, pe);
    if (!isMe) remoteTrainHit(gm, pe, st, disc.mode, dt);
    // knocked out of the round: a moment to tumble, then *poof*, a tombstone
    if (status === PlayerStatus.Out) {
      const d = isMe ? gm.me.state : (pe.tl.at(gm.remoteTime) ?? pe.p);
      if (d.mode === Mode.Dead && !pe.outAt) pe.outAt = now;
      if (pe.outAt && now - pe.outAt > 2000) {
        if (!pe.tomb) {
          pe.tomb = instance("tombstone");
          // on the ground under them (a train or a car they fell from has moved on), RIP to the camera
          pe.tomb.position.set(st.x, groundHeight(st.x, st.z, st.y + 0.3), st.z);
          pe.tomb.rotation.set(0, (Math.random() - 0.5) * 0.5, 0);
          gm.view3d.root.addChild(pe.tomb);
          gm.fx.poof(st.x, st.y, st.z);
        }
        pe.view.root.visible = false;
        pe.drawn = st;
        continue;
      }
    }
    // someone else diving into a trash can, the moment it happens on our screen (ours is our own step's)
    const drawnMode = isMe ? gm.me.state.mode : (pe.tl.at(gm.remoteTime) ?? pe.p).mode;
    if (!isMe && drawnMode === Mode.Hidden && pe.drawnMode >= 0 && pe.drawnMode !== Mode.Hidden) {
      const veh = (pe.tl.at(gm.remoteTime) ?? pe.p).veh;
      if (CITY.bins[veh]) gm.bins.dive(veh);
    }
    // someone else landing dazed from a long fall: knocked down without being flung (on the
    // ground already), the moment it happens on our screen (ours is our own step's EV_DAZE)
    if (!isMe && drawnMode === Mode.Knocked && pe.drawnMode === Mode.Foot && st.pose === "lying" && !pe.trainHit) {
      pe.view.event("flatten");
      sfx.boing(st.x, st.z);
    }
    // someone else running up onto a wall (ours is our own step's EV_WALL)
    if (!isMe && drawnMode === Mode.Wall && pe.drawnMode === Mode.Foot) {
      pe.view.event("hop");
      sfx.claws(st.x, st.z);
    }
    pe.drawnMode = drawnMode;
    // winding up, it's the stink bomb in the paw (even with a gun out: G)
    const windup = st.windup ?? 0;
    pe.view.setWeapon(windup > 0 ? Weapon.Grenade : isMe ? gm.me.state.weapon : pe.p.weapon);
    pe.view.setLod(isMe ? 0 : lodAt(gm, st.x, st.z));
    pe.view.setCrown(sid === gm.champion);
    pe.view.update(dt, st);
    pe.drawn = st;
    if (windup > 0.05) pe.windup = windup;
    const c = windup > 0 ? pe.view.corkAt(gm.cork) : null;
    if (c) {
      pe.cork = { x: c.x, y: c.y, z: c.z };
      // stink wisping off its cork, more the further it's wound up
      if (Math.random() < dt * (4 + 10 * windup)) gm.fx.stinkWisp(c.x, c.y, c.z, windup);
    }
    // dust kicked up by sprinting feet (and lots more by a gallop with the zoomies)
    if (st.pose === "move" && st.speed > 6.5 && Math.random() < dt * (st.zoomies ? 22 : 10)) gm.fx.dustPuff(st.x, st.y, st.z, st.zoomies ? 3 : 2);
    if (!isMe) {
      if (pe.p.hp < pe.lastHp) pe.view.flash();
      const t = pe.tag, lying = st.pose === "lying";
      t.due = true; t.hidden = st.pose === "hidden"; t.gull = false;
      t.x = st.x; t.y = st.y; t.z = st.z; t.lift = lying ? 0.8 : 1.75; t.top = lying ? 0.5 : RACCOON_TOP;
      t.car = drawnMode === Mode.Driving ? (pe.tl.at(gm.remoteTime) ?? pe.p).veh : -1;
    }
    pe.lastHp = pe.p.hp;
  }
}

/** A raccoon out of the round, as a gull: where its step has it, flapping, with what it carries. */
/**
 * Name tags and the wind-up meter, once the camera has moved gm frame: projected through
 * the last frame's camera, they'd trail what they label.
 */
export function placeLabels(gm: Game) {
  const w = gm.app.screen.width, h = gm.app.screen.height;
  for (const [sid, pe] of gm.players) {
    const t = pe.tag;
    if (!t.due) continue;
    t.due = false;
    const s = t.hidden ? null : gm.view3d.worldToScreen(gm.tmp.set(t.x, t.y + t.lift, t.z), gm.screen);
    const onScreen = !!s && s.x > -100 && s.y > -100 && s.x < w + 100 && s.y < h + 100;
    const seen = onScreen && (t.gull ? lineOfSight(gm, t.x, t.y + t.top, t.z, -1) : inSight(gm, t.x, t.y, t.z, t.top, t.car));
    // (no hearts on a gull: nothing hurts it)
    gm.hud.tag(sid, pe.p.name, t.gull ? PLAYER_MAX_HP : pe.p.hp, s ? { x: s.x, y: s.y } : null, seen);
  }
  const m = gm.meterAt;
  if (m.k > 0) {
    const at = gm.view3d.worldToScreen(gm.tmp.set(m.x, m.y, m.z), gm.screen);
    if (at) gm.hud.windup(m.k, at.x, at.y);
  } else gm.hud.windup(null);
}

export function renderGull(gm: Game, sid: string, pe: PlayerEntry, isMe: boolean, carry: number, dt: number) {
  pe.view.root.visible = false;
  const gv = (pe.gull ??= newGull(gm));
  gv.root.visible = true;
  const st = renderState(gm, sid, pe);
  const p = pe.p;
  const dazed = (isMe ? gm.me.state.timer : p.timer) > 0;
  gv.update(dt, { x: st.x, y: st.y, z: st.z, yaw: st.yaw, vx: st.vx ?? 0, vy: st.vy, vz: st.vz ?? 0, dazed, carry });
  st.pose = "air";
  pe.drawn = st;
  pe.drawnMode = Mode.Gull;
  // its wings whump past you
  const near = Math.hypot(st.x - gm.rig.focus.x, st.z - gm.rig.focus.z) < 14;
  if ((isMe || near) && performance.now() > gm.flapAt && (st.vy > 2 || Math.hypot(st.vx ?? 0, st.vz ?? 0) < 3)) {
    gm.flapAt = performance.now() + 380;
    sfx.flap(st.x, st.z, 2, Math.min(1, Math.max(0.3, st.vy / 6)));
  }
  if (!isMe) {
    const t = pe.tag;
    t.due = true; t.hidden = false; t.gull = true;
    t.x = st.x; t.y = st.y; t.z = st.z; t.lift = 0.75; t.top = 0.2; t.car = -1;
  }
}

export function newGull(gm: Game): GullView {
  const gv = new GullView();
  gm.view3d.root.addChild(gv.root);
  return gv;
}

/**
 * Is the camera's line to (x, y, z) clear: of the town (a wall, a roof, but not a building
 * drawn see-through), the cars (wrecks too) and the trains (`sightTrains`), as drawn? Not of
 * `car` (the one they're in), nor the one we drive.
 */
export function lineOfSight(gm: Game, x: number, y: number, z: number, car: number): boolean {
  const c = gm.view3d.camera.position;
  if (!segmentClear(c.x, c.y, c.z, x, y, z, gm.city.seeThrough)) return false;
  const len = Math.hypot(x - c.x, y - c.y, z - c.z);
  if (len < 1e-3) return true;
  const dx = (x - c.x) / len, dy = (y - c.y) / len, dz = (z - c.z) / len, b = gm.sightObb;
  const st = gm.me.state, ours = st.mode === Mode.Driving ? st.veh : -1;
  for (const e of gm.cars.values()) {
    if (!e.active || e.car.id === car || e.car.id === ours) continue;
    const type = CAR_TYPES[e.car.kind], p = e.pose;
    b.cx = p.x; b.cz = p.z; b.hx = type.halfW; b.hz = type.halfL; b.c = Math.cos(p.yaw); b.s = Math.sin(p.yaw);
    if (rayPrism(c.x, c.y, c.z, dx, dy, dz, len, b, p.y, p.y + type.roof) >= 0) return false;
  }
  for (const p of gm.sightTrains) {
    b.cx = p.x; b.cz = p.z; b.hx = p.halfW; b.hz = p.halfL; b.c = Math.cos(p.yaw); b.s = Math.sin(p.yaw);
    if (rayPrism(c.x, c.y, c.z, dx, dy, dz, len, b, 0, p.roof) >= 0) return false;
  }
  return true;
}

/**
 * Can we see someone standing at (x, y, z), `top` m tall: the top of their head or their
 * middle (`lineOfSight`)? Their name tag shows only then: one floating over a wall would
 * give away who's hiding behind it.
 */
export function inSight(gm: Game, x: number, y: number, z: number, top: number, car: number): boolean {
  return lineOfSight(gm, x, y + top - 0.1, z, car) || lineOfSight(gm, x, y + top * 0.5, z, car);
}

/**
 * Someone else run over by a train, the moment the train gets to them here. They're drawn
 * ~100 ms in the past and the train at the present, so the stream's knock would only show once
 * the train had gone through them. The hit is the shared step's own test, and a knocked body's
 * step reads no input, so we run their body ourselves from where we drew them (at renderNow, the
 * train's clock) until the stream has them back on their feet, or never knocks them: then we let go.
 */
export function remoteTrainHit(gm: Game, pe: PlayerEntry, st: CharState, mode: number, dt: number) {
  const DT = 1 / TICK_RATE;
  let h = pe.trainHit;
  if (!h) {
    const b = pe.trainBlend;
    if (b) {
      b.age += dt;
      const k = 1 - Math.min(1, b.age / TRAIN_BLEND_S);
      const e = k * k * (3 - 2 * k);
      st.x += b.x * e; st.y += b.y * e; st.z += b.z * e;
      if (b.age >= TRAIN_BLEND_S) pe.trainBlend = null;
    }
    if (mode !== Mode.Foot || st.y > TRAIN_ROOF - 0.3 || !pe.active) return;
    let near = false;
    for (let slot = 0; slot < TRAIN_SLOTS && !near; slot++) {
      const t = trainCarPose(slot, gm.renderNow, gm.trainPose);
      near = (t.x - st.x) ** 2 + (t.z - st.z) ** 2 < 100;
    }
    if (!near) return;
    // one step of their body as drawn, against the trains where they're drawn
    const s = {} as PlayerSim;
    for (const f of SIM_FIELDS) (s as any)[f] = (pe.p as any)[f];
    Object.assign(s, { x: st.x, y: st.y, z: st.z, vx: st.vx ?? 0, vy: st.vy, vz: st.vz ?? 0, yaw: st.yaw, mode: Mode.Foot, veh: -1, grounded: st.pose !== "air", timer: 0, charge: 0 });
    if (stepBody(gm, s, gm.renderNow) !== Mode.Knocked) return;
    h = pe.trainHit = { sim: s, prev: { x: st.x, y: st.y, z: st.z }, time: gm.renderNow, at: gm.renderNow, seen: false };
    pe.trainBlend = null;
    sfx.crash(st.x, st.z, true);
    sfx.boing(st.x, st.z);
    gm.fx.impact(st.x, 1, st.z, 40);
  }
  if (mode === Mode.Knocked || mode === Mode.Dead) h.seen = true;
  // knocked out by it: no getting up
  if (mode === Mode.Dead) h.sim.mode = Mode.Dead;
  const lost = !h.seen && gm.renderNow - h.at > INTERP_DELAY_MS + gm.room.clock.smoothedRtt() + TRAIN_HIT_GRACE;
  const up = h.seen && mode !== Mode.Knocked && mode !== Mode.Dead;
  // our body, stepped just past the present (the train's clock), drawn between its last two steps
  let steps = 0;
  while (h.time < gm.renderNow && steps++ < 10) {
    const s = h.sim;
    h.prev.x = s.x; h.prev.y = s.y; h.prev.z = s.z;
    h.time += DT * 1000;
    stepBody(gm, s, h.time);
  }
  const a = Math.max(0, Math.min(1, 1 - (h.time - gm.renderNow) / (DT * 1000)));
  const s = h.sim;
  const x = h.prev.x + (s.x - h.prev.x) * a, y = h.prev.y + (s.y - h.prev.y) * a, z = h.prev.z + (s.z - h.prev.z) * a;
  if (lost || up || !pe.active) {
    // back to the stream, from here (a jump of more than a few metres is a teleport: no glide)
    const dx = x - st.x, dy = y - st.y, dz = z - st.z;
    pe.trainBlend = dx * dx + dy * dy + dz * dz < 16 ? { x: dx, y: dy, z: dz, age: 0 } : null;
    pe.trainHit = null;
    if (pe.trainBlend) { st.x = x; st.y = y; st.z = z; }
    return;
  }
  const speed = Math.hypot(s.vx, s.vz);
  st.x = x; st.y = y; st.z = z; st.yaw = s.yaw;
  st.vx = s.vx; st.vz = s.vz; st.vy = s.vy; st.speed = speed;
  st.pose = s.mode === Mode.Knocked || s.mode === Mode.Dead ? (s.grounded && speed < 2 ? "lying" : "ragdoll") : s.grounded ? "move" : "air";
  st.aiming = false; st.windup = 0; st.ride = false;
}

/** Where a player is drawn: riders are rebuilt from their platform's drawn pose. */
export function renderState(gm: Game, sid: string, pe: PlayerEntry): CharState {
  const p = pe.p;
  const isMe = sid === gm.room.sessionId;
  const st = gm.me.state;
  // discrete state on the same timeline as the body: our prediction, or the remote's history
  const d: Discrete = isMe ? st : (pe.tl.at(gm.remoteTime) ?? p);
  const mode = d.mode;
  const raw = isMe && gm.rawSelf;
  const v = (f: "x" | "y" | "z" | "lx" | "ly" | "lz" | "yaw" | "lyaw" | "vx" | "vz") => (raw ? (st as any)[f] as number : gm.predict.value(p, f));
  let x = v("x"), y = v("y"), z = v("z"), yaw = v("yaw");
  const speed = Math.hypot(v("vx"), v("vz"));
  /** The yaw of the roof they're on, as drawn (null: not on one). */
  let platYaw: number | null = null;
  if (mode === Mode.Train) {
    // On the train drawn at renderNow, at the rider's (lx, U): U runs on continuously from
    // car to car, so a rider crossing a coupling interpolates straight across it.
    const w = trainPointWorld(d.veh, gm.renderNow, v("lx"), v("lz"), { x: 0, z: 0 });
    x = w.x; z = w.z; y = v("ly");
    platYaw = trainCarPose(d.veh, gm.renderNow, gm.trainPose).yaw;
    // Facing: the world yaw (lyaw jumps when the car changes). A remote rider's is sampled
    // at remoteTime while the train is drawn at renderNow: add the turn the car made since.
    if (!isMe) {
      const then = trainCarPose(d.veh, gm.remoteTime, gm.trainPose).yaw;
      yaw += wrapAngle(platYaw - then);
    }
  } else if (mode === Mode.Roof) {
    const ce = gm.cars.get(d.veh);
    if (ce) {
      const pl = ce.pose;
      const w = localToWorld(pl, v("lx"), v("lz"), { x: 0, z: 0 });
      x = w.x; z = w.z; y = pl.y + v("ly");
      yaw = pl.yaw + v("lyaw");
      platYaw = pl.yaw;
    }
  }
  // Just got up there (a climb puts you straight onto a car's or a train's roof, or up onto a
  // ledge): measure, once, how far below and beside it we drew them last frame, in the roof's
  // frame so it rides along (a ledge's is the world's)...
  const was = pe.drawn;
  const plat = platYaw !== null;
  const fy = platYaw ?? 0;
  const c = Math.cos(fy), s = Math.sin(fy);
  const ontoRoof = plat && pe.drawnMode !== Mode.Roof && pe.drawnMode !== Mode.Train;
  // (a ledge: on foot, airborne last frame and standing now, well above where we were drawn;
  // or on a wall last frame, and climbed over its top)
  const ontoLedge = !plat && !pe.lift && mode === Mode.Foot && d.grounded && !!was
    && ((was.pose === "air" && y - was.y > 0.5) || (was.pose === "wall" && y - was.y > 0.3));
  if (was && pe.liftFrom !== was && (ontoRoof || ontoLedge)) {
    pe.liftFrom = was;
    const dx = was.x - x, dy = was.y - y, dz = was.z - z;
    // (not from far away: a teleport, or back in the round)
    pe.lift = dx * dx + dy * dy + dz * dz < 16
      ? { x: dx * c - dz * s, y: dy, z: dx * s + dz * c, at: gm.renderNow, ms: CLIMB_GLIDE_MS + Math.max(0, -dy - 1) * 40, plat }
      : null;
  }
  // (off the roof mid-scramble, or onto one from a ledge's: drop it)
  if (pe.lift && pe.lift.plat !== plat) pe.lift = null;
  // ...and scramble up from there: up first (carrying on from the jump, slowing as we top
  // out), then in over the rim
  if (pe.lift) {
    const t = Math.max(0, (gm.renderNow - pe.lift.at) / pe.lift.ms);
    if (t >= 1) pe.lift = null;
    else {
      const h = Math.max(0, (t - 0.25) / 0.75);
      const up = (1 - t) ** 2, over = 1 - h * h * (3 - 2 * h);
      const lx = pe.lift.x * over, lz = pe.lift.z * over;
      x += lx * c + lz * s; z += -lx * s + lz * c;
      y += pe.lift.y * up;
    }
  }
  let pose: CharState["pose"] = "move";
  // on a wall: how fast up it and along it (to the right, facing it), for the crawl
  let wallUp = 0, wallSide = 0;
  if (mode === Mode.Wall) {
    pose = "wall";
    const ly = v("lyaw");
    wallUp = isMe ? st.vy : gm.predict.value(p, "vy");
    wallSide = v("vx") * Math.cos(ly) - v("vz") * Math.sin(ly);
  } else if (mode === Mode.Driving || mode === Mode.Hidden || mode === Mode.Sewer || mode === Mode.Gull) pose = "hidden";
  else if (mode === Mode.Knocked || mode === Mode.Dead) pose = d.grounded && speed < 2 ? "lying" : "ragdoll";
  else if (!d.grounded) pose = "air";
  const weapon = isMe ? st.weapon : p.weapon;
  // the zoomies (a coffee): galloping on all fours, the gun tucked away until a shot
  const zoomies = (isMe ? st.zoomies : p.zoomies) > 0;
  // winding up a stink bomb: ours as predicted, theirs on the timeline their body is drawn at
  const charge = raw ? st.charge : gm.predict.value(p, "charge");
  const windup = pose === "move" || pose === "air" ? Math.max(0, Math.min(1, charge / GRENADE_CHARGE_STEPS)) : 0;
  // (on a wall the paws are busy holding on: no gun out)
  const aiming = mode !== Mode.Wall && ((weapon !== Weapon.Fists && !zoomies) || (isMe && gm.controls.fire(mode === Mode.Driving)) || windup > 0);
  if (isMe && aiming && mode !== Mode.Driving) yaw = gm.aimYaw;
  // riding: what the platform under us is doing (for the surf sway)
  const ride = mode === Mode.Roof || mode === Mode.Train;
  let platAx = 0, platAz = 0, platSpeed = 0;
  if (mode === Mode.Train) {
    const a = gm.trains.accel(d.veh, gm.renderNow, gm.accTmp);
    platAx = a.x; platAz = a.z;
    const tp = trainCarPose(d.veh, gm.renderNow, gm.trainPose);
    platSpeed = Math.hypot(tp.vx, tp.vz);
  } else if (mode === Mode.Roof) {
    const ce = gm.cars.get(d.veh);
    if (ce) { platAx = ce.ax; platAz = ce.az; platSpeed = Math.hypot(ce.pose.vx, ce.pose.vz); }
  }
  const round = gm.room.state.round;
  return {
    x, y, z, yaw, speed, vy: isMe ? st.vy : gm.predict.value(p, "vy"), pose, aiming,
    vx: v("vx"), vz: v("vz"), ride, platAx, platAz, platSpeed, zoomies, windup, wallUp, wallSide,
    dance: round.phase === RoundPhase.Victory && round.winner === sid,
  };
}

/** One step of a body that isn't ours (nobody's input, the bare town) by the Rust step in wasm, at server time `time`. Returns its mode. */
export function stepBody(gm: Game, s: PlayerSim, time: number): number {
  const vals = gm.stepper.pack(s);
  gm.stepper.step(vals, gm.noInput, encodeWorld({ ...BARE_WORLD, server_time: time }));
  gm.stepper.unpack(vals, s);
  return s.mode;
}

/** How much animation a character gets: full near the camera, less further out. */
export function lodAt(gm: Game, x: number, z: number) {
  const d2 = (x - gm.rig.focus.x) ** 2 + (z - gm.rig.focus.z) ** 2;
  return d2 < 35 * 35 ? 0 : d2 < 70 * 70 ? 1 : 2;
}
