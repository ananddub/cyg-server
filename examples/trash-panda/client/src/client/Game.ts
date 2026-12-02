import { EID, NetRoom, type Transport } from "../net/CygNet.ts";
import { compilePredict, EMPTY_WORLD, RaccoonStepper, type WorldSnapshot } from "../net/PredictWasm.ts";
import { stepEvents } from "../net/stepEvents.ts";
import { EventChannel, Predict, type Reconciler, type Spawns } from "../net/Predict.ts";
import type { InputHandle } from "../net/CygNet.ts";
import { sid } from "../net/wire.ts";
import { Container3D, DirectionalLight, Mesh3D, Vector3, View3D } from "@pixi/3d";
import { BloomEffect, TiltShiftEffect } from "@pixi/3d/extras";
import { Point, UPDATE_PRIORITY, type Application, type GlProgram, type Ticker } from "pixi.js";
import { CAR_TYPES, CarLight, GRENADE_CHARGE_STEPS, GRENADE_FUSE_MS, GULL_HATCH_MS, INTERP_DELAY_MS, Mode, PICKUP_FOOD, PICKUP_ZOOMIES, PlayerStatus, RoundPhase, SEWER_SPEED, TAUNT_MS, Weapon } from "../shared/constants.js";
import { CITY, type Obb } from "../shared/map.js";
import { AIM_Q, shotHeight, type ShotTarget } from "../shared/hitscan.js";
import { packOutfit } from "../shared/outfit.js";
import { newPlayerInput } from "../shared/schema.js";
import { type PlayerInput, type Grenade, type Player, type PlayerInfo } from "../shared/schema.js";
import { newZoneState, zoneAt, type ZoneState } from "../shared/zone.js";
import { EV_ARRIVE, EV_CLIMB, EV_COUPLE, EV_CRASH, EV_DAZE, EV_DROP, EV_ENTER, EV_EXIT, EV_FALL_OFF, EV_FIRE, EV_HIDE, EV_JUMP, EV_LAND, EV_PICKUP, EV_POOP, EV_PUNCH, EV_ROOF_LAND, EV_SEWER, EV_SNATCH, EV_UNSEWER, EV_WALL, EV_TRAIN_HIT, EV_UNHIDE, GRENADE_SUBSTEP, getAmmo, newGrenadePath, wrapAngle, type GrenadeLike, type PlayerSim, type PoleKnock, type RunOver } from "../shared/kinematics.js";
import { TRAIN_SLOTS, trainCarPose, type CarPose } from "../shared/train.js";
import { instance } from "./assets.js";
import { CameraRig, type CamMode } from "./CameraRig.js";
import { Controls } from "./Controls.js";
import { Fx } from "./Fx.js";
import { Hud } from "./Hud.js";
import { paintSky } from "./gfx/Sky.js";
import { setPadGlyphStyle } from "./padGlyphs.js";
import { sfx } from "./Sfx.js";
import { CarView } from "./views/CarView.js";
import { CharacterView } from "./views/CharacterView.js";
import { GullView } from "./views/GullView.js";
import { humanLook, raccoonLook } from "./views/looks.js";
import { BinsView } from "./world/BinsView.js";
import { CityView } from "./world/CityView.js";
import { DropsView } from "./world/DropsView.js";
import { GarbageView } from "./world/GarbageView.js";
import { KnockView, type DrawnCar } from "./world/KnockView.js";
import { BushesView, type Walker } from "./world/BushesView.js";
import { PolesView } from "./world/PolesView.js";
import { GrenadesView, type GrenadeDraw } from "./world/GrenadesView.js";
import { SewerView } from "./world/SewerView.js";
import { SkidMarks } from "./world/SkidMarks.js";
import { ThrowView } from "./world/ThrowView.js";
import { TrainView } from "./world/TrainView.js";
import { ZoneView } from "./world/ZoneView.js";
import { BEHIND_FOG, BEHIND_TILT, CAMERA_KEY, CarEntry, DamageNum, FOG_COLOR, FOODS, GameRoom, Ghost, GrenadeData, LOOK_SENS, NpcEntry, PAD_LOOK_PITCH, PAD_LOOK_YAW, PickupEntry, PlayerEntry, SUN_RAY, StepNotes, TOP_FOG, TOP_TILT_BLUR, Throw, stepThrown } from "./gameTypes.js";
import { aimRay, binsInReach, damageNumbers, localPunch, localShot, pelletFx, updateAim } from "./aim.js";
import { renderCars, updateCarPose } from "./cars.js";
import { fizzle, onThrow, renderGrenades, renderWindup } from "./grenades.js";
import { updateHud } from "./hudUpdate.js";
import { bindMessages, bindState } from "./netHandlers.js";
import { handOver, npcTime, ranOver, renderNpcs } from "./npcs.js";
import { placeLabels, renderPlayers, renderState } from "./players.js";
import { worldSnapshot } from "./worldSnapshot.js";
import { renderBins, renderBushes, renderGarbage, renderKnocks, renderPickups, renderPoles, renderSewer } from "./worldViews.js";

export class Game {
  view3d: View3D;
  rig: CameraRig;
  /** Keys, mouse and pad (the menu reads them too: PLAY! on a pad, and its hints). */
  readonly controls: Controls;
  hud = new Hud();
  fx = new Fx();
  city = new CityView();
  trains: TrainView;
  /** The trash cans to hide in. */
  bins: BinsView;
  /** The lamp posts cars knock over. */
  poles: PolesView;
  /** Hydrants, benches, trash bags and cans cars knock flying (on this screen alone). */
  knock: KnockView;
  drawnCars: DrawnCar[] = [];
  /** The bushes everyone goes through. */
  bushes: BushesView;
  walkers: Walker[] = [];
  /** The manholes (and the sewer's map, while you're down it). */
  sewer: SewerView;
  /** Garbage Day's golden dumpster. */
  garbageView: GarbageView;
  /** Gulls' droppings, and their splats. */
  drops: DropsView;
  sun: DirectionalLight;
  tilt: TiltShiftEffect;

  room!: GameRoom;
  /** What you SEE: remote entities interpolated (with a small output spring). */
  predict!: Predict;
  /** What the step and hit checks READ: the exact interpolation the server rewinds to. */
  phys!: Predict;
  input!: InputHandle;
  me!: Reconciler<Player, PlayerInput>;
  /** The Rust step run by hand on bodies that aren't ours (a remote raccoon a train hits). */
  stepper!: RaccoonStepper;
  /** `Cmd::Frame` of nobody's input: a knocked body's step reads none. */
  noInput!: Uint8Array;
  /** The world the newest command was stepped in (what its events are named from). */
  lastWorld: WorldSnapshot = EMPTY_WORLD;
  self!: Player;
  hits!: EventChannel<any>;
  pickupEvents!: EventChannel<any>;
  /** Lamp posts our predicted car knocked over, settled by the server's `poles` entry. */
  poleKnocks!: EventChannel<PoleKnock>;
  /** Townsfolk our predicted car ran over (with the input's stamp), settled by the server's `splat`. */
  runOvers!: EventChannel<RunOver & { t: number }>;
  npcRead = { x: 0, y: 0, z: 0 };
  /** Stink bombs: ours predicted the moment we let go, handed over to the server's (see `throws`). */
  grenadeSpawns!: Spawns<Grenade, Ghost, GrenadeData>;
  /** Our own throws, predicted by the step and settled by the server's grenade (by input seq). */
  throws!: EventChannel<Throw>;
  /** Throws still waiting for the server (a reconnect drops them: input seqs start over). */
  pendingThrows = new Set<Throw>();

  players = new Map<string, PlayerEntry>();
  cars = new Map<number, CarEntry>();
  npcs = new Map<string, NpcEntry>();
  pickups = new Map<string, PickupEntry>();
  /** Stink bombs in the air (ours and everyone's), and where ours would go while it's wound up. */
  grenadesView: GrenadesView;
  throwView = new ThrowView();
  /** Rubber on the road. */
  skidMarks = new SkidMarks();
  grenadeList: GrenadeDraw[] = [];
  aimPath = newGrenadePath();
  aimLaunch: GrenadeLike | null = null;
  /** The wind-up drawn last frame (0..1; 0: none), for the "ready" ping at full power. */
  lastWindup = 0;
  /** This frame's wind-up meter (k 0: none), over (x, y, z); see `placeLabels`. */
  meterAt = { k: 0, x: 0, y: 0, z: 0 };

