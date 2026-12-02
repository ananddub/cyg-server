// Per-frame HUD update.
import { sid } from "../net/wire.ts";
import { Point } from "pixi.js";
import { AI_TRAFFIC, AOI_IN, AOI_OUT, BIN_REACH, CAR_TYPES, GarbagePhase, GRENADE_CHARGE_STEPS, INTERP_DELAY_MS, MANHOLE_REACH, Mode, NPC_COUNT, PARKED_CARS, PLAYER_RADIUS, PlayerStatus, RoundPhase, SEWER_AIR_MIN_S, SEWER_COUGH_S, TICK_RATE, TRAIN_CARS, Weapon, WEAPONS } from "../shared/constants.js";
import { MANHOLES, nearestManhole, sewerFlooded } from "../shared/sewer.js";
import { BIN_R, CITY, circleObb, nearestBin } from "../shared/map.js";
import { DRIVE_EYE_Y, EYE_Y, pelletDir } from "../shared/hitscan.js";
import { zoneDepth } from "../shared/zone.js";
import { airLeft, canDive } from "../shared/kinematics.js";
import { TRAIN_SLOTS, trainCarPose } from "../shared/train.js";
import { CAR_ICONS, type Part } from "./icons.js";
import { type PadButton } from "./padGlyphs.js";
import { sfx } from "./Sfx.js";
import { type CharState } from "./views/CharacterView.js";
import type { Game } from "./Game.js";
import { CarEntry, SEEN_MAX } from "./gameTypes.js";
import { updateGarbageMarker } from "./worldViews.js";

