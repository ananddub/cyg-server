// Binding the synced state and the server's messages to the game.
import { HOLE_EVENTS, opt, ROUND_EVENTS, sid } from "../net/wire.ts";
import { CAR_GARBAGE, Mode, NpcState, PICKUP_FOOD, PICKUP_ZOOMIES, WEAPONS } from "../shared/constants.js";
import { MANHOLES } from "../shared/sewer.js";
import { CITY } from "../shared/map.js";
import { AIM_Q, newPellet, pelletDir, tracePellet } from "../shared/hitscan.js";
import { type Car, type Npc, type Player, type PlayerInfo } from "../shared/schema.js";
import { find, instance } from "./assets.js";
import { ICON_NAMES, type IconName } from "./icons.js";
import { HeldTimeline } from "./net/HeldTimeline.js";
import { sfx } from "./Sfx.js";
import { CarView } from "./views/CarView.js";
import { CharacterView } from "./views/CharacterView.js";
import { humanLook, raccoonLook } from "./views/looks.js";
import type { Game } from "./Game.js";
import { CarEntry, Discrete, FLIGHT_WAIT, FOODS, KILL_VERBS, NpcFlight, PICKUP_MODELS, PICKUP_SCALES, causeIcon } from "./gameTypes.js";
import { drawnTargets, pelletFx } from "./aim.js";
import { bang } from "./npcs.js";