  aimYaw = 0;
  /** How far up (rad; negative: down) our shots fly (`updateAim`)… */
  aimPitch = 0;
  /** …and whether from the crosshair's line over our head (over our back) rather than the gun (`shotHeight`). */
  aimEye = false;
  desiredWeapon: number = Weapon.Pistol;
  lastSeenWeapon = -1;
  jumpUntil = 0;
  /** Input seq of the live step that changed our mode (drawn raw until the next step). */
  modeSeq = -1;
  renderNow = 0;
  /** Server time remote entities are drawn at (the lerp target). */
  remoteTime = 0;
  hudKey = "";
  /** Connection banner: dropped (reconnecting) or gone for good. */
  link: "ok" | "drop" | "left" = "ok";
  stats = {
    confirmed: 0, rejected: 0, shots: 0, thrown: 0, kept: 0, fizzled: 0,
    // run-overs: predicted, confirmed, rejected, and how far apart our flight and the server's
    // were at the handover (m)
    ranOver: 0, ranOverOk: 0, ranOverNo: 0, handover: [] as number[],
  };
  pickPoint = new Vector3();
  /** The height the overhead camera frames (see the camera in `render`). */
  standY = 0;
  tmp = new Vector3();
  /** The screen's footprint on the street (x, z of its four corners), for the minimap. */
  seenQuad = [0, 0, 0, 0, 0, 0, 0, 0];
  screen = new Point();
  screen2 = new Point();
  ringDir = { yaw: 0, pitch: 0 };
  trainPose: CarPose = { x: 0, z: 0, yaw: 0, vx: 0, vz: 0, halfL: 0, halfW: 0, roof: 0 };
  elapsed = 0;
  lastDrawn = { x: 0, y: 0, z: 0 };

  // ---- battle royale
  zoneView = new ZoneView();
  zone: ZoneState = newZoneState();
  /** The fumes are on screen this frame (live round or its victory lap). */
  zoneOn = false;
  /** `self.life` we last predicted from: a change means the server teleported us. */
  lastLife = -1;
  /** Whom we watch while out of the round ("" = nobody yet). */
  watching = "";
  sentWatching = "";
  /** Our own elimination: when (ms), our place, and who did it. */
  outAt = 0;
  myPlace = 0;
  killerName = "";
  lastPhase = -1;
  /** "SCAVENGE!" stays up a moment after GO. */
  goUntil = 0;
  lastCount = -1;
  puffAcc = 0;
  /** The fumes were closing in last frame (a new shrink sounds the siren). */
  wasClosing = false;
  /** Next time (ms) a townsperson may shout something (others just "!"). */
  barkAt = 0;
  /** Our own taunts are rate-limited like the server's. */
  tauntAt = 0;
  /** Who won the last round: they wear the crown until the next winner. */
  champion = "";
  /** Garbage Day's phase as last drawn (a change is news: the banner, the jingle), and how long its banner stays up. */
  garbagePhase = 0;
  garbageBanner = 0;
  /** V: out of the round, we'd rather watch someone than fly about as a gull (the server keeps the same choice), and when V may switch again. */
  wantsWatch = false;
  toggleAt = 0;
  /** We just hatched as a gull: its banner stays up till then (ms), once a round (the round we last showed it in). */
  gullBanner = 0;
  gullRound = -1;
  /** Next time (ms) a gull's wings may whump nearby. */
  flapAt = 0;

  constructor(readonly app: Application) {
    sfx.onChange(() => this.hud.setMuted(sfx.muted));
    this.hud.setMuted(sfx.muted);
    const sky = { skyColor: 0xbfe0ff, groundColor: 0x9fc77a, intensity: 0.7 };
    this.tilt = new TiltShiftEffect({ focalDepth: 30, focalNear: 7, focalFar: 16, maxBlur: TOP_TILT_BLUR * app.renderer.resolution });
    const bloom = new BloomEffect({ threshold: 1.1, intensity: 0.55, radius: 0.55 });
    const quality = new URLSearchParams(location.search).get("fx") !== "low";
    this.view3d = new View3D({
      autoResize: true,
      shadowQuality: quality ? "high" : "medium",
      // 9-tap PCF: softer, steadier edges on the toy-scale shadows
      shadowFilter: quality ? "pcf-high" : "pcf",
      toneMapping: "aces",
      exposure: 0.92,
      environment: sky,
      background: paintSky(FOG_COLOR, { x: -SUN_RAY.x, y: -SUN_RAY.y, z: -SUN_RAY.z }, quality ? 1024 : 512),
      fog: { type: "linear", color: FOG_COLOR, ...TOP_FOG },
      passes: quality ? [this.tilt, bloom] : [],
    });
    app.stage.addChild(this.view3d);
    app.stage.addChild(this.hud.root);

    // Cascades fitted to this camera: it hovers 20-45 m from the action, so the first
    // split starts at the camera's near plane (6 m) and the reach stops at ~90 m, the far
    // corner of the zoomed-out driving view. The normal-offset bias is left to the engine,
    // which scales it to 3 texels of EACH cascade (a fixed world value is too small for the
    // coarse far cascade and makes acne that crawls as the camera moves).
    this.sun = new DirectionalLight({
      color: 0xffe9c7, intensity: 2.9, castShadow: true,
      shadow: { cascades: 3, maxDistance: 90, lambda: 0.6, bias: 0.0006 },
    });
    this.sun.position.set(0, 0, 0);
    this.sun.lookAt(SUN_RAY);
    this.view3d.root.addChild(this.sun);

    this.view3d.root.addChild(this.city.root);
    this.trains = new TrainView(this.fx);
    this.view3d.root.addChild(this.trains.root);
    this.bins = new BinsView(this.fx);
    this.view3d.root.addChild(this.bins.root);
    this.poles = new PolesView(this.city.lampPosts, this.fx);
    this.knock = new KnockView(this.city.props, this.bins.carriers, this.fx);
    this.bins.standUp = (i) => this.knock.standBin(i);
    this.bushes = new BushesView(this.city.props, this.fx);
    this.sewer = new SewerView(this.fx);
    this.garbageView = new GarbageView(this.fx);
    this.drops = new DropsView(this.fx);
    this.view3d.root.addChild(this.sewer.root, this.garbageView.root, this.drops.root);
    this.view3d.root.addChild(this.zoneView.root);
    this.grenadesView = new GrenadesView(this.fx);
    this.view3d.root.addChild(this.grenadesView.root, this.throwView.root, this.skidMarks.mesh);
    this.view3d.root.addChild(this.fx.root);

    this.rig = new CameraRig(this.view3d, this.view3d.camera);
    this.controls = new Controls(app.canvas);
    this.controls.onKey = (code) => this.onKey(code);
    // pads are read once a frame, before the frame's steps (on the menu too: it shows their buttons)
    app.ticker.add(() => this.controls.poll(), undefined, UPDATE_PRIORITY.HIGH);
    this.controls.onDeviceChange(() => {
      setPadGlyphStyle(this.controls.padStyle);
      this.hud.setDevice(this.controls.device === "pad");
    });
    this.hud.layout(app.screen.width, app.screen.height, app.renderer.resolution);
    app.renderer.on("resize", (w: number, h: number) => this.hud.layout(w, h, app.renderer.resolution));
  }