export function updateHud(gm: Game, dt: number, meS: CharState | null) {
  const st = gm.me.state;
  const p = gm.self;
  const roster = gm.room.state.roster;
  const round = gm.room.state.round;
  const myInfo = gm.myInfo();
  const spectating = gm.spectating;
  const target = spectating ? gm.players.get(gm.watching) : undefined;
  const targetInfo = spectating ? roster.get(gm.watching) : undefined;

  // the player panel: ours, or whoever we're watching (their gun and ammo are synced too), or as a gull, its droppings
  if (!spectating && st.mode === Mode.Gull) {
    const ready = st.cd === 0;
    const key = `g|${p.name}|${ready}|${st.veh}`;
    if (key !== gm.hudKey) {
      gm.hudKey = key;
      gm.hud.setGull(p.name, ready, st.veh);
    }
  } else if (target?.active && targetInfo) {
    const q = target.p;
    const key = `w|${targetInfo.name}|${q.hp}|${q.weapon}|${q.ammo1}|${q.ammo2}|${q.ammo3}|${q.ammo4}|${targetInfo.score}|${targetInfo.kills}`;
    if (key !== gm.hudKey) {
      gm.hudKey = key;
      gm.hud.setPlayer(targetInfo.name, q.hp, q.weapon, [q.ammo1, q.ammo2, q.ammo3, q.ammo4], targetInfo.score, targetInfo.kills);
    }
  } else {
    const score = myInfo?.score ?? 0, kills = myInfo?.kills ?? 0;
    const key = `${p.name}|${p.hp}|${st.weapon}|${st.ammo1}|${st.ammo2}|${st.ammo3}|${st.ammo4}|${score}|${kills}`;
    if (key !== gm.hudKey) {
      gm.hudKey = key;
      gm.hud.setPlayer(p.name, p.hp, st.weapon, [st.ammo1, st.ammo2, st.ammo3, st.ammo4], score, kills);
    }
  }
  // the zoomies' countdown beside the health bar, and the breath left for the sewer while it isn't full
  gm.hud.setZoomies(Math.ceil((target?.active && targetInfo ? target.p.zoomies : st.zoomies) / TICK_RATE));
  const air = airLeft(st), airLow = !spectating && st.mode === Mode.Sewer && air <= SEWER_COUGH_S;
  gm.hud.setAir(!spectating && st.stench > 0 && st.mode !== Mode.Dead && st.mode !== Mode.Gull ? Math.ceil(air) : null, airLow);
  gm.hud.setPing(gm.room.clock.rtt(), roster.size);
  const meX = meS?.x ?? st.x, meZ = meS?.z ?? st.z;

  // ---- the round
  const now = performance.now();
  const serverNow = gm.room.clock.serverNow();
  if (round.phase !== gm.lastPhase) {
    if (round.phase === RoundPhase.Live && gm.lastPhase === RoundPhase.Countdown) { gm.goUntil = now + 1400; sfx.go(); }
    gm.lastPhase = round.phase;
  }
  const secs = (ms: number) => {
    const s = Math.max(0, Math.ceil(ms / 1000));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  };
  let line: Part[] = [];
  switch (round.phase) {
    case RoundPhase.Warmup:
      line = roster.size < 2 ? [{ icon: "raccoon" }, "warm-up · waiting for another raccoon"] : [{ icon: "raccoon" }, "warm-up"];
      break;
    case RoundPhase.Countdown:
      line = [{ icon: "raccoon" }, `round ${round.number} · ${round.entrants} raccoons · GO in ${secs(round.goAt - serverNow)}`];
      break;
    case RoundPhase.Live: {
      const fumes = gm.zone.final ? "SUDDEN DEATH" : gm.zone.closing ? `fumes closing ${secs(gm.zone.left * 1000)}` : `fumes move in ${secs(gm.zone.left * 1000)}`;
      line = [{ icon: "raccoon" }, `${round.alive} left`, { icon: "skull" }, String(myInfo?.roundKills ?? 0), " ", fumes];
      break;
    }
    case RoundPhase.Victory:
      line = [{ icon: "crown" }, round.winner ? `${round.winnerName} wins round ${round.number}!` : `round ${round.number}: a draw`];
      break;
  }
  gm.hud.setRound(line);

  // in the fumes: the screen edges glow purple, and you cough
  const playing = !myInfo || myInfo.status === PlayerStatus.Playing;
  const depth = gm.zoneOn && playing && st.mode !== Mode.Dead ? zoneDepth(gm.zone, meX, meZ) : -1;
  gm.hud.setFog(depth > 0 ? Math.min(1, 0.45 + depth / 40) : 0);
  // in a trash can: the screen's edges go dark; down the sewer, dark and damp
  gm.hud.setHiding(!spectating && st.mode === Mode.Hidden);
  gm.hud.setSewer(!spectating && st.mode === Mode.Sewer);
  if ((depth > 0 || airLow) && Math.random() < dt * 0.9) sfx.cough();

  // big banner: connection trouble first, then the round, then being bonked
  const count = round.phase === RoundPhase.Countdown ? Math.ceil((round.goAt - serverNow) / 1000) : -1;
  if (count !== gm.lastCount) {
    if (count >= 1 && count <= 3) sfx.countdown(count);
    gm.lastCount = count;
  }
  const outRecently = myInfo?.status === PlayerStatus.Out && gm.outAt > 0 && now - gm.outAt < 4000;
  if (gm.link === "left") gm.hud.setBig("DISCONNECTED", "refresh the page to rejoin", "signal");
  else if (gm.link === "drop") gm.hud.setBig("RECONNECTING…", "hang tight", "signal");
  else if (round.phase === RoundPhase.Victory) {
    const mine = round.winner === gm.room.sessionId;
    // low: the scoreboard has the top half during the victory lap
    if (!round.winner) gm.hud.setBig("DRAW!", "the fumes got everyone", null, true);
    else gm.hud.setBig(mine ? "YOU WIN!" : `${round.winnerName} WINS!`, "WINNER WINNER, TRASH DINNER!", null, true);
  } else if (outRecently && st.mode !== Mode.Gull) {
    const by = gm.killerName ? ` · by ${gm.killerName}` : "";
    gm.hud.setBig(gm.killerName ? "BONKED!" : "FUMIGATED!", `#${gm.myPlace || myInfo?.place || "?"} of ${round.entrants}${by}`, "tombstone");
  } else if (now < gm.gullBanner) {
    gm.hud.setBig("YOU'RE A SEAGULL!", "poop on the living · snatch their loot · MINE!", "gull");
  } else if (now < gm.garbageBanner) {
    gm.hud.setBig("GARBAGE DAY!", "the truck's bringing the golden dumpster: follow the gold", "dumpster_gold");
  } else if (count >= 1 && count <= 3) gm.hud.setBig(String(count), "get ready…", null);
  else if (round.phase === RoundPhase.Countdown) gm.hud.setBig("GET READY", `round ${round.number} · last raccoon standing wins`, null);
  else if (now < gm.goUntil) gm.hud.setBig("SCAVENGE!", "last raccoon standing wins", "star");
  else if (!spectating && st.mode === Mode.Dead && round.phase === RoundPhase.Warmup) gm.hud.setBig("BONKED!", "respawning in a sec…", "raccoon_dizzy");
  else gm.hud.setBig("");

  // contextual hints, in the keys or the pad buttons of whichever was touched last
  const pad = gm.controls.device === "pad";
  /** A key, or on a pad its button. */
  const K = (key: string, button: PadButton): Part => (pad ? { pad: button } : { key });
  /** The mouse (aim and click), or on a pad a button. */
  const M = (button: PadButton): Part => (pad ? { pad: button } : { icon: "mouse" });
  let hint: Part[] = [];
  const fly: Part = pad ? { pad: "dup" } : { key: "V" };
  if (spectating) {
    const who = targetInfo?.name;
    const sw: Part[] = pad ? [{ pad: "lb" }, { pad: "rb" }] : [{ icon: "mouse" }, { key: "A" }, { key: "D" }];
    hint = who
      ? [{ icon: "eye" }, `spectating ${who}`, ...sw, "switch"]
      : [{ icon: "eye" }, "waiting for the next round"];
    if (myInfo?.status === PlayerStatus.Waiting && who) hint.push("· you're in the next round");
    // (watching instead of flying: V goes back to it)
    if (round.phase === RoundPhase.Live && myInfo && myInfo.status !== PlayerStatus.Playing && st.mode === Mode.Dead && who) hint.push(fly, "fly as a gull", { icon: "gull" });
  } else if (st.mode === Mode.Gull) {
    hint = st.veh >= 0
      ? [{ icon: "gull" }, "got it!", K("E", "y"), "let go of it", M("rt"), "poop", fly, "watch instead"]
      : [{ icon: "gull" }, M("rt"), "poop", K("E", "y"), "snatch loot", K("Space", "x"), K("Shift", "a"), "up · down", K("T", "b"), "MINE!", fly, "watch"];
  } else if (st.mode === Mode.Sewer) {
    hint = st.vx === 0
      ? [{ icon: "manhole" }, "in the sewer", ...(pad ? [{ pad: "ls" } as Part] : [{ key: "W" }, { key: "A" }, { key: "S" }, { key: "D" }] as Part[]), "scurry along a pipe", K("Space", "x"), "climb out here"]
      : st.ly === 1 ? [{ icon: "manhole" }, "climbing out at the next manhole…"]
      : [{ icon: "manhole" }, "scurrying · steer at junctions · let go: stop at the next manhole", K("Space", "x"), "out there"];
  } else if (st.mode === Mode.Driving) {
    const police = gm.cars.get(st.veh)?.car.kind === 2;
    hint = pad
      ? [{ pad: "rt" }, "gas", { pad: "lt" }, "brake", { pad: "rb" }, "drift", { pad: "y" }, "exit", { pad: "l3" }, police ? "siren" : "honk", { pad: "lb" }, "drive-by"]
      : [{ key: "E" }, "exit", { key: "S" }, "brake", { key: "Space" }, "handbrake · drift", { key: "H" }, police ? "siren" : "honk", { icon: "mouse" }, "drive-by"];
  } else if (st.mode === Mode.Roof || st.mode === Mode.Train) {
    hint = [{ icon: "ride" }, "riding the roof!", K("Space", "x"), "jump", K("E", "y"), "hop off"];
  } else if (st.mode === Mode.Wall) {
    hint = [{ icon: "coffee" }, "on the wall!", ...(pad ? [{ pad: "ls" } as Part] : [{ key: "W" }, { key: "A" }, { key: "S" }, { key: "D" }] as Part[]), "crawl", K("Space", "x"), "kick off"];
  } else if (st.mode === Mode.Hidden) {
    hint = [{ icon: "bin" }, "hiding in a trash can", K("E", "y"), "hop out", M("rt"), "ambush!", K("T", "b"), "rattle"];
  } else if (st.mode === Mode.Foot) {
    let nearCar: CarEntry | null = null;
    for (const e of gm.cars.values()) {
      if (!e.active || e.car.state === 2) continue;
      const t = CAR_TYPES[e.car.kind];
      if (circleObb(meX, meZ, PLAYER_RADIUS + 1.4, e.pose.x, e.pose.z, e.pose.yaw, t.halfW, t.halfL)) { nearCar = e; break; }
    }
    // a trash can within reach (and nearer than any car): E dives in, like the step decides
    const bi = nearestBin(st.x, st.y, st.z, BIN_REACH);
    const bin = bi >= 0 ? CITY.bins[bi] : null;
    const lidOff = bi >= 0 && !!gm.room.state.bins.get(String(bi))?.lidOff;
    // …or a manhole underfoot (nearer than either)
    const mi = st.y < 0.6 ? nearestManhole(st.x, st.z, MANHOLE_REACH) : -1;
    const mh = mi >= 0 ? MANHOLES[mi] : null;
    const mhGap = mh ? Math.hypot(st.x - mh.x, st.z - mh.z) : Infinity;
    if (mh && (!bin || mhGap < Math.hypot(st.x - bin.x, st.z - bin.z) - BIN_R) && (!nearCar || mhGap < Math.hypot(st.x - nearCar.pose.x, st.z - nearCar.pose.z) - CAR_TYPES[nearCar.car.kind].halfW)) {
      // (no way down while it's flooded, or without the breath for it: the step won't dive)
      hint = sewerFlooded(round) ? [{ icon: "manhole" }, "the sewer's flooded: fight it out up here!"]
        : !canDive(st) ? [{ icon: "manhole" }, `catching your breath: the sewer needs AIR ${SEWER_AIR_MIN_S}`]
        : [K("E", "y"), "down the manhole", { icon: "manhole" }, "· into the sewer"];
    } else if (bin && !lidOff && (!nearCar || Math.hypot(st.x - bin.x, st.z - bin.z) - BIN_R < Math.hypot(st.x - nearCar.pose.x, st.z - nearCar.pose.z) - CAR_TYPES[nearCar.car.kind].halfW)) {
      hint = [K("E", "y"), "hide in the trash can", { icon: "bin" }];
    } else if (nearCar) {
      const car = { icon: CAR_ICONS[nearCar.car.kind] ?? "car_hatch" };
      const d = nearCar.car.driver;
      hint = [K("E", "y"), d && d !== "npc" ? "carjack!" : d === "npc" ? "steal gm" : "get in", car, K("Space", "x"), "jump onto the roof"];
    } else if (bin && lidOff) {
      hint = [{ icon: "bin" }, "its lid got knocked off: no hiding in there for now"];
    } else {
      for (let slot = 0; slot < TRAIN_SLOTS; slot++) {
        const tp = trainCarPose(slot, gm.renderNow, gm.trainPose);
        if (circleObb(meX, meZ, PLAYER_RADIUS + 1.6, tp.x, tp.z, tp.yaw, tp.halfW, tp.halfL)) {
          hint = [K("Space", "x"), "jump onto the train!", { icon: "train_loco" }];
          break;
        }
      }
    }
  }
  // the stink bomb out, and nothing nearer to say: how it's thrown
  if (!hint.length && !spectating && st.mode === Mode.Foot && st.weapon === Weapon.Grenade && st.ammo4 > 0 && st.charge === 0) {
    hint = [M("rt"), "or", K("G", "lt"), "hold to wind up · let go to throw", { icon: "wpn_grenade" }];
  }
  // over the raccoon's back with the mouse not captured (not yet, or let go with Esc): a click captures it
  if (gm.rig.mode === "behind" && !pad && !gm.controls.locked && !spectating) {
    hint = [{ icon: "mouse" }, "click to look around", { key: "C" }, "overhead view"];
  }
  gm.hud.setHint(hint);

  // minimap (everyone where they're drawn; gulls as white dots)
  const others: { x: number; z: number }[] = [];
  const gullDots: { x: number; z: number }[] = [];
  for (const [sid, pe] of gm.players) {
    if (!pe.active || sid === gm.room.sessionId || !pe.drawn) continue;
    if (pe.gull?.root.visible) gullDots.push({ x: pe.drawn.x, z: pe.drawn.z });
    else if (pe.view.root.visible) others.push({ x: pe.drawn.x, z: pe.drawn.z });
  }
  const cars: { x: number; z: number; wreck: boolean }[] = [];
  for (const e of gm.cars.values()) if (e.active) cars.push({ x: e.pose.x, z: e.pose.z, wreck: e.car.state === 2 });
  const trains: { x: number; z: number; loco: boolean }[] = [];
  for (let slot = 0; slot < TRAIN_SLOTS; slot++) {
    const tp = trainCarPose(slot, gm.renderNow, gm.trainPose);
    trains.push({ x: tp.x, z: tp.z, loco: slot % TRAIN_CARS === 0 });
  }
  const pks: { x: number; z: number; kind: number }[] = [];
  for (const [k, pk] of gm.room.state.pickups) if (pk.active && !gm.pickupEvents.has(k)) pks.push({ x: pk.x, z: pk.z, kind: pk.kind });
  // the arrow is us, or whoever we're watching
  const arrow = spectating
    ? (target?.active && target.drawn ? { x: target.drawn.x, z: target.drawn.z, yaw: target.drawn.yaw } : null)
    : { x: meX, z: meZ, yaw: st.mode === Mode.Driving ? st.yaw : (meS?.yaw ?? st.yaw) };
  // what's on screen: where the rays through its four corners meet the street (over the
  // raccoon's back the top two run over the horizon: there, as far as the fog lets you see)
  const sw = gm.app.screen.width, sh = gm.app.screen.height;
  const seen = gm.seenQuad;
  for (let i = 0; i < 4; i++) {
    const hit = gm.rig.reach(i === 1 || i === 2 ? sw : 0, i >= 2 ? sh : 0, SEEN_MAX, gm.tmp);
    seen[i * 2] = hit.x;
    seen[i * 2 + 1] = hit.z;
  }
  // what the server sends us: its StateView, around whoever it says (us, or whom we watch)
  const aoi = gm.aoiSid();
  const ape = aoi === gm.room.sessionId ? null : gm.players.get(aoi);
  const view = !ape ? { x: meX, z: meZ } : ape.active && ape.drawn ? { x: ape.drawn.x, z: ape.drawn.z } : null;
  // Garbage Day: the truck (while it's on its rounds), and where the dumpster is (or is headed)
  const gd = gm.room.state.garbage;
  const truckE = gd ? gm.cars.get(gd.truck) : undefined;
  const onRounds = !!gd && gd.phase !== GarbagePhase.None && !!truckE?.active && (gd.phase <= GarbagePhase.Lowering);
  const dumpster = gd && gd.phase !== GarbagePhase.None ? { x: gd.x, z: gd.z, coming: gd.phase === GarbagePhase.Coming, open: gd.phase === GarbagePhase.Open } : null;
  const sewerMap = !spectating && st.mode === Mode.Sewer ? { edge: st.veh } : null;
  gm.hud.drawMap(arrow, others, cars, trains, pks, gm.zoneOn ? gm.zone : null, seen, view, {
    gulls: gullDots, sewer: sewerMap, truck: onRounds ? { x: truckE!.pose.x, z: truckE!.pose.z } : null, dumpster,
  });
  updateGarbageMarker(gm, gd, spectating ? gm.rig.focus.x : meX, spectating ? gm.rig.focus.z : meZ);

  // netcode panel
  if (gm.hud.showNet) {
    const clock = gm.room.clock;
    const drift = gm.me.drift;
    gm.hud.setNet([
      "CYG-WEB NETCODE",
      `tick ${gm.input.tickRate} Hz · patch ${gm.input.patchRate} ms · interp ${INTERP_DELAY_MS} ms`,
      `rtt ${clock.rtt().toFixed(0)} ms (smoothed ${clock.smoothedRtt().toFixed(0)}) · jitter ${clock.jitter().toFixed(1)}`,
      `inputs sent ${gm.input.sentCount} · acked ${gm.input.lastProcessed} · in flight ${gm.input.pendingCount}`,
      `reconcile drift ema ${drift.ema.toFixed(3)} · peak ${drift.peak.toFixed(3)} · last ${gm.me.lastCorrectionMag.toFixed(3)}`,
      `predicted hits: confirmed ${gm.stats.confirmed} · rejected ${gm.stats.rejected} · shots ${gm.stats.shots}`,
      `predicted stink bombs: thrown ${gm.stats.thrown} · kept ${gm.stats.kept} · fizzled ${gm.stats.fizzled} · in the air ${gm.grenadeSpawns.size} · wind-up ${gm.me.state.charge}/${GRENADE_CHARGE_STEPS}`,
      `mode ${["foot", "driving", "car roof", "train roof", "knocked", "dead", "in a trash can", "on a wall", "down the sewer", "a seagull"][st.mode]} · server time ${(clock.serverNow() / 1000).toFixed(1)} s`,
      `in view (StateView): players ${gm.countActive(gm.players.values())}/${roster.size} · cars ${gm.countActive(gm.cars.values())}/${AI_TRAFFIC + PARKED_CARS} · townsfolk ${gm.countActive(gm.npcs.values())}/${NPC_COUNT}`,
      `view around ${roster.get(gm.aoiSid())?.name ?? "?"} · in within ${AOI_IN} m, out past ${AOI_OUT} m (the minimap's blue rings)`,
    ].join("\n"));
  } else gm.hud.setNet(null);

  // scoreboard (hold Tab, and during the victory lap)
  if (gm.controls.scores() || round.phase === RoundPhase.Victory) {
    const rows = [...roster.entries()]
      .sort(([, a], [, b]) => b.wins - a.wins || b.roundKills - a.roundKills || b.score - a.score)
      .map(([sid, q]) => ({
        name: q.name, wins: q.wins, score: q.score, kills: q.kills, deaths: q.deaths, me: sid === gm.room.sessionId,
        state: q.status === PlayerStatus.Out ? `out · #${q.place}` : q.status === PlayerStatus.Waiting ? "next round" : !q.connected ? "away" : "",
      }));
    gm.hud.setBoard(rows, round.number ? `ROUND ${round.number}` : "SCOREBOARD");
  } else gm.hud.setBoard(null);

  // the crosshair: the mouse, or on a pad a little way along the aim (on whoever it helped onto)
  let aimX = gm.controls.mouseX, aimY = gm.controls.mouseY;
  let reticle: "mouse" | "pad" | "lock" | "off" = "mouse";
  /** The Blunderbuss's ring round the crosshair (px; 0: none). */
  let spread = 0;
  if (gm.rig.mode === "behind") {
    // over the back: the middle of the screen (the aim runs straight up it), or whoever a pad's aim helped onto
    aimX = sw / 2;
    aimY = sh / 2;
    reticle = spectating || st.mode === Mode.Dead || st.mode === Mode.Knocked ? "off" : pad ? "pad" : "mouse";
    const lock = reticle !== "off" ? gm.padLock : null;
    const at = lock && gm.view3d.worldToScreen(gm.tmp.set(lock.x, lock.y + 0.9, lock.z), gm.screen);
    if (at) { aimX = at.x; aimY = at.y; reticle = "lock"; }
    // the Blunderbuss: where its ring of pellets lands round the crosshair (one of them, as far
    // out as what we aim at, or its range, seen from the camera)
    if (reticle !== "off" && st.weapon === Weapon.Shotgun) {
      const d = pelletDir(gm.aimYaw, gm.aimPitch, Weapon.Shotgun, 1, gm.ringDir);
      const r = Math.min(gm.aimDist, WEAPONS[Weapon.Shotgun].range);
      const ey = (meS?.y ?? st.y) + (st.mode === Mode.Driving ? DRIVE_EYE_Y : EYE_Y);
      const at = (yaw: number, pitch: number, out: Point) =>
        gm.view3d.worldToScreen(gm.tmp.set(meX + Math.sin(yaw) * Math.cos(pitch) * r, ey + Math.sin(pitch) * r, meZ + Math.cos(yaw) * Math.cos(pitch) * r), out);
      const ring = at(d.yaw, d.pitch, gm.screen), mid = at(gm.aimYaw, gm.aimPitch, gm.screen2);
      if (ring && mid) spread = Math.hypot(ring.x - mid.x, ring.y - mid.y);
    }
  } else if (pad) {
    reticle = "off";
    if (!spectating && st.mode !== Mode.Dead && st.mode !== Mode.Knocked) {
      const lock = gm.padLock;
      const reach = st.mode === Mode.Driving ? 9 : st.weapon === Weapon.Fists ? 2.4 : 6;
      const at = lock
        ? gm.view3d.worldToScreen(gm.tmp.set(lock.x, lock.y + 0.9, lock.z), gm.screen)
        : gm.view3d.worldToScreen(gm.tmp.set(meX + Math.sin(gm.aimYaw) * reach, (meS?.y ?? st.y) + 1, meZ + Math.cos(gm.aimYaw) * reach), gm.screen);
      if (at) { aimX = at.x; aimY = at.y; reticle = lock ? "lock" : "pad"; }
    }
  }
  gm.hud.update(dt, aimX, aimY, reticle, spread);
}