export function bindState(gm: Game) {
  const room = gm.room;
  const cb = room.cb;
  const serverTime = () => room.clock.lastServerTime();

  // Players, cars and townsfolk come and go as they enter and leave our view (the server's
  // interest management). Their views are pooled by key: leaving hides one, coming back
  // re-binds it to the (possibly new) synced instance, with fresh listeners and history.
  cb.onAdd("players", (p: Player, sid: string) => {
    let pe = gm.players.get(sid);
    if (!pe) {
      const view = new CharacterView(raccoonLook(p.look), { unique: true });
      gm.view3d.root.addChild(view.root);
      pe = { p, view, lastHp: p.hp, drawn: null, tl: new HeldTimeline<Discrete>(), active: true, off: [], outAt: 0, tomb: null, drawnMode: -1, windup: 0, cork: null, lift: null, liftFrom: null, gull: null, trainHit: null, trainBlend: null,
        tag: { due: false, hidden: false, gull: false, x: 0, y: 0, z: 0, lift: 0, top: 0, car: -1 } };
      gm.players.set(sid, pe);
    }
    const e = pe;
    e.p = p;
    e.active = true;
    e.lastHp = p.hp;
    e.drawn = null;
    e.drawnMode = -1;
    e.tl = new HeldTimeline<Discrete>();
    const record = () => e.tl.push(serverTime(), { mode: p.mode, veh: p.veh, grounded: p.grounded });
    record();
    e.off.push(cb.listen(p, "mode", record), cb.listen(p, "veh", record), cb.listen(p, "grounded", record));
    if (sid === room.sessionId) {
      e.off.push(cb.listen(p, "hp", (hp: number, prev: number) => {
        if (prev === undefined) return;
        if (hp < prev) {
          gm.hud.hurt();
          sfx.hurt();
          gm.shake(0.25);
          e.view.flash();
        } else if (hp > prev && p.mode !== Mode.Dead && p.life === gm.lastLife) {
          // a snack (or a kill) healed us (not a respawn: that comes with a new life)
          const s = gm.view3d.worldToScreen(gm.tmp.set(gm.lastDrawn.x, gm.lastDrawn.y + 2, gm.lastDrawn.z), gm.screen);
          if (s) gm.hud.popup([{ icon: "food" }, `+${hp - prev}`], s.x, s.y, 0x7cff6b);
        }
      }));
    }
  });
  cb.onRemove("players", (_p: Player, sid: string) => {
    const e = gm.players.get(sid);
    if (!e) return;
    e.active = false;
    for (const off of e.off.splice(0)) off();
    e.view.root.visible = false;
    if (e.gull) e.gull.root.visible = false;
  });
  // gone from the room for good
  cb.onRemove("roster", (_info: PlayerInfo, sid: string) => {
    const e = gm.players.get(sid);
    if (!e) return;
    for (const off of e.off.splice(0)) off();
    e.view.destroy();
    e.gull?.destroy();
    e.tomb?.destroy({ children: true });
    gm.players.delete(sid);
  });

  cb.onAdd("cars", (car: Car, key: string) => {
    const old = gm.cars.get(car.id);
    if (old) {
      // back in view: possibly repaired and repainted since
      for (const off of old.off.splice(0)) off();
      old.view.destroy();
    }
    const view = new CarView(car.kind, car.paint);
    gm.view3d.root.addChild(view.root);
    const driver = new HeldTimeline<string>();
    driver.push(serverTime(), car.driver);
    const e: CarEntry = {
      car, view, ox: 0, oz: 0, oyaw: 0, mine: false, lead: 0, leadS: 0, leading: false, lvx: 0, lvz: 0, key, driver,
      pose: { x: car.x, y: car.y, z: car.z, yaw: car.yaw, vx: 0, vz: 0 }, active: true, off: [],
      ax: 0, az: 0, pvx: 0, pvz: 0,
    };
    gm.cars.set(car.id, e);
    e.off.push(cb.listen(car, "driver", (d: string) => driver.push(serverTime(), d)));
    e.off.push(cb.listen(car, "state", (st: number, prev: number) => {
      if (prev === 2 && st === 0) {
        // a respawned wreck: brand-new paint job
        e.view.destroy();
        e.view = new CarView(car.kind, car.paint);
        gm.view3d.root.addChild(e.view.root);
      }
    }));
  });
  cb.onRemove("cars", (car: Car) => {
    const e = gm.cars.get(car.id);
    if (!e) return;
    e.active = false;
    for (const off of e.off.splice(0)) off();
    e.view.root.visible = false;
  });

  cb.onAdd("npcs", (npc: Npc, key: string) => {
    const ne = gm.npcs.get(key);
    if (ne) {
      ne.npc = npc;
      ne.active = true;
      ne.yaw = npc.yaw;
      ne.lastState = npc.state;
      ne.drawn.x = npc.x; ne.drawn.y = npc.y; ne.drawn.z = npc.z;
      ne.flight = null; ne.blend = null;
      return;
    }
    const view = new CharacterView(humanLook(npc.look));
    gm.view3d.root.addChild(view.root);
    gm.npcs.set(key, { npc, view, yaw: npc.yaw, lastState: npc.state, drawn: { x: npc.x, y: npc.y, z: npc.z }, active: true, flight: null, blend: null });
  });
  cb.onRemove("npcs", (_npc: Npc, key: string) => {
    const ne = gm.npcs.get(key);
    if (!ne) return;
    ne.active = false;
    ne.flight = null; ne.blend = null;
    ne.view.root.visible = false;
  });

  cb.onAdd("pickups", (pk, key: string) => {
    // each can turned its own way, the same for everyone (loose loot, lying about, has no can)
    const spin = Math.abs(pk.x * 7.3 + pk.z * 3.1);
    const can = pk.loose ? null : instance("loot_can");
    if (can) {
      can.position.set(pk.x, pk.y, pk.z);
      can.rotation.set(0, spin % 6.28, 0);
      gm.view3d.root.addChild(can);
    }
    const food = pk.kind === PICKUP_FOOD, coffee = pk.kind === PICKUP_ZOOMIES;
    const item = instance(food ? FOODS[Math.floor(spin) % FOODS.length] : coffee ? "coffee" : PICKUP_MODELS[pk.kind], { castShadow: !!pk.loose });
    item.scale.set(food || coffee ? 1.6 : PICKUP_SCALES[pk.kind]);
    gm.view3d.root.addChild(item);
    gm.pickups.set(key, { can, item, key, lid: can ? find(can, "lid") : null, open: 0, fly: null });
  });
  // loose loot is had once (or goes): gone for good
  cb.onRemove("pickups", (_pk, key: string) => {
    const e = gm.pickups.get(key);
    if (!e) return;
    e.item.destroy({ children: true });
    e.can?.destroy({ children: true });
    gm.pickups.delete(key);
  });

  // Manhole lids off (someone climbed out): one off when we came just lies there; another flies off.
  // Back on, it slides back over the hole.
  let arriving = true;
  cb.onAdd("manholes", (fall: number, key: string) => {
    gm.sewer.open(Number(key), (fall / 256) * Math.PI * 2, !arriving);
    if (!arriving) {
      const m = MANHOLES[Number(key)];
      if (m) sfx.manholeClank(m.x, m.z, 1);
    }
  });
  arriving = false;
  cb.onRemove("manholes", (_fall: number, key: string) => {
    gm.sewer.close(Number(key));
    const m = MANHOLES[Number(key)];
    if (m) sfx.manholeClank(m.x, m.z, 0.4);
  });

  // Lamp posts down: one already down when we came just lies there; another falls once the car
  // that hit it gets there, as we draw it (ours already fell: gm settles it). A new round
  // stands them all back up.
  let joining = true;
  cb.onAdd("poles", (fall: number, key: string) => {
    const i = Number(key);
    gm.poleKnocks.confirm(i);
    gm.poles.fall(i, fall, joining ? "lying" : "seen");
  });
  joining = false;
  cb.onRemove("poles", (_fall: number, key: string) => gm.poles.stand(Number(key)));
}