  /**
   * Compile every shader the game will need while the loading screen is up.
   *
   * WebGL programs are compiled on the frame that first draws them, synchronously: a
   * material variant that first appears mid-game freezes that frame (the first tracer
   * cost ~0.3-0.4 s, the cars and characters seen right after joining ~1 s). Nothing in
   * the scene before joining uses those variants (cars, players, loot cans arrive with the
   * state; tracers and dizzy stars are hidden), and the camera culls whatever it doesn't
   * see. So: one frame with one of each of those in the scene and culling switched off.
   * Programs are cached by their source, so these throwaway copies warm the real ones.
   *
   * Compiling them one by one on the main thread would freeze the page for seconds
   * (no typing in the name box), so they are first compiled in parallel on the driver's
   * own threads (`precompile`); the warm-up frame then finds them in the browser's
   * program cache.
   */
  async prewarm(): Promise<{ ms: number; parallel: number }> {
    const t0 = performance.now();
    const room = new Container3D({ label: "prewarm" });
    const views: { destroy(): void }[] = [];
    CAR_TYPES.forEach((type, kind) => {
      const car = new CarView(kind, type.paint[0]);
      car.setDriver("prewarm", kind % 2 ? humanLook(7, kind === 2 ? "pest" : undefined) : raccoonLook(7));
      // (with its brake lights on)
      car.update(0, { x: 0, y: 0, z: 0, yaw: 0, vx: 0, vz: 0, steer: 0, state: 0, hp: 100, siren: false, lights: CarLight.Brake });
      room.addChild(car.root);
      views.push(car);
    });
    // a player (its own flashable materials, every accessory material showing) and a
    // townsperson, knocked out with dizzy stars
    const dressed = packOutfit({ fur: 0, belly: 0, head: 1, face: 1, neck: 2, back: 1, acc: 0 });
    for (const unique of [true, false]) {
      const who = new CharacterView(unique ? raccoonLook(dressed) : humanLook(2), { unique });
      who.setWeapon(Weapon.Pistol);
      // the champion's crown is gold
      if (unique) who.setCrown(true);
      who.update(0, { x: 0, y: 0, z: 0, yaw: 0, speed: 0, vy: 0, pose: "lying", aiming: false });
      room.addChild(who.root);
      views.push(who);
    }
    // a seagull (an out raccoon), carrying a pizza
    const gull = new GullView();
    gull.update(0, { x: 0, y: 2, z: 0, yaw: 0, vx: 0, vy: 0, vz: 0, dazed: false, carry: PICKUP_FOOD });
    room.addChild(gull.root);
    views.push(gull);
    // loot floats without shadows over its can; thrown stink bombs cast one; tombstones mark the fallen
    for (const name of ["loot_can", "wpn_pistol", "wpn_smg", "wpn_shotgun", "wpn_grenade", ...FOODS, "coffee"]) room.addChild(instance(name, { castShadow: name === "loot_can" }));
    room.addChild(instance("wpn_grenade", { castShadow: true }));
    room.addChild(instance("tombstone"));
    this.view3d.root.addChild(room);
    const undoFx = this.fx.prewarm();
    const undoCity = this.city.prewarm();
    const undoZone = this.zoneView.prewarm();
    const undoBins = this.bins.prewarm();
    const undoGrenades = this.grenadesView.prewarm();
    const undoThrow = this.throwView.prewarm();
    const undoSkids = this.skidMarks.prewarm();
    const undoSewer = this.sewer.prewarm();
    const undoGarbage = this.garbageView.prewarm();
    const undoDrops = this.drops.prewarm();

    let t = performance.now();
    const parallel = await this.precompile();
    performance.measure("ttm parallel shader compile", { start: t });

    // draw everything, wherever the camera points
    t = performance.now();
    const cull = this.view3d.cull;
    this.view3d.cull = "off";
    this.app.renderer.render(this.app.stage);
    this.app.renderer.render(this.app.stage);
    this.view3d.cull = cull;
    // and once culled, as in play (under WebGPU the culling is a compute pass, with pipelines of its own)
    this.app.renderer.render(this.app.stage);
    performance.measure("ttm warm-up frame", { start: t });

    undoDrops();
    undoGarbage();
    undoSewer();
    undoSkids();
    undoThrow();
    undoGrenades();
    undoBins();
    undoZone();
    undoCity();
    undoFx();
    for (const v of views) v.destroy();
    room.destroy({ children: true });
    return { ms: performance.now() - t0, parallel };
  }

  /**
   * Compile the programs the scene's meshes will need on the GPU driver's worker threads
   * (`KHR_parallel_shader_compile`), waiting without blocking the page. The programs are
   * thrown away afterwards: the point is the browser's program cache, which then serves
   * pixi's own (synchronous) link of the very same sources in a millisecond or two.
   * WebGL only; anything it misses is simply compiled by the warm-up frame as before.
   */
  async precompile(): Promise<number> {
    type Gl = WebGL2RenderingContext;
    const renderer = this.app.renderer as unknown as {
      gl?: Gl;
      material3d?: { ensureMaterial?(mesh: Mesh3D, batch: unknown, view: View3D): { glProgram?: GlProgram } | null };
      shader?: { _programDataHash?: Record<string, unknown> };
    };
    const gl = renderer.gl;
    const ext = gl?.getExtension("KHR_parallel_shader_compile");
    const materials = renderer.material3d;
    const view = this.view3d as unknown as { _sceneBatch?: unknown; _syncShadowSampling?(): void };
    if (!gl || !ext) return 0;
    // @pixi/3d internals: when they move, this must say so, or the warm-up just quietly gets slower
    const ensureMaterial = materials?.ensureMaterial?.bind(materials);
    if (!ensureMaterial || !view._sceneBatch || typeof view._syncShadowSampling !== "function") {
      console.warn("shader warm-up: @pixi/3d internals changed, nothing precompiled");
      return 0;
    }

    // pick the shadow-sampling variant now, as the first frame would
    view._syncShadowSampling();
    const programs = new Map<number, GlProgram>();
    let meshes = 0, failures = 0, firstError: unknown;
    const visit = (node: Container3D) => {
      if (node instanceof Mesh3D) {
        meshes++;
        try {
          // (plain meshes all sit in the view's own batch)
          const program = ensureMaterial(node, view._sceneBatch, this.view3d)?.glProgram;
          if (program && !renderer.shader?._programDataHash?.[program._key]) programs.set(program._key, program);
        } catch (e) {
          // left to the warm-up frame
          failures++;
          firstError ??= e;
        }
      }
      for (const child of node.children) visit(child as Container3D);
    };
    visit(this.view3d.root);
    if (meshes && failures === meshes) console.warn("shader warm-up: ensureMaterial() threw for every mesh (@pixi/3d internals changed?), nothing precompiled", firstError);

    const compile = (type: number, source: string) => {
      const s = gl.createShader(type)!;
      gl.shaderSource(s, source);
      gl.compileShader(s);
      return s;
    };
    const pending = [...programs.values()].map((p) => {
      const vs = compile(gl.VERTEX_SHADER, p.vertex), fs = compile(gl.FRAGMENT_SHADER, p.fragment);
      const program = gl.createProgram()!;
      gl.attachShader(program, vs);
      gl.attachShader(program, fs);
      gl.linkProgram(program);
      return { program, vs, fs };
    });
    // a status query is a round trip to the GPU process: ask about one program at a time, gently
    for (const { program } of pending) {
      while (!gl.getProgramParameter(program, ext.COMPLETION_STATUS_KHR)) await new Promise((r) => setTimeout(r, 50));
    }
    for (const { program, vs, fs } of pending) {
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      gl.deleteProgram(program);
    }
    return pending.length;
  }

  // ------------------------------------------------------------------ network
  /** Join with the name and outfit (`look`, see `shared/outfit.ts`) picked on the start screen. */
  async connect(name: string, look: number) {
    // cyg-server's matchmaker + websocket (same origin by default, or VITE_SERVER_URL)
    const base = import.meta.env.VITE_SERVER_URL || `${location.protocol}//${location.host}`;
    // Transport: WebRTC data channels with a WebSocket fallback by default; `?transport=ws|webrtc|auto`
    // (or VITE_TRANSPORT) forces one. ICE servers (STUN/TURN) via `?ice=url1,url2` / VITE_ICE_SERVERS.
    const params = new URLSearchParams(location.search);
    const transport = (params.get("transport") || import.meta.env.VITE_TRANSPORT || "auto") as Transport;
    const iceServers = (params.get("ice") || import.meta.env.VITE_ICE_SERVERS || "").split(",").filter(Boolean);
    this.room = await NetRoom.connect(base, { name, look, transport, iceServers });
    const room = this.room;

    // Remote entities are interpolated INTERP_DELAY_MS in the past (the delay the server rewinds by),
    // with snap/angle/extrapolate rules set once per wire field in CygNet.setupInterpolation.
    this.predict = new Predict(room, { delay: INTERP_DELAY_MS });

    // A second Predict: what the shared step collides against and local hit checks aim at.
    // (no output springs: the server's rewind reconstructs the plain interpolation, and the step collides against that)
    this.phys = new Predict(room, { delay: INTERP_DELAY_MS, name: "phys", smooth: false });
    // Other raccoons' stink bombs, on the same 100 ms-behind timeline as the raccoon who threw
    // them, so they leave its paw as its arm comes over. (Here, not on `predict`: there the
    // spawn store below reckons the same fields for our own.)

    this.input = room.input;
    if (!room.tickRate) throw new Error("server did not advertise a fixed tick rate");

    this.self = room.state.players.get(room.sessionId)!;
    this.lastLife = this.self.life;

    // Optimistic hit markers: predicted from what we see, settled by the server's
    // lag-compensated verdict ("hit" message), auto-rejected otherwise.
    // A raccoon hit gets its damage number at once (taken back if the server didn't count the hit).
    this.hits = this.predict.defineEvent<{ tick: number; x: number; y: number; z: number; nums?: DamageNum[] }>({
      label: "hits",
      uniqueBy: (h) => h.tick,
      onPredict: (h) => {
        this.hud.hitMarker();
        sfx.hitMarker();
        this.fx.hitPuff(h.x, h.y, h.z);
        damageNumbers(this, h.nums, 1);
      },
      onConfirm: () => { this.stats.confirmed++; },
      onReject: (h) => { this.stats.rejected++; damageNumbers(this, h.nums, -1); },
    });
    room.onMessage("Hit", (m) => this.hits.confirm(m.t));

    // Crates vanish the instant our predicted step grabs one; the server's `active=false` settles it.
    this.pickupEvents = this.predict.defineEvent<string>({
      label: "pickups",
      uniqueBy: (id) => id,
      confirmOn: { collection: "pickups", field: "active", equals: false },
      onPredict: (id) => {
        const pk = room.state.pickups.get(id);
        // a gull's snatch: a squawk of glee, the loot's in its feet now
        if (this.me?.state.mode === Mode.Gull) {
          sfx.squawk(undefined, undefined, 1);
          sfx.flap(undefined, undefined, 3, 1);
          if (pk) this.fx.featherBurst(pk.x, pk.y + 0.8, pk.z, 6);
          return;
        }
        if (pk?.kind === PICKUP_FOOD) sfx.munch();
        else if (pk?.kind === PICKUP_ZOOMIES) {
          sfx.slurp();
          const s = this.view3d.worldToScreen(this.tmp.set(this.lastDrawn.x, this.lastDrawn.y + 2, this.lastDrawn.z), this.screen);
          if (s) this.hud.popup([{ icon: "coffee" }, "ZOOMIES!"], s.x, s.y, 0xff9f43);
        } else { sfx.rummage(); if (pk) this.fx.rummage(pk.x, pk.y, pk.z); }
        if (pk) this.fx.sparkle(pk.x, pk.y, pk.z);
      },
      onUnpredicted: (id) => {
        const pk = room.state.pickups.get(String(id));
        if (pk) this.fx.sparkle(pk.x, pk.y, pk.z, 0xb7e3ff);
      },
    });

    // Lamp posts: ours fall the instant our predicted car hits one, the way it hit it; the
    // server's `poles` entry settles it (and turns the fall its way, should that differ). One
    // the server never knocked over stands back up.
    this.poleKnocks = this.predict.defineEvent<PoleKnock>({
      label: "poles",
      uniqueBy: (k) => k.i,
      graceTicks: 5,
      onPredict: (k) => { this.poles.fall(k.i, k.fall, "now"); this.shake(0.2); },
      onReject: (k) => { if (!room.state.poles.has(String(k.i))) this.poles.stand(k.i); },
    });

    // Townsfolk our car runs over fly the instant our predicted step hits them, the way it hit
    // them: the server makes the same call against what we saw, and launches them along the
    // same path. Its `splat` settles it; one it never ran over lands back where it has them.
    this.runOvers = this.predict.defineEvent<RunOver & { t: number }>({
      label: "runovers",
      uniqueBy: (h) => h.key,
      graceTicks: 5,
      onPredict: (h) => ranOver(this, h),
      onConfirm: () => { this.stats.ranOverOk++; },
      onReject: (h) => {
        this.stats.ranOverNo++;
        const ne = this.npcs.get(h.key);
        if (ne?.flight) handOver(this, ne, npcTime(this), false);
      },
    });

    // Stink bombs. Ours is in the air the moment our predicted step lets go of it, then handed
    // over to the server's grenade: paired by the input that let go of it, and reckoned ahead
    // by the measured input lead, so it carries on along our own timeline without a jump. Both
    // are stepped in the server's 1/60 s sub-steps. The fuse-long TTL only backs up `throws`,
    // which settles each throw by server progress.
    this.grenadeSpawns = this.predict.spawns<"grenades", Ghost, GrenadeData>("grenades", {
      owned: (g) => g.owner === room.sessionId,
      correlate: (local, g) => local.seq === g.seq,
      spawnTime: (g) => g.bornMs,
      step: (g, dt) => stepThrown(g, dt),
      fields: ["x", "y", "z"],
      substep: GRENADE_SUBSTEP * 1000,
      smoothMs: 40,
      ttl: () => GRENADE_FUSE_MS,
      onReject: (g) => fizzle(this, g),
      data: () => ({ path: null, t0: 0, at: 0, shown: false, onPath: false, checkedAt: -1, from: null }),
    });

    // Our throws: predicted by the step that let go (live steps only), with the throw's juice
    // right away; confirmed when the server's grenade with that input's seq arrives (the ack
    // rides the same frame, so a real throw always confirms first), auto-rejected once the
    // server has processed past it without one: the ghost fizzles.
    this.throws = this.predict.defineEvent<Throw>({
      label: "throws",
      uniqueBy: (t) => t.tick,
      graceTicks: 5,
      onPredict: (t) => onThrow(this, t),
      onConfirm: (t) => { this.pendingThrows.delete(t); this.stats.kept++; },
      onReject: (t) => {
        this.pendingThrows.delete(t);
        this.stats.fizzled++;
        if (t.handle) { fizzle(this, t.handle.local); t.handle.cancel(); }
      },
    });
    room.cb.onAdd("grenades", (g: Grenade) => {
      if (g.owner === room.sessionId) this.throws.confirm(g.seq);
    });

    // Our own entity: predicted with the SAME step the server runs. No `snap`: it is
    // compared against the largest correction of ANY field (ammo, timers, velocities),
    // so it would pop ordinary corrections; respawns call `reset()` instead.
    const wasmUrl = `${import.meta.env.BASE_URL ?? "/"}game.predict.wasm`;
    const module = await compilePredict(await (await fetch(wasmUrl)).arrayBuffer());
    this.stepper = await RaccoonStepper.create(module);
    this.noInput = room.encodeFrame(newPlayerInput());
    this.me = await this.predict.reconciler<Player, PlayerInput>(this.self, {
      input: this.input,
      wasm: module,
      entityId: (this.self as any)[EID],
      // the module names its own fields and facings (`#[derive(PredictState)]` on `PlayerMotion`); only the
      // drawn pose is the game's: our raccoon, and the roof-local frame while riding a car
      pose: {
        channels: ["x", "y", "z", "yaw", "lx", "ly", "lz", "lyaw"],
        angles: ["yaw", "lyaw"],
        local: ["lx", "ly", "lz", "lyaw"],
        frame: ["mode", "veh"],
      },
      // the world each command is stepped in, frozen with it and replayed unchanged on every rollback
      world: (ctx) => (this.lastWorld = worldSnapshot(this, ctx.serverTime)),
      onStep: ({ prev, next, cmd, tick, reckonTime, predict }) => {
        const w = this.lastWorld;
        const e = stepEvents(prev as PlayerSim, next as PlayerSim, cmd, w.pickups, w.hp_full === 1);
        const notes: StepNotes = { picked: e.picked >= 0 ? String(e.picked) : "", hole: e.hole, poop: e.poop };
        this.onLocalStep(e.ev, next as PlayerSim, cmd, { tick, reckonTime, predict }, notes, prev.mode, prev.veh);
        // a car's one-way contacts, which the 27 fields can't tell: the step run again by hand names the lamp
        // posts it knocked over and the townsfolk it ran over, so the next frozen world leaves them out (as
        // the server's does once they are gone) instead of hitting the same one again; replays never re-fire
        if (prev.mode === Mode.Driving) {
          const o = this.stepper.outcome(prev, this.room.encodeFrame(cmd), w);
          for (const k of o.knocked) predict(this.poleKnocks, k);
          for (const h of o.runOver) predict(this.runOvers, { ...h, key: String(h.key), t: reckonTime });
        }
        // a stink bomb let go of: a predicted event keyed by this input (replays never re-fire it)
        if (e.thrown) predict(this.throws, { tick, launch: { ...e.thrown }, power: prev.charge / GRENADE_CHARGE_STEPS });
      },
      smoothMs: 60,
      // also keeps the drift telemetry the N panel shows running
      warnOnDivergence: 1.5,
    });

    bindState(this);
    bindMessages(this);
  }