export function bindMessages(gm: Game) {
  const room = gm.room;
  // someone else's shot: only its aim comes (origin in cm, yaw and pitch in 1/AIM_Q rad), and
  // its pellets are traced here, the same pattern the server traced, against the town and
  // everyone as we see them (what they hit is the server's say, and arrives as state)
  const shotDir = { yaw: 0, pitch: 0 }, shotPel = newPellet();
  room.onMessage("Shot", (m) => {
    const { weapon: w, ox: cx, oy: cy, oz: cz, yaw: qy, pitch: qp } = m;
    const s = sid(m.s);
    const x = cx / 100, y = cy / 100, z = cz / 100, yaw = qy / AIM_Q, pitch = qp / AIM_Q;
    const pe = gm.players.get(s);
    let mx = x, my = y, mz = z;
    if (pe && pe.drawn) {
      const at = pe.view.muzzle(pe.drawn);
      mx = at.x; my = at.y; mz = at.z;
      pe.view.recoil();
    }
    const targets = drawnTargets(gm, s, pe?.p.mode === Mode.Driving ? pe.p.veh : -1);
    for (let k = 0; k < WEAPONS[w].pellets; k++) {
      pelletDir(yaw, pitch, w, k, shotDir);
      const p = tracePellet(x, y, z, shotDir.yaw, shotDir.pitch, WEAPONS[w].range, targets, shotPel);
      // (from the drawn muzzle)
      pelletFx(gm, { x: mx, y: my, z: mz }, p.x, p.y, p.z, w, p.target >= 0 || p.bin >= 0 || p.t < WEAPONS[w].range - 1e-3);
    }
    gm.fx.muzzle(mx, my, mz, Math.sin(yaw), Math.cos(yaw), w);
    sfx.shot(w, x, z);
  });
  room.onMessage("Punch", (m) => {
    const pe = gm.players.get(sid(m.s));
    if (pe) { pe.view.punch(); sfx.punch(pe.p.x, pe.p.z); }
  });
  room.onMessage("Boom", (m) => {
    // a car going up is a fireball; a stink bomb is a big green cloud
    if (m.car) { gm.fx.explosion(m.x, m.y, m.z, m.r); sfx.boom(m.x, m.z); }
    else { gm.fx.stink(m.x, m.y, m.z, m.r); sfx.stinkBoom(m.x, m.z); }
    const d = Math.hypot(m.x - gm.rig.focus.x, m.z - gm.rig.focus.z);
    gm.shake(Math.max(0, 1 - d / 45) * 0.9);
  });
  room.onMessage("Splat", (w) => {
    // (-1: none)
    const m = { ...w, n: w.n >= 0 ? String(w.n) : undefined, s: w.s >= 0 ? String(w.s) : undefined, c: opt(w.c) };
    // our own car's: the bang went off when our step predicted it
    if (m.n && gm.runOvers.confirm(m.n) > 0) return;
    // anyone else's car: they take off, with the bang, as that car (drawn a moment in the past
    // here) gets to them, and their flight catches up with the present (see `NpcFlight`)
    const ne = m.n ? gm.npcs.get(m.n) : undefined;
    if (ne?.active && !ne.flight && m.l?.length === 6 && m.t !== undefined) {
      const [x, y, z, vx, vy, vz] = m.l;
      ne.flight = {
        x, y, z, vx, vy, vz, t0: m.t, t: m.t, off: false, lag: 0, mine: false, born: performance.now(),
        wait: m.c !== undefined ? { car: m.c, until: performance.now() + FLIGHT_WAIT } : null,
        pose0: ne.npc.state === NpcState.KO ? "lying" : "move",
      };
      ne.blend = null;
      return;
    }
    gm.fx.hitPuff(m.x, m.y, m.z);
    gm.fx.pancake(m.x, m.y, m.z);
    sfx.boing(m.x, m.z);
    // flat as a pancake (then boing back)
    if (m.s) gm.players.get(m.s)?.view.event("flatten");
    if (m.n) gm.npcs.get(m.n)?.view.event("flatten");
  });
  room.onMessage("Crash", (m) => {
    gm.fx.impact(m.x, 0.8, m.z, m.big ? 30 : 12);
    sfx.crash(m.x, m.z, !!m.big);
  });
  room.onMessage("Honk", (m) => {
    const e = gm.cars.get(m.id);
    if (e) { sfx.honk(e.pose.x, e.pose.z, e.car.kind === CAR_GARBAGE); e.view.honk(); }
  });
  room.onMessage("Kill", (m) => {
    const icon = { icon: causeIcon(m.weapon, opt(m.car)) };
    const how = KILL_VERBS[m.weapon] ?? "got wrecked";
    gm.hud.addFeed(m.killer ? [m.killer, icon, m.victim] : [icon, `${m.victim} ${how}`]);
    if (sid(m.vs) === room.sessionId) gm.killerName = m.killer;
  });
  // someone is out of the round, finishing `p`-th with `n` left
  room.onMessage("Out", (m) => {
    if (sid(m.s) === room.sessionId) {
      gm.myPlace = m.place;
      gm.outAt = performance.now();
      sfx.sadTrombone();
    } else {
      const name = room.state.roster.get(sid(m.s))?.name ?? "someone";
      gm.hud.addFeed([{ icon: "tombstone" }, `${name} is out · #${m.place} · ${m.alive} left`]);
    }
  });
  room.onMessage("Round", (m) => {
    const event = ROUND_EVENTS[m.event];
    const winner = sid(m.winner);
    if (event === "countdown") sfx.nextTune(); // every round gets the other tune
    if (event === "victory") {
      if (winner) gm.champion = winner;
      sfx.fanfare();
      const pe = winner ? gm.players.get(winner) : undefined;
      const at = pe?.drawn ?? gm.lastDrawn;
      gm.fx.confettiCannon(at.x, at.y, at.z);
      for (let k = 0; k < 4; k++) gm.fx.poof(at.x + (Math.random() - 0.5) * 3, at.y + 0.5, at.z + (Math.random() - 0.5) * 3);
      if (pe) { pe.view.event("taunt"); sfx.chitter(at.x, at.z); }
    }
  });
  room.onMessage("Taunt", (w) => {
    const m = { s: sid(w.s), c: opt(w.can), m: opt(w.manhole) };
    // from inside a trash can: the can rattles and chitters
    if (m.c !== undefined && CITY.bins[m.c]) {
      const b = CITY.bins[m.c];
      gm.bins.rattle(m.c);
      sfx.chitter(b.x, b.z);
      return;
    }
    // from down the sewer: the manhole over them rattles, and a chitter echoes up
    if (m.m !== undefined && MANHOLES[m.m]) {
      const h = MANHOLES[m.m];
      gm.sewer.rattle(m.m);
      sfx.manholeRattle(h.x, h.z);
      sfx.chitter(h.x, h.z);
      return;
    }
    const pe = gm.players.get(m.s);
    if (!pe?.active || !pe.drawn) return;
    // a gull: MINE!
    if (pe.p.mode === Mode.Gull) { gm.gullTaunt(pe); return; }
    pe.view.event("taunt");
    sfx.chitter(pe.drawn.x, pe.drawn.z);
  });
  // a trash can was hit (`b`: by whom): its lid flies off (that's the synced state's job), and
  // whoever hid in it (`s`) pops out
  room.onMessage("Bin", (w) => {
    const m = { ...w, s: sid(w.s), b: sid(w.b) };
    const b = CITY.bins[m.c];
    if (!b) return;
    // our own shot or slap already clanged it
    if (m.b !== room.sessionId) {
      gm.bins.hit(m.c, m.x, m.z);
      sfx.clang(b.x, b.z);
      gm.fx.impact(b.x - m.x * 0.4, b.top - 0.3, b.z - m.z * 0.4, 8);
    }
    if (!m.s) return;
    sfx.boing(b.x, b.z);
    gm.fx.poof(b.x, b.top - 0.4, b.z);
    const mine = m.s === room.sessionId;
    if (mine) gm.shake(0.5);
    const at = gm.view3d.worldToScreen(gm.tmp.set(b.x, b.top + 1.2, b.z), gm.screen);
    if (at) gm.hud.popup([{ icon: "bin" }, mine ? "FOUND YOU!" : "FOUND!"], at.x, at.y, 0xff5d8f);
  });
  // someone hopped out of a can (`y`: which way)
  room.onMessage("Unhide", (m) => {
    if (CITY.bins[m.c]) gm.bins.hop(m.c, m.y);
  });
  // a manhole: someone went down it (`in`), climbed out (`out`: the lid's flight is the state's),
  // scurried under it, or is down there out of breath (`cough`: coming up soon)
  room.onMessage("Manhole", (w) => {
    const m = { m: w.m, e: HOLE_EVENTS[w.e] ?? "rattle" };
    const h = MANHOLES[m.m];
    if (!h) return;
    if (m.e === "in") { gm.sewer.slide(m.m); sfx.sewerIn(h.x, h.z); }
    else if (m.e === "out") { sfx.sewerOut(h.x, h.z); gm.fx.dustPuff(h.x, 0.1, h.z, 10); }
    else if (m.e === "cough") { gm.sewer.rattle(m.m); sfx.cough(h.x, h.z); gm.fx.dustPuff(h.x, 0.1, h.z, 3); }
    else { gm.sewer.rattle(m.m); sfx.manholeRattle(h.x, h.z); }
  });
  // a gull let go of a dropping: we fall it ourselves, from where it was let go of
  room.onMessage("Poop", (m) => {
    const { x, y, z, vx, vy, vz } = m;
    const s = sid(m.s);
    const pe = gm.players.get(s);
    pe?.gull?.event("poop");
    // it falls the server's very path (so it lands where it does for everyone), drawn easing out
    // of the gull as drawn here (a moment behind, a metre or so off)
    const d = pe?.drawn;
    const from = d && Math.hypot(d.x - x / 100, d.z - z / 100) < 4 ? { x: d.x, y: d.y - 0.25, z: d.z } : null;
    gm.drops.add({ x: x / 100, y: y / 100, z: z / 100, vx: vx / 100, vy: vy / 100, vz: vz / 100 }, s, from);
    sfx.plop(x / 100, z / 100);
  });
  // a dropping got someone (`h`: it counts; or it slid off a fresh one)
  room.onMessage("Pooped", (w) => {
    const m = { ...w, v: sid(w.v), b: sid(w.b) };
    gm.drops.hit(m.b, m.x, m.y, m.z);
    gm.drops.stick(m.v);
    gm.fx.goo(m.x, m.y, m.z);
    sfx.splat(m.x, m.z);
    const me = room.sessionId;
    if (m.v === me && m.h) {
      gm.hud.goo();
      sfx.squawk(undefined, undefined, 2);
      gm.shake(0.15);
    }
    const at = gm.view3d.worldToScreen(gm.tmp.set(m.x, m.y + 0.8, m.z), gm.screen);
    if (at) {
      if (m.b === me) gm.hud.popup([{ icon: "splat" }, m.h ? "BULLSEYE!" : "SPLAT!"], at.x, at.y, 0xffffff);
      else if (m.v !== me) gm.hud.popup(["SPLAT!"], at.x, at.y, 0xf6f6ee);
    }
  });
  // a gull shooed (`b`: by whom): feathers everywhere
  room.onMessage("Shoo", (w) => {
    const m = { s: sid(w.s), b: sid(w.b) };
    const pe = gm.players.get(m.s);
    const d = pe?.drawn;
    if (!d) return;
    pe!.gull?.event("shoo");
    gm.fx.featherBurst(d.x, d.y, d.z, 24);
    sfx.squawk(d.x, d.z, 3, true);
    const at = gm.view3d.worldToScreen(gm.tmp.set(d.x, d.y + 0.6, d.z), gm.screen);
    if (at) gm.hud.popup([m.b === room.sessionId ? "SHOO!" : m.s === room.sessionId ? "HEY!" : "SHOO!"], at.x, at.y, 0xffffff);
    if (m.b === room.sessionId) sfx.hitMarker();
  });
  // someone out of the round hatched as a gull (out of their tombstone)
  room.onMessage("Gull", (w) => {
    const m = { ...w, s: sid(w.s) };
    gm.fx.featherBurst(m.x, m.y, m.z, 18);
    gm.fx.poof(m.x, Math.max(0, m.y - 1.2), m.z);
    sfx.squawk(m.x, m.z, 2);
    gm.players.get(m.s)?.gull?.event("hatch");
    // that's us: the first time each round, say what a gull can do
    if (m.s === room.sessionId && gm.gullRound !== room.state.round.number) {
      gm.gullRound = room.state.round.number;
      gm.gullBanner = performance.now() + 3200;
    }
  });
  // Garbage Day: the truck beeping as it lines up (the rest is `state.garbage`)
  room.onMessage("Garbage", (m) => {
    if (m.e === 0) { // (0: the truck beeps)
      const e = gm.cars.get(room.state.garbage.truck);
      if (e?.active) sfx.hydraulics(e.pose.x, e.pose.z);
    }
  });
  // we tried a can someone already hides in / someone tried ours
  room.onMessage("Taken", (m) => gm.knockKnock(m.c, "occupied!"));
  room.onMessage("Knock", (m) => gm.knockKnock(m.c, "knock knock!"));
  room.onMessage("Ko", (m) => {
    sfx.coin();
    const s = gm.view3d.worldToScreen(gm.tmp.set(m.x, 1.6, m.z), gm.screen);
    if (s) gm.hud.popup([{ icon: "star" }, `+${m.pts}`], s.x, s.y);
  });
  room.onMessage("Feed", (m) => {
    const icon = (ICON_NAMES as readonly string[]).includes(m.icon) ? (m.icon as IconName) : null;
    gm.hud.addFeed(icon ? [{ icon }, m.text] : [m.text]);
  });

  room.onDrop(() => { gm.link = "drop"; });
  room.onReconnect(() => {
    gm.link = "ok";
    // input seqs start over after a reconnect: throws still waiting can never be settled now
    for (const t of gm.pendingThrows) t.handle?.cancel();
    gm.pendingThrows.clear();
    gm.throws.clear();
  });
  room.onLeave(() => { gm.link = "left"; });
}