  /** A knock on trash can `i` (taken, or someone knocking on ours): it rattles, and says so. */
  knockKnock(i: number, text: string) {
    const b = CITY.bins[i];
    if (!b) return;
    this.bins.rattle(i);
    sfx.knock(b.x, b.z);
    const at = this.view3d.worldToScreen(this.tmp.set(b.x, b.top + 1, b.z), this.screen);
    if (at) this.hud.popup([text], at.x, at.y, 0xb8f2e6);
  }

  // ------------------------------------------------------------------ local events
  /** Fire-and-forget presentation for our own predicted step (live steps only). */
  /** A gull's taunt: MINE! */
  gullTaunt(pe: PlayerEntry) {
    const d = pe.drawn;
    if (!d) return;
    pe.gull?.event("squawk");
    sfx.squawk(d.x, d.z, 2);
    const at = this.view3d.worldToScreen(this.tmp.set(d.x, d.y + 0.8, d.z), this.screen);
    if (at) this.hud.popup(["MINE!"], at.x, at.y, 0xffffff);
  }

  onLocalStep(ev: number, s: PlayerSim, cmd: PlayerInput, ctx: { tick: number; reckonTime: number; predict: <T>(c: EventChannel<T>, d: T) => void }, sim: StepNotes, prevMode: number, prevVeh: number) {
    const picked = sim.picked ?? "";
    // (on to a wall and off it again it's world coordinates throughout: those interpolate)
    const wall = (s.mode === Mode.Wall && prevMode === Mode.Foot) || (s.mode === Mode.Foot && prevMode === Mode.Wall);
    if (s.mode !== prevMode && !wall) this.modeSeq = ctx.tick;
    else if (ev & EV_COUPLE) {
      // onto the next train car: U carries on smoothly, but in a curve lx (and lyaw) are now
      // relative to a car turned another way, so don't interpolate this one step across it
      const a = trainCarPose(prevVeh, ctx.reckonTime, this.trainPose).yaw;
      if (Math.abs(wrapAngle(a - trainCarPose(s.veh, ctx.reckonTime, this.trainPose).yaw)) > 0.05) this.modeSeq = ctx.tick;
    }
    const view = this.players.get(this.room.sessionId)?.view;
    if (ev & EV_JUMP) { sfx.jump(); view?.event("jump"); }
    if (ev & (EV_LAND | EV_ROOF_LAND)) { sfx.land(); this.fx.dustPuff(s.x, s.y, s.z, 8); }
    if (ev & (EV_ENTER | EV_EXIT)) { sfx.door(); view?.event("hop"); }
    if (ev & EV_PICKUP) view?.event("pickup");
    if (ev & EV_CLIMB) { sfx.climb(); view?.event("hop"); }
    if (ev & EV_WALL) { sfx.claws(); view?.event("hop"); }
    if (ev & EV_FALL_OFF) sfx.whoosh();
    if (ev & EV_HIDE) this.bins.dive(s.veh);
    if (ev & EV_UNHIDE && prevMode === Mode.Hidden) this.bins.hop(prevVeh, Math.atan2(s.vx, s.vz));
    if (ev & EV_CRASH) { sfx.crash(s.x, s.z); this.shake(0.35); this.fx.impact(s.x + Math.sin(s.yaw) * 2, 0.6, s.z + Math.cos(s.yaw) * 2, 14); }
    if (ev & EV_TRAIN_HIT) { sfx.crash(s.x, s.z, true); sfx.boing(); this.shake(1); this.fx.impact(s.x, 1, s.z, 40); }
    // a fall from too high: splat, seeing stars for a moment
    if (ev & EV_DAZE) { sfx.land(); sfx.boing(); this.shake(0.45); this.fx.dustPuff(s.x, s.y, s.z, 16); view?.event("flatten"); }
    // down a manhole (the lid slides over us), up out of one (it flies off: the state's), stopping under one
    if (ev & EV_SEWER && sim.hole >= 0) { this.sewer.slide(sim.hole); sfx.sewerIn(); this.shake(0.12); }
    if (ev & EV_UNSEWER && sim.hole >= 0) { sfx.sewerOut(); this.shake(0.15); }
    if (ev & EV_ARRIVE) sfx.manholeClank(undefined, undefined, 0.15);
    // a gull: a dropping (it falls the same way on every screen), a snatch, letting go
    const gull = this.players.get(this.room.sessionId)?.gull;
    if (ev & EV_POOP && sim.poop) { gull?.event("poop"); this.drops.add(sim.poop, this.room.sessionId); sfx.plop(); }
    if (ev & EV_SNATCH) gull?.event("snatch");
    if (ev & EV_DROP) { gull?.event("drop"); sfx.flap(undefined, undefined, 2, 0.6); sfx.whoosh(); }

    if (ev & EV_FIRE) {
      this.stats.shots++;
      const verdict = localShot(this, s, cmd.aim, cmd.pitch / AIM_Q, cmd.eye, ctx.tick, ctx.reckonTime);
      if (verdict.hit) ctx.predict(this.hits, { tick: ctx.tick, ...verdict.hit });
      // trash cans in the way clang right now (the server knocks their lids off)
      for (const i of verdict.bins) { const b = CITY.bins[i]; this.bins.hit(i, b.x - s.x, b.z - s.z); sfx.clang(b.x, b.z); }
      const drawn = this.players.get(this.room.sessionId)?.drawn;
      const base = drawn ?? { x: s.x, y: s.y, z: s.z, yaw: cmd.aim, speed: 0, vy: 0, pose: "move" as const, aiming: true };
      const mz = view ? view.muzzle({ ...base, yaw: cmd.aim }) : { x: s.x, y: s.y + 1, z: s.z };
      // (from the gun as drawn, to where each pellet really ends)
      for (let k = 0; k < verdict.landed.length; k++) {
        pelletFx(this, mz, verdict.ends[k * 3], verdict.ends[k * 3 + 1], verdict.ends[k * 3 + 2], s.weapon, verdict.landed[k]);
      }
      this.fx.muzzle(mz.x, mz.y, mz.z, Math.sin(cmd.aim), Math.cos(cmd.aim), s.weapon);
      sfx.shot(s.weapon);
      view?.recoil();
      this.shake(s.weapon === Weapon.Shotgun ? 0.28 : 0.1);
    }
    if (ev & EV_PUNCH) {
      view?.punch();
      sfx.whoosh();
      const hit = localPunch(this, s, cmd.aim, ctx.reckonTime);
      if (hit) { ctx.predict(this.hits, { tick: ctx.tick, ...hit }); sfx.punch(); }
      for (const i of binsInReach(this, s, cmd.aim)) { const b = CITY.bins[i]; this.bins.hit(i, Math.sin(cmd.aim), Math.cos(cmd.aim)); sfx.clang(b.x, b.z); }
    }
    // (a stink bomb let go of is the `throws` channel's: see `onThrow`)
    // the step looted a can (and already holds its ammo): the loot vanishes now
    if (picked) ctx.predict(this.pickupEvents, picked);
  }

  // ------------------------------------------------------------------ keys
  /**
   * Over the raccoon's back, or overhead. Behind it, the mouse is captured to turn the camera
   * (the click on PLAY! or a key press may capture it; otherwise the next click does).
   */
  setCamera(mode: CamMode, instant = false) {
    this.rig.setMode(mode, instant);
    this.controls.wantLock = mode === "behind";
    if (mode === "behind" && this.controls.device === "keys") this.controls.lockPointer();
    if (mode === "top") this.controls.unlockPointer();
  }

  /** The camera shakes, and a pad in use rumbles with it. */
  shake(k: number) {
    this.rig.shake(k);
    this.controls.rumble(k);
  }

  /** A key went down, or a pad button that isn't a step's business ("PadL3", "PadLT"…). */
  onKey(code: string) {
    if (code === "KeyB") sfx.nextTune();
    if (code === "KeyN") this.hud.showNet = !this.hud.showNet;
    if (code === "F1") this.hud.showHelp = !this.hud.showHelp;
    // C (R3): the camera, over the raccoon's back or overhead (the choice is kept for the next game)
    if ((code === "KeyC" || code === "PadR3") && this.me) {
      const next = this.rig.mode === "behind" ? "top" : "behind";
      this.setCamera(next);
      try { localStorage.setItem(CAMERA_KEY, next); } catch { /* private window */ }
    }
    // V (the d-pad's up): out of the round, fly about as a gull, or watch someone instead
    if ((code === "KeyV" || code === "PadUp") && this.me) {
      const me = this.myInfo(), r = this.room.state.round;
      // (as often as the server heeds it)
      const now = performance.now();
      if (me && me.status !== PlayerStatus.Playing && r.phase === RoundPhase.Live && now > this.toggleAt) {
        this.toggleAt = now + 1500;
        this.wantsWatch = !this.wantsWatch;
        this.room.msg.Gull({ on: !this.wantsWatch });
        sfx.squawk(undefined, undefined, 1);
      }
    }
    // L3: a honk in a car, a taunt on foot (and so is B)
    if ((code === "KeyH" || code === "PadL3") && this.me?.state.mode === Mode.Driving) {
      this.room.msg.Honk();
      sfx.honk();
    }
    // T: taunt (a butt-wiggle and a chitter; the server tells whoever is near)
    if ((code === "KeyT" || code === "PadB" || code === "PadL3") && !this.spectating && this.me) {
      const mode = this.me.state.mode;
      const now = performance.now();
      if (mode !== Mode.Dead && mode !== Mode.Knocked && mode !== Mode.Driving && now > this.tauntAt) {
        this.tauntAt = now + TAUNT_MS;
        this.room.msg.Taunt();
        const pe = this.players.get(this.room.sessionId);
        if (mode === Mode.Gull) { if (pe) this.gullTaunt(pe); }
        else {
          pe?.view.event("taunt");
          if (mode === Mode.Hidden) this.bins.rattle(this.me.state.veh);
          if (mode === Mode.Sewer) { this.sewer.rattle(this.me.state.lz); sfx.manholeRattle(); }
          sfx.chitter();
        }
      }
    }
    // G (LT on foot) with no stink bombs: an empty click (winding one up is the step's business: sendInput)
    if ((code === "KeyG" || code === "PadLT") && !this.spectating && this.me) {
      const s = this.me.state;
      if (s.ammo4 <= 0 && s.mode !== Mode.Dead && s.mode !== Mode.Knocked && !(code === "PadLT" && s.mode === Mode.Driving)) {
        sfx.dud();
        const at = this.view3d.worldToScreen(this.tmp.set(this.lastDrawn.x, this.lastDrawn.y + 2, this.lastDrawn.z), this.screen);
        if (at) this.hud.popup([{ icon: "wpn_grenade" }, "no stink bombs!"], at.x, at.y, 0xb8b0d0);
      }
    }
    // spectating: switch whom we watch (a gull's A and D fly it)
    if (this.spectating) {
      if (code === "KeyD" || code === "ArrowRight" || code === "PadRB") this.cycle++;
      if (code === "KeyA" || code === "ArrowLeft" || code === "PadLB") this.cycle--;
    }
  }

  // ------------------------------------------------------------------ battle royale
  myInfo(): PlayerInfo | undefined {
    return this.room.state.roster.get(this.room.sessionId);
  }

  /** Out of the round (or waiting for the next one): we watch someone else. */
  get spectating(): boolean {
    const r = this.room.state.round;
    const me = this.myInfo();
    if (!me || r.phase === RoundPhase.Warmup || me.status === PlayerStatus.Playing) return false;
    // flying about as a gull, we're in the game (only the victory lap is everyone's to watch); and
    // knocked out with a gull to come, we stay with our tumble and tombstone till it hatches
    if (this.me?.state.mode === Mode.Gull && r.phase !== RoundPhase.Victory) return false;
    if (r.phase === RoundPhase.Live && me.status === PlayerStatus.Out && !this.wantsWatch && performance.now() - this.outAt < GULL_HATCH_MS + 1500) return false;
    // knocked out just now: watch our own tumble (and the banner) for a moment first
    return me.status === PlayerStatus.Waiting || r.phase === RoundPhase.Victory || performance.now() - this.outAt > 2500;
  }

  cycle = 0;

  /** Pick (and tell the server) whom we watch: the winner, our killer, the leader… or our pick. */
  updateSpectate() {
    const clicks = this.controls.consumeClicks();
    if (!this.spectating) {
      this.cycle = 0;
      if (this.watching) { this.watching = ""; this.rig.cut(); }
      return;
    }
    const me = this.room.sessionId;
    const roster = this.room.state.roster;
    const r = this.room.state.round;
    const live = [...roster.entries()]
      .filter(([sid, i]) => sid !== me && i.status === PlayerStatus.Playing)
      .sort((a, b) => a[1].name.localeCompare(b[1].name));
    const ids = live.map(([sid]) => sid);
    let next = this.watching;
    if (r.phase === RoundPhase.Victory && r.winner && r.winner !== me) next = r.winner;
    else if (!ids.includes(next)) {
      const killer = this.myInfo()?.killedBy ?? "";
      const leader = live.slice().sort((a, b) => b[1].roundKills - a[1].roundKills)[0]?.[0];
      next = ids.includes(killer) ? killer : leader ?? "";
    }
    const turn = clicks + this.cycle;
    this.cycle = 0;
    if (turn && ids.length && r.phase !== RoundPhase.Victory) {
      const i = Math.max(0, ids.indexOf(next));
      next = ids[(((i + turn) % ids.length) + ids.length) % ids.length];
    }
    if (next !== this.watching) {
      this.watching = next;
      this.rig.cut();
    }
    if (this.watching && this.watching !== this.sentWatching) {
      this.sentWatching = this.watching;
      this.room.msg.Spectate({ target: this.watching ? Number(this.watching) : -1 });
    }
  }

  // ------------------------------------------------------------------ render helpers
  /** Our own state is drawn raw for the step that changed our mode (nothing to interpolate from). */
  get rawSelf() { return this.input.sentCount === this.modeSeq; }

  accTmp = { x: 0, z: 0 };
  cork = { x: 0, y: 0, z: 0 };
  pathPos = { x: 0, y: 0, z: 0 };

  // ------------------------------------------------------------------ frame
  frame(ticker: Ticker) {
    if (!this.me) return;
    const dt = Math.min(0.1, ticker.deltaMS / 1000);
    this.elapsed += dt;
    // this frame's rAF timestamp (pixi only moves `lastTime` forward after its listeners ran)
    const now = ticker.lastTime + ticker.elapsedMS;
    (window as any).__fps = ticker.FPS;
    const st = this.me.state;

    // 0. a server-side teleport (respawn, round start): a new life somewhere else. Predict
    //    from it, don't glide there. (Polled, not listened: survives dev-mode restores.)
    if (this.self.life !== this.lastLife) {
      this.lastLife = this.self.life;
      this.me.reset();
      this.rig.cut();
      this.outAt = 0;
      this.myPlace = 0;
      this.killerName = "";
    }

    // one render time per frame: every pose read of it (own, remote, train) samples this instant
    const frameRender = this.room.clock.renderNow();
    this.predict.setFrameTime(frameRender);
    this.phys.setFrameTime(frameRender);

    // 1. advance the clock: how many fixed steps are due this frame
    const n = this.predict.tick(now);
    this.phys.tick(now);

    // 2. stage + send exactly that many inputs (the reconciler predicts each one).
    //    Aim from where we were drawn last frame: no predicted reads before the sends.
    this.updateSpectate();
    const watching = this.spectating;
    // over the raccoon's back, the captured mouse or the right stick turns the camera (before
    // the aim: it's where the camera looks)
    const look = this.controls.consumeLook();
    if (this.rig.mode === "behind") {
      const pl = this.controls.padLook();
      this.rig.look(-(look.x * LOOK_SENS + pl.x * PAD_LOOK_YAW * dt), look.y * LOOK_SENS - pl.y * PAD_LOOK_PITCH * dt);
    }
    // (a gull or a raccoon down the sewer has nothing to aim: it faces where the camera looks)
    const flying = !watching && st.mode === Mode.Gull, under = !watching && st.mode === Mode.Sewer;
    if (flying || under) { if (this.rig.mode === "behind") this.aimYaw = this.rig.lookYaw; }
    else if (!watching) updateAim(this, this.lastDrawn.x, this.lastDrawn.y, this.lastDrawn.z);
    for (let i = 0; i < n; i++) this.sendInput(now, watching);

    // 3. read & render
    const clock = this.room.clock;
    this.renderNow = frameRender;
    // one timeline: discrete state (`tl.at`) and sampled pose both read the clock's render time
    this.remoteTime = this.renderNow;

    // the fumes, at the same clock as the trains
    const round = this.room.state.round;
    this.zoneOn = round.phase === RoundPhase.Live || round.phase === RoundPhase.Victory;
    if (this.zoneOn) zoneAt(round.zone, this.renderNow, round.stopAt, this.zone);
    this.zoneView.update(dt, this.zoneOn ? this.zone : null);
    const closing = this.zoneOn && round.phase === RoundPhase.Live && this.zone.closing;
    if (closing && !this.wasClosing) sfx.fumeSiren();
    this.wasClosing = closing;

    for (const e of this.cars.values()) if (e.active) updateCarPose(this, e, dt);

    // trains & city furniture from the shared timetable
    this.trains.update(dt, this.renderNow);
    const mePe = this.players.get(this.room.sessionId);
    const meState = mePe ? renderState(this, this.room.sessionId, mePe) : null;
    if (meState) { this.lastDrawn.x = meState.x; this.lastDrawn.y = meState.y; this.lastDrawn.z = meState.z; }
    const meX = meState?.x ?? st.x, meY = meState?.y ?? st.y, meZ = meState?.z ?? st.z;

    renderCars(this, dt);
    renderPlayers(this, dt);
    renderNpcs(this, dt);
    renderPickups(this, dt);
    renderGrenades(this, dt);
    const hiding = renderBins(this, dt, watching);
    renderPoles(this, dt);
    renderKnocks(this, dt, hiding, meState);
    renderBushes(this, dt);
    renderSewer(this, dt, watching);
    renderGarbage(this, dt);
    this.drops.update(dt, (key) => {
      const pe = this.players.get(key);
      const d = pe?.active && pe.view.root.visible ? pe.drawn : null;
      return d ? { x: d.x, y: d.y + (d.pose === "lying" ? 0.45 : 1.38), z: d.z } : null;
    });
    const peek = renderWindup(this, dt, meState, watching);

    // camera (look-ahead from the interpolated, not the step-quantized, velocity): on us, or
    // on whoever we're watching
    let driving = st.mode === Mode.Driving;
    let cvx = driving ? this.predict.value(this.self, "vx") : 0, cvz = driving ? this.predict.value(this.self, "vz") : 0;
    let focusX = meX, focusY = meY, focusZ = meZ;
    // (which way they face, and how fast they go on foot: the behind-the-back camera starts out
    // behind them, and swings back behind a car, or behind whoever we watch)
    let heading = meState?.yaw ?? st.yaw, footSpeed = 0;
    /** On a wall (they face it): the behind camera looks up it (and turns to face it, our stick let go). */
    let onWall = meState?.pose === "wall";
    const m = this.controls.moveAxes(), stickFree = Math.hypot(m.x, m.y) < 0.2;
    /** In the air (the camera holds the height they jumped from), or null: hold where it is. */
    let airborne: boolean | null = meState ? meState.pose === "air" || meState.pose === "ragdoll" : false;
    if (driving) { const ce = this.cars.get(st.veh); if (ce) { focusX = ce.pose.x; focusZ = ce.pose.z; heading = ce.pose.yaw; } airborne = false; }
    // a gull: the camera flies with it (framing it, not the street under it); down the sewer, it
    // follows us along the street over our heads, swinging round behind us as we scurry
    let scurrying = false;
    let gullCam = st.mode === Mode.Gull;
    if (st.mode === Mode.Gull) airborne = false;
    if (st.mode === Mode.Sewer) { focusY = 0.2; airborne = false; scurrying = Math.abs(st.vx) > 1; }
    if (watching) {
      const tp = this.players.get(this.watching);
      const drawn = tp?.active ? tp.drawn : null;
      const tveh = tp && tp.p.mode === Mode.Driving ? this.cars.get(tp.p.veh) : undefined;
      driving = !!tveh?.active;
      if (tveh?.active) { focusX = tveh.pose.x; focusY = tveh.pose.y; focusZ = tveh.pose.z; cvx = tveh.pose.vx; cvz = tveh.pose.vz; heading = tveh.pose.yaw; airborne = false; }
      else if (drawn) { focusX = drawn.x; focusY = drawn.y; focusZ = drawn.z; cvx = 0; cvz = 0; heading = drawn.yaw; footSpeed = drawn.speed; airborne = drawn.pose === "air" || drawn.pose === "ragdoll"; }
      // (watching someone down the sewer: over their heads, on the street; a gull, from behind it, looking down)
      if (tp?.p.mode === Mode.Sewer) { focusY = 0.2; airborne = false; }
      gullCam = tp?.p.mode === Mode.Gull;
      if (gullCam) airborne = false;
      else { focusX = this.rig.focus.x; focusY = this.rig.focus.y; focusZ = this.rig.focus.z; cvx = 0; cvz = 0; airborne = null; } // hold until they're in view
      onWall = !tveh?.active && drawn?.pose === "wall";
    }
    // The height the overhead camera frames: where they stand (a roof, the street), held through
    // a jump (a hop doesn't bob the whole town) and following a fall once it's more than a hop.
    if (airborne === false) this.standY = focusY;
    else if (airborne) this.standY = Math.min(this.standY, focusY + 1);
    const frameY = airborne === null ? focusY : this.standY + 0.35 * (focusY - this.standY);
    // (and from high up it pulls back a little, so the street around stays in the picture)
    const heightZoom = Math.min(1, Math.max(0, (this.standY - 5) / 21)) * 0.35;
    const speed = Math.hypot(cvx, cvz);
    this.city.update(dt, this.renderNow, focusX, focusZ);
    // (winding up a stink bomb, it leans toward where it'll land and pulls back: 26 m and the
    // blast's ring fit on screen, whichever way, at full power)
    const windupZoom = watching ? 0 : (meState?.windup ?? 0) * (1 + 0.3 * peek.pull);
    this.rig.update(dt, focusX, frameY, focusZ, cvx * 0.8, cvz * 0.8, (driving ? Math.min(1, speed / 24) : 0) + windupZoom + heightZoom, peek.x, peek.z, windupZoom > 0 ? 3.5 : 1.5,
      { y: focusY, heading, car: driving, swing: driving || watching || (onWall && stickFree) || scurrying, speed: driving ? speed : scurrying ? SEWER_SPEED * 0.6 : footSpeed, wall: onWall, gull: gullCam });
    placeLabels(this);
    const cam = this.view3d.camera.position;
    // In focus: what the camera looks at. Winding up a stink bomb (it leans away and pulls
    // back), both the raccoon and where it'll land: the sharp band stretches over the two. On a
    // roof, the sharp band reaches down to the street below.
    let focal = this.rig.distance, near = 7, far = 16 + 0.5 * Math.max(0, this.standY);
    if (peek.rest) {
      const f = this.rig.focus, l = Math.hypot(f.x - cam.x, f.y - cam.y, f.z - cam.z) || 1;
      const depth = (x: number, y: number, z: number) => ((x - cam.x) * (f.x - cam.x) + (y - cam.y) * (f.y - cam.y) + (z - cam.z) * (f.z - cam.z)) / l;
      const a = depth(meX, meY, meZ), b = depth(peek.rest.x, peek.rest.y, peek.rest.z), w = Math.min(1, windupZoom * 3);
      focal += ((a + b) / 2 - focal) * w;
      near += (Math.abs(a - b) / 2) * w;
      far += (Math.abs(a - b) / 2) * w;
    }
    // Over the raccoon's back there's no miniature to sell: sharp out to the middle distance,
    // a little soft toward the horizon. The fog comes in too, so the far edge of what the
    // server sends us (64-80 m) isn't a hard line.
    const bs = this.rig.behindness;
    if (bs > 0) {
      const toFocus = Math.hypot(cam.x - focusX, cam.y - focusY, cam.z - focusZ);
      focal += (toFocus - focal) * bs;
      near += (BEHIND_TILT.near - near) * bs;
      far += (BEHIND_TILT.far - far) * bs;
    }
    this.tilt.focalDepth = focal;
    this.tilt.focalNear = near;
    this.tilt.focalFar = far;
    this.tilt.maxBlur = (TOP_TILT_BLUR + (BEHIND_TILT.blur - TOP_TILT_BLUR) * bs) * this.app.renderer.resolution;
    const fog = this.view3d.fog;
    if (fog) {
      fog.near = TOP_FOG.near + (BEHIND_FOG.near - TOP_FOG.near) * bs;
      fog.far = TOP_FOG.far + (BEHIND_FOG.far - TOP_FOG.far) * bs;
    }
    this.city.updateOcclusion(dt, cam.x, cam.y, cam.z, focusX, focusY, focusZ);
    sfx.listener.x = focusX;
    sfx.listener.z = focusZ;

    // fume puffs drifting along the edge of the circle, near the camera
    if (this.zoneOn && this.zone.r > 1 && this.zone.r < 200) {
      this.puffAcc += dt * 24;
      const toward = Math.atan2(focusZ - this.zone.z, focusX - this.zone.x);
      const spread = Math.min(Math.PI, 45 / this.zone.r);
      while (this.puffAcc >= 1) {
        this.puffAcc -= 1;
        const a = toward + (Math.random() * 2 - 1) * spread;
        this.fx.fumes(this.zone.x + Math.cos(a) * this.zone.r, this.zone.z + Math.sin(a) * this.zone.r);
      }
    }

    this.fx.update(ticker);
    this.skidMarks.update(dt);
    updateHud(this, dt, meState);
  }

  /** Where the pad's aim got helped onto (a raccoon or a townsperson, as drawn), for the crosshair. */
  padLock: { x: number; y: number; z: number } | null = null;
  assistTmp = new Vector3();
  assistAt = new Point();

  /** How far the point we aim at is from where the shot leaves (m): the Blunderbuss's ring is drawn as wide as its pellets spread by there. */
  aimDist = 20;

  /** Whether `aimRay` last stopped at someone or something a shot can hit (not the town itself, nor nothing). */
  aimOnTarget = false;
  aimObb: Obb = { cx: 0, cz: 0, hx: 0, hz: 0, c: 1, s: 0 };
  aimTargets: ShotTarget[] = [];

  /**
   * One input per due step, always (the server counts on it), even while spectating: then
   * a neutral one (the body is out of the game; the keys switch whom we watch).
   */
  sendInput(now: number, spectating = false) {
    const c = this.controls;
    const st = this.me.state;
    const driving = st.mode === Mode.Driving;
    const taps = c.consumeTaps(driving);
    if (spectating) {
      const d = this.input.data;
      d.mx = 0; d.mz = 0; d.throttle = 0; d.steer = 0;
      d.fire = false; d.jump = false; d.sprint = false; d.use = false; d.nade = false;
      this.input.send();
      return;
    }

    // weapon choice: keys, wheel, and follow the step when it switches for us (loot)
    if (st.weapon !== this.lastSeenWeapon) { this.desiredWeapon = st.weapon; this.lastSeenWeapon = st.weapon; }
    if (taps.weapon !== null && (taps.weapon === 0 || getAmmo(st as PlayerSim, taps.weapon) > 0)) this.desiredWeapon = taps.weapon;
    if (taps.wheel) {
      const owned = [0, 1, 2, 3, 4].filter((w) => w === 0 || getAmmo(st as PlayerSim, w) > 0);
      const i = owned.indexOf(this.desiredWeapon);
      this.desiredWeapon = owned[(i + (taps.wheel > 0 ? 1 : owned.length - 1)) % owned.length];
    }

    const mv = c.moveAxes();
    const r = this.rig.right, u = this.rig.up;
    let wx = r.x * mv.x + u.x * mv.y, wz = r.z * mv.x + u.z * mv.y;
    const wl = Math.hypot(wx, wz);
    if (wl > 1) { wx /= wl; wz /= wl; }
    const drive = c.driveAxes();
    if (taps.jump) this.jumpUntil = now + 150;

    const d = this.input.data;
    d.mx = Math.round(wx * 100);
    d.mz = Math.round(wz * 100);
    d.throttle = Math.round(drive.throttle * 100);
    d.steer = Math.round(drive.steer * 100);
    d.aim = wrapAngle(this.aimYaw);
    d.fire = c.fire(driving);
    // only a step that fires reads these: left alone otherwise, they cost nothing on the wire
    if (d.fire) {
      d.pitch = Math.round(this.aimPitch * AIM_Q);
      d.eye = this.aimEye;
    }
    // G (or LT): winding up a stink bomb, held; let go, the step throws it
    d.nade = c.nade(now, st.charge > 0, driving);
    d.jump = driving ? c.handbrakeHeld() : st.mode === Mode.Gull ? c.jumpHeld() : now < this.jumpUntil;
    d.sprint = c.sprint();
    d.use = taps.use;
    d.weapon = this.desiredWeapon;
    this.input.send();
    if (this.me.state.vy > 4 && !this.me.state.grounded) this.jumpUntil = 0;
  }

  sightObb: Obb = { cx: 0, cz: 0, hx: 0, hz: 0, c: 1, s: 0 };
  sightTrains: CarPose[] = Array.from({ length: TRAIN_SLOTS }, () => ({ x: 0, z: 0, yaw: 0, vx: 0, vz: 0, halfL: 0, halfW: 0, roof: 0 }));

  /** Whose surroundings the server sends us (our `aoi`; us until it says). */
  aoiSid(): string {
    return this.room.state.players.get(this.room.sessionId)?.aoi || this.room.sessionId;
  }

  countActive(entries: Iterable<{ active: boolean }>) {
    let n = 0;
    for (const e of entries) if (e.active) n++;
    return n;
  }

  start() {
    this.controls.active = true;
    // over the raccoon's back, unless C last switched to overhead
    let cam: string | null = null;
    try { cam = localStorage.getItem(CAMERA_KEY); } catch { /* private window */ }
    this.setCamera(cam === "top" ? "top" : "behind", true);
    setTimeout(() => { this.hud.showHelp = false; }, 25000);
    this.app.ticker.add((t) => this.frame(t));
  }

  /** WebGL programs pixi has linked so far (`?debug=shaders` reports any linked mid-game). */
  shaderCount(): number {
    const hash = (this.app.renderer as unknown as { shader?: { _programDataHash?: Record<string, unknown> } }).shader?._programDataHash;
    return hash ? Object.keys(hash).length : 0;
  }

  /** The scene's parts, for the start screen's preview and the dev gallery (`?gallery=1`), before or instead of a game. */
  devScene() {
    return { app: this.app, view3d: this.view3d, rig: this.rig, tilt: this.tilt, city: this.city, trains: this.trains, bins: this.bins, fx: this.fx, zoneView: this.zoneView, hud: this.hud };
  }
}
