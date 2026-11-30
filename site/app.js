/* CYG showcase — playable netcode arena (Canvas2D, Web Audio), copy buttons, code viewer. */
(() => {
  'use strict';
  const $ = (id) => document.getElementById(id);

  /* ───────────── copy buttons ───────────── */
  const QS = 'cargo install cyg\ncyg new my-game\ncd my-game && cyg dev';
  async function copy(text, btn, done) {
    try { await navigator.clipboard.writeText(text); }
    catch {
      const t = document.createElement('textarea'); t.value = text; document.body.appendChild(t);
      t.select(); try { document.execCommand('copy'); } catch {} t.remove();
    }
    const old = btn.textContent; btn.textContent = done; setTimeout(() => (btn.textContent = old), 1400);
  }
  $('copy').onclick = (e) => copy(QS, e.currentTarget, 'Copied ✓');
  $('copy2').onclick = (e) => copy('cargo install cyg', e.currentTarget, 'Copied ✓');

  /* ───────────── scroll reveal + bars ───────────── */
  const io = new IntersectionObserver((es) => es.forEach((e) => {
    if (e.isIntersecting) { e.target.classList.add('in'); io.unobserve(e.target); }
  }), { threshold: 0.15 });
  document.querySelectorAll('.reveal').forEach((el) => io.observe(el));
  const cmp = $('cmp');
  new IntersectionObserver((es, o) => es.forEach((e) => { if (e.isIntersecting) { cmp.classList.add('in'); o.disconnect(); } }), { threshold: 0.2 }).observe(cmp);

  /* ───────────── code viewer ───────────── */
  const RUST = `use cyg::prelude::*;

#[cyg::state]
pub struct World {
    pub players: Map<Player>,
}

#[cyg::entity]
pub struct Player {
    pub x: f32,
    pub y: f32,
    pub score: u32,
}

#[cyg::message]
pub struct Input { pub dx: f32, pub dy: f32 }

#[cyg::message]
pub struct Shoot { pub angle: f32 }

#[cyg::room]
impl Game {
    #[on_join]
    fn join(&mut self, client: Client) {
        self.state.players.insert(client.id(), Player::spawn());
    }

    #[on_message]
    fn input(&mut self, client: Client, m: Input) {
        let p = &mut self.state.players[client];
        p.x += m.dx * SPEED * DT;
        p.y += m.dy * SPEED * DT;
    }

    #[on_message]
    fn shoot(&mut self, client: Client, m: Shoot) {
        self.rewind(client); // lag-compensated hit test
        if let Some(hit) = self.raycast(client, m.angle) {
            self.state.players[client].score += 1;
            self.state.players.remove(hit);
        }
    }

    #[on_step]
    fn step(&mut self, dt: f32) { /* physics, spawns, timers */ }
}`;
  const TS = `import { connect } from "cyg";

const room = await connect("game");

room.predict((state, input) => {
  const p = state.players[room.id];
  p.x += input.dx * SPEED * DT;
  p.y += input.dy * SPEED * DT;
});

room.state.players.onAdd((p, id) => sprites.spawn(id, p));
room.state.players.onRemove((_, id) => sprites.kill(id));

addEventListener("keydown", () => room.input({ dx: axis.x, dy: axis.y }));

room.onFrame((alpha) => {
  for (const [id, p] of room.state.players) sprites.get(id).lerpTo(p, alpha);
});`;
  const NOTES = {
    rs: [
      ['#[cyg::state]', 'Typed room state; schema + delta codec generated.'],
      ['#[cyg::entity]', 'Replicated entity type with per-field sync.'],
      ['#[cyg::message]', 'Binary-encoded client → server messages.'],
      ['#[on_message]', 'Dispatched by type — no string switches.'],
      ['self.rewind(client)', 'Lag compensation in a single call.'],
      ['#[on_step]', 'Fixed-tick hook inside the Wasmtime guest.'],
    ],
    ts: [
      ['connect()', 'Handles transport, WASM load and handshake.'],
      ['room.predict()', 'Runs your reducer in browser WASM, reconciles automatically.'],
      ['room.input()', 'Sequenced, redundant, unreliable-channel sends.'],
      ['room.onFrame()', 'Sub-tick alpha for render interpolation.'],
      ['players.onAdd()', 'Typed collection events from the schema.'],
    ],
  };
  const HL = { rs: /#\[cyg::|#\[on_|rewind/, ts: /connect\(|\.predict\(|\.input\(|onFrame|onAdd/ };
  const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  function highlight(src, lang) {
    const kw = lang === 'rs'
      ? 'use|pub|struct|impl|fn|let|mut|if|some|in|for|self|const|mod'
      : 'import|from|const|let|await|for|of|new|return|async|function';
    const re = new RegExp([
      '(\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/)',                       // 1 comment
      '("(?:[^"\\\\]|\\\\.)*"|`(?:[^`\\\\]|\\\\.)*`)',                // 2 string
      '(#\\[[^\\]]*\\])',                                              // 3 attribute
      '\\b(' + kw + ')\\b',                                            // 4 keyword
      '\\b([A-Z][A-Za-z0-9_]*|f32|u32|u64|i32)\\b',                    // 5 type
      '\\b(\\d+(?:\\.\\d+)?)\\b',                                      // 6 number
      '\\b([a-z_][A-Za-z0-9_]*)(?=\\()',                               // 7 call
    ].join('|'), 'g');
    return src.split('\n').map((line) => {
      let out = '', last = 0, m;
      re.lastIndex = 0;
      while ((m = re.exec(line))) {
        out += esc(line.slice(last, m.index));
        const cls = m[1] ? 'c' : m[2] ? 's' : m[3] ? 'a' : m[4] ? 'k' : m[5] ? 't' : m[6] ? 'n' : 'f';
        out += `<span class="tk-${cls}">${esc(m[0])}</span>`;
        last = m.index + m[0].length;
      }
      return out + esc(line.slice(last));
    });
  }
  const view = $('codeView').firstElementChild;
  function show(lang) {
    const src = lang === 'rs' ? RUST : TS;
    const rows = highlight(src, lang);
    view.innerHTML = rows.map((h, i) => `<span class="ln${HL[lang].test(src.split('\n')[i]) ? ' hl' : ''}">${h || ' '}</span>`).join('');
    $('lines').textContent = `${rows.length} lines`;
    $('tabRs').setAttribute('aria-selected', lang === 'rs');
    $('tabTs').setAttribute('aria-selected', lang === 'ts');
    $('noteList').innerHTML = NOTES[lang].map(([a, b]) => `<li><code>${esc(a)}</code><br>${esc(b)}</li>`).join('');
  }
  $('tabRs').onclick = () => show('rs');
  $('tabTs').onclick = () => show('ts');
  show('rs');


  /* ═════════════ arena game + dual-view netcode visualizer ═════════════
     One authoritative "server" simulation (60 Hz) with a history ring buffer.
     The "client" only ever sees delayed, lossy 20 Hz snapshots, predicts its own
     player instantly, and sends shots upstream. When a shot packet arrives the
     server REWINDS enemy positions to the moment the client was looking at and
     re-runs the hitscan there — that is lag compensation. */
  const W = 800, H = 480, TICK = 1000 / 60, TAU = Math.PI * 2;
  const rand = (a, b) => a + Math.random() * (b - a);
  const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
  const lerp = (a, b, t) => a + (b - a) * t;
  const COL = { me: '#67e8f9', hit: '#fb7185', gold: '#fbbf24', ok: '#5fd0a0', rew: '#22d3ee' };
  const DRONE = ['#fb7185', '#fbbf24', '#a78bfa', '#34d399', '#f472b6', '#60a5fa'];
  const N_ENEMY = 6, ER = 20, SERVER_ER = 23, DMG = 25, CRIT_DMG = 50, RESPAWN = 3000, FREEZE = 170, EVT_LIFE = 1500;

  const panes = $('panes');
  const vw = { c: { cv: $('cvC'), pane: $('paneC') }, s: { cv: $('cvS'), pane: $('paneS') } };
  for (const v of [vw.c, vw.s]) { v.ctx = v.cv.getContext('2d'); v.w = 800; v.h = 480; v.k = 1; }

  /* ───────────── audio: pure Web Audio, zero files ───────────── */
  const audio = { ctx: null, master: null, noise: null, muted: false, step: 0, lastT: {} };
  function ensureAudio() {
    if (!audio.ctx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return false;
      try {
        const ctx = (audio.ctx = new AC());
        audio.master = ctx.createGain(); audio.master.gain.value = 0.5;
        const comp = ctx.createDynamicsCompressor(); comp.threshold.value = -14; comp.ratio.value = 6;
        audio.master.connect(comp); comp.connect(ctx.destination);
        const len = ctx.sampleRate * 1.5, buf = ctx.createBuffer(1, len, ctx.sampleRate), d = buf.getChannelData(0);
        for (let i = 0; i < len; i++) d[i] = Math.random() * 2 - 1;
        audio.noise = buf;
      } catch { audio.ctx = null; return false; }
    }
    if (audio.ctx.state === 'suspended') audio.ctx.resume();
    return true;
  }
  function live(name, gap) { // per-sfx throttle in wall-clock ms
    if (!audio.ctx || audio.muted) return false;
    const n = performance.now();
    if (n - (audio.lastT[name] || 0) < gap) return false;
    audio.lastT[name] = n; return true;
  }
  function tone(type, f0, f1, dur, vol, delay = 0) {
    const c = audio.ctx, t = c.currentTime + delay, o = c.createOscillator(), g = c.createGain();
    o.type = type; o.frequency.setValueAtTime(f0, t); o.frequency.exponentialRampToValueAtTime(Math.max(f1, 1), t + dur);
    g.gain.setValueAtTime(0.0001, t); g.gain.exponentialRampToValueAtTime(vol, t + 0.006);
    g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
    o.connect(g); g.connect(audio.master); o.start(t); o.stop(t + dur + 0.02);
  }
  function noiseBurst(dur, vol, f0, f1, type = 'lowpass', delay = 0) {
    const c = audio.ctx, t = c.currentTime + delay, s = c.createBufferSource(), f = c.createBiquadFilter(), g = c.createGain();
    s.buffer = audio.noise; f.type = type; f.frequency.setValueAtTime(f0, t); f.frequency.exponentialRampToValueAtTime(Math.max(f1, 20), t + dur);
    g.gain.setValueAtTime(vol, t); g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
    s.connect(f); f.connect(g); g.connect(audio.master); s.start(t, Math.random() * 0.5); s.stop(t + dur + 0.02);
  }
  const sfx = {
    laser() { if (!live('laser', 40)) return; tone('sawtooth', 1700, 150, 0.17, 0.2); tone('square', 880, 110, 0.12, 0.07); },
    hit(crit) {
      if (!live('hit', 30)) return;
      tone('sine', 240, 55, 0.14, 0.5); noiseBurst(0.06, 0.3, 4000, 1200, 'highpass');
      if (crit) { tone('triangle', 880, 1760, 0.2, 0.22); tone('triangle', 1320, 2640, 0.2, 0.12, 0.05); }
    },
    explode() {
      if (!live('boom', 60)) return;
      noiseBurst(0.75, 0.8, 2200, 50); tone('sine', 95, 26, 0.7, 0.75); tone('sawtooth', 220, 38, 0.45, 0.16);
    },
    step() { if (!live('step', 120)) return; audio.step ^= 1; tone('triangle', audio.step ? 120 : 96, 62, 0.08, 0.1); },
    ack() { if (!live('ack', 50)) return; tone('sine', 1500, 1500, 0.04, 0.05); },
    spike() { if (!live('spike', 400)) return; tone('sawtooth', 90, 45, 0.5, 0.18); noiseBurst(0.3, 0.25, 600, 80); },
  };
  const muteBtn = $('mute');
  const ICON_ON = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H2v6h4l5 4V5z"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M19 5a10 10 0 0 1 0 14"/></svg>';
  const ICON_OFF = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H2v6h4l5 4V5z"/><path d="m22 9-6 6"/><path d="m16 9 6 6"/></svg>';
  function paintMute() {
    muteBtn.innerHTML = (audio.muted ? ICON_OFF : ICON_ON) + `<span>${audio.muted ? 'Muted' : 'Sound on'}</span>`;
    muteBtn.setAttribute('aria-pressed', audio.muted); muteBtn.setAttribute('aria-label', audio.muted ? 'Unmute sound' : 'Mute sound');
  }
  muteBtn.onclick = () => { ensureAudio(); audio.muted = !audio.muted; paintMute(); if (!audio.muted) sfx.ack(); };
  paintMute();

  /* ───────────── state ───────────── */
  const S = {
    simT: 0, tickN: 0, rtt: 80, loss: 0.05, spikeUntil: 0, mode: 'split', hover: false,
    player: { x: 400, y: 300, vx: 0, vy: 0, aim: -Math.PI / 4, kick: 0 }, trail: [],
    mouse: { x: 640, y: 160 }, keys: new Set(), firing: false, touch: null, lastFire: -1e9, lastStep: 0,
    sp: { x: 400, y: 300, tx: 400, ty: 300, t: -1 },       // player as the SERVER knows it
    viewT: 0, lost: 0, shots: 0, pHits: 0, sHits: 0, kills: 0, lastRewind: 0, fired: false, fps: 60,
  };
  const fxC = { parts: [], rings: [], floats: [], bolts: [], shake: 0, muzzle: null };
  const fxS = { parts: [], rings: [], floats: [], shake: 0 };
  const effRtt = () => S.rtt + (S.simT < S.spikeUntil ? 300 : 0);
  const oneWay = () => effRtt() / 2 + rand(0, 3 + effRtt() * 0.05);

  const E = Array.from({ length: N_ENEMY }, (_, i) => ({
    i, x: rand(80, W - 80), y: rand(60, H - 160), ang: rand(0, TAU), spd: rand(60, 110), turn: rand(0.4, 1.5),
    hp: 100, dead: false, respawnAt: 0, dash: 0, dvx: 0, dvy: 0, dashCd: rand(1.5, 4), flashS: -1e9,
  }));
  const snap = () => E.map((e) => [e.x, e.y, e.dead ? 0 : 1, e.hp]);
  const hist = [];            // server truth ring buffer, one entry per tick
  const rx = [{ t: 0, e: snap() }];   // snapshots the client has received
  const pendSnap = [], pendIn = [], pendShot = [];
  const later = [];           // [{at, fn}] scheduled client-side callbacks
  const events = [];          // server rewind events (for the visualizer)
  const cl = E.map(() => ({ hp: 100, flash: -1e9, killUntil: 0, killed: false, spawn: -1e9 })); // client prediction per drone
  let cView = rx[0].e;

  /* ───────────── sampling helpers ───────────── */
  function sample(buf, t, wrap) {
    let a = buf[0], b = null;
    for (let i = buf.length - 1; i >= 0; i--) if (buf[i].t <= t) { a = buf[i]; b = buf[i + 1] || null; break; }
    if (!b || t <= a.t) return a.e;
    const f = clamp((t - a.t) / (b.t - a.t || 1), 0, 1);
    return a.e.map((p, i) => {
      const q = b.e[i];
      if (Math.abs(p[0] - q[0]) + Math.abs(p[1] - q[1]) > 140) return p;  // teleport (respawn): don't tween
      return [lerp(p[0], q[0], f), lerp(p[1], q[1], f), p[2], p[3]];
    });
  }
  function rayHit(ox, oy, dx, dy, arr, r, skipDead = true) {
    let best = null;
    for (let i = 0; i < arr.length; i++) {
      const p = arr[i]; if (skipDead && !p[2]) continue;
      const cx = p[0] - ox, cy = p[1] - oy, proj = cx * dx + cy * dy;
      if (proj < 0) continue;
      const perp2 = cx * cx + cy * cy - proj * proj;
      if (perp2 > r * r) continue;
      const t = proj - Math.sqrt(r * r - perp2);
      if (!best || t < best.t) best = { i, t: Math.max(t, 0) };
    }
    return best;
  }
  function edgeDist(ox, oy, dx, dy) {
    let t = 1e9;
    if (dx > 0) t = Math.min(t, (W - ox) / dx); else if (dx < 0) t = Math.min(t, -ox / dx);
    if (dy > 0) t = Math.min(t, (H - oy) / dy); else if (dy < 0) t = Math.min(t, -oy / dy);
    return Math.max(t, 0);
  }

  /* ───────────── effects ───────────── */
  function burst(fx, x, y, n, color, o = {}) {
    const spd = o.spd || 260, life = o.life || 520;
    for (let i = 0; i < n; i++) {
      const a = o.ang !== undefined ? o.ang + rand(-(o.spread || 0.9), o.spread || 0.9) : rand(0, TAU), s = rand(0.2, 1) * spd;
      fx.parts.push({ x, y, vx: Math.cos(a) * s, vy: Math.sin(a) * s, l: 0, m: life * rand(0.6, 1), c: Array.isArray(color) ? color[i % color.length] : color, s: (o.size || 2.4) * rand(0.6, 1.5), d: o.drag || 0.9 });
    }
    if (fx.parts.length > 600) fx.parts.splice(0, fx.parts.length - 600);
  }
  const ring = (fx, x, y, c, r1 = 60, m = 420) => fx.rings.push({ x, y, c, r1, l: 0, m });
  const float = (fx, x, y, txt, c, sz = 15, m = 900) => fx.floats.push({ x, y, txt, c, sz, l: 0, m, ox: rand(-10, 10) });
  function stepFx(fx, dt) {
    for (let i = fx.parts.length - 1; i >= 0; i--) {
      const p = fx.parts[i]; p.l += TICK; if (p.l >= p.m) { fx.parts.splice(i, 1); continue; }
      p.vx *= p.d; p.vy *= p.d; p.x += p.vx * dt; p.y += p.vy * dt;
    }
    for (const arr of [fx.rings, fx.floats]) for (let i = arr.length - 1; i >= 0; i--) { arr[i].l += TICK; if (arr[i].l >= arr[i].m) arr.splice(i, 1); }
    fx.shake *= 0.88; if (fx.shake < 0.05) fx.shake = 0;
  }

  /* ───────────── server truth ───────────── */
  function stepEnemy(e, dt) {
    if (e.dead) {
      if (S.simT >= e.respawnAt) {
        e.dead = false; e.hp = 100; e.x = rand(60, W - 60); e.y = rand(50, H - 50); e.dash = 0;
        ring(fxS, e.x, e.y, DRONE[e.i], 50, 500);
      }
      return;
    }
    e.turn -= dt; e.dashCd -= dt;
    if (e.turn <= 0) { e.ang += rand(-1.3, 1.3); e.turn = rand(0.5, 1.6); e.spd = rand(55, 115); }
    if (e.dashCd <= 0) { // idle jink
      const a = e.ang + (Math.random() < 0.5 ? 1 : -1) * Math.PI / 2; e.dash = 0.22; e.dvx = Math.cos(a) * 300; e.dvy = Math.sin(a) * 300; e.dashCd = rand(2.2, 4.5);
    }
    let vx = Math.cos(e.ang) * e.spd, vy = Math.sin(e.ang) * e.spd;
    if (e.dash > 0) { e.dash -= dt; vx += e.dvx; vy += e.dvy; }
    e.x += vx * dt; e.y += vy * dt;
    const m = 28;
    if (e.x < m) { e.x = m; e.ang = Math.PI - e.ang; } else if (e.x > W - m) { e.x = W - m; e.ang = Math.PI - e.ang; }
    if (e.y < m + 20) { e.y = m + 20; e.ang = -e.ang; } else if (e.y > H - m) { e.y = H - m; e.ang = -e.ang; }
  }

  /* a shot packet reaches the server: REWIND, re-run the hitscan, apply damage */
  function serverFire(k) {
    const ghosts = sample(hist, k.viewT, false);            // where the shooter saw everything
    const real = snap();
    const h = rayHit(k.ox, k.oy, k.dx, k.dy, ghosts, SERVER_ER);
    const rewind = Math.round(S.simT - k.viewT);
    S.lastRewind = rewind;
    const ev = { t0: S.simT, k, ghosts, real, hit: h, rewind, result: 'MISS', dmg: k.dmg, crit: k.crit };
    ev.end = h ? Math.min(h.t, 1e4) : edgeDist(k.ox, k.oy, k.dx, k.dy);
    if (h) {
      const e = E[h.i];
      if (e.dead) ev.result = 'REJECT';
      else {
        e.hp -= k.dmg; e.flashS = S.simT; ev.result = 'HIT'; S.sHits++;
        const gx = ghosts[h.i][0], gy = ghosts[h.i][1];
        burst(fxS, e.x, e.y, 14, [COL.rew, '#fff'], { spd: 200 }); float(fxS, e.x, e.y - 24, k.crit ? `CRIT −${k.dmg}` : `−${k.dmg} HP`, k.crit ? COL.gold : '#fff', k.crit ? 18 : 14);
        fxS.shake = Math.max(fxS.shake, k.crit ? 6 : 3);
        if (e.hp <= 0) {
          e.dead = true; e.respawnAt = S.simT + RESPAWN; burst(fxS, e.x, e.y, 42, [DRONE[e.i], '#fff', COL.gold], { spd: 340, life: 800 }); ring(fxS, e.x, e.y, DRONE[e.i], 90, 600); fxS.shake = 9;
        }
        later.push({ at: S.simT + oneWay(), fn: () => { // confirmation reaches the client
          const p = cView[h.i] || [gx, gy]; float(fxC, p[0], p[1] - 34, '✓ server', COL.ok, 11, 700); sfx.ack();
        } });
      }
    }
    // dodge: drones react to the (real, current) laser line — the client already saw this shot land
    for (const e of E) {
      if (e.dead || (h && e.i === h.i && ev.result === 'HIT' && e.hp <= 0)) continue;
      const cx = e.x - k.ox, cy = e.y - k.oy, proj = cx * k.dx + cy * k.dy;
      if (proj < 0) continue;
      const side = cx * k.dy - cy * k.dx, perp = Math.abs(side);
      if (perp < 75 && Math.random() < 0.6) {
        const s = Math.sign(side) || 1; e.dash = 0.3; e.dvx = k.dy * s * 380; e.dvy = -k.dx * s * 380;
      }
    }
    ev.frozen = snap();
    events.push(ev); if (events.length > 4) events.shift();
  }

  /* ───────────── client: fire / predict ───────────── */
  function fire() {
    if (S.simT - S.lastFire < 150) return;
    S.lastFire = S.simT; S.shots++; S.fired = true; $('hint').classList.add('gone');
    const p = S.player;
    let dx = Math.cos(p.aim), dy = Math.sin(p.aim);
    const ox = p.x + dx * 20, oy = p.y + dy * 20;
    const crit = Math.random() < 0.18, dmg = crit ? CRIT_DMG : DMG;
    const shown = cView.map((q, i) => [q[0], q[1], q[2] && !cl[i].killed ? 1 : 0, q[3]]);
    const h = rayHit(ox, oy, dx, dy, shown, ER);
    const len = h ? h.t : edgeDist(ox, oy, dx, dy);
    const bolt = { x0: ox, y0: oy, x1: ox + dx * len, y1: oy + dy * len, t0: S.simT, dur: Math.max(len / 1.9, 40), ang: p.aim };
    fxC.bolts.push(bolt);
    p.kick = 1; fxC.shake = Math.max(fxC.shake, 3); fxC.muzzle = { t: S.simT, x: ox, y: oy, a: p.aim };
    burst(fxC, ox, oy, 6, [COL.me, '#fff'], { spd: 220, ang: p.aim, spread: 0.5, life: 260, size: 1.8 });
    sfx.laser();
    // instant, predicted impact (the client never waits for the server)
    if (h) {
      S.pHits++;
      later.push({ at: S.simT + bolt.dur, fn: () => {
        const c = cl[h.i]; c.hp -= dmg; c.flash = S.simT;
        const px = bolt.x1, py = bolt.y1;
        burst(fxC, px, py, 16, [COL.me, '#fff', DRONE[h.i]], { spd: 280 }); ring(fxC, px, py, '#fff', 26, 260);
        float(fxC, px, py - 26, crit ? `CRIT! −${dmg}` : `−${dmg} HP`, crit ? COL.gold : '#fff', crit ? 21 : 15);
        fxC.shake = Math.max(fxC.shake, crit ? 8 : 5); sfx.hit(crit);
        if (c.hp <= 0 && !c.killed) {
          c.killed = true; c.killUntil = S.simT + RESPAWN; S.kills++;
          const q = cView[h.i];
          burst(fxC, q[0], q[1], 46, [DRONE[h.i], '#fff', COL.gold, COL.me], { spd: 360, life: 850, size: 3 }); ring(fxC, q[0], q[1], DRONE[h.i], 100, 650); ring(fxC, q[0], q[1], '#fff', 60, 350);
          float(fxC, q[0], q[1] - 40, 'DRONE DOWN', COL.hit, 13, 1100);
          fxC.shake = 14; sfx.explode();
        }
      } });
    }
    // upstream packet: unreliable → a loss costs a retransmit
    let delay = oneWay(); if (Math.random() < S.loss) { delay += Math.max(120, effRtt()); S.lost++; }
    pendShot.push({ arrive: S.simT + delay, k: { ox, oy, dx, dy, viewT: S.viewT, dmg, crit } });
  }

  /* ───────────── fixed-step tick ───────────── */
  function axis() {
    const K = S.keys; let x = (K.has('d') || K.has('arrowright') ? 1 : 0) - (K.has('a') || K.has('arrowleft') ? 1 : 0), y = (K.has('s') || K.has('arrowdown') ? 1 : 0) - (K.has('w') || K.has('arrowup') ? 1 : 0);
    const t = S.touch;
    if (t && t.moved) { const p = S.player, vx = t.x - p.x, vy = t.y - p.y, d = Math.hypot(vx, vy); if (d > 10) { x = vx / d; y = vy / d; } }
    const m = Math.hypot(x, y); return m > 1 ? [x / m, y / m] : [x, y];
  }
  function tick() {
    const dt = TICK / 1000; S.simT += TICK; S.tickN++;
    const p = S.player, [ax, ay] = axis(), SPEED = 235;
    p.vx += (ax * SPEED - p.vx) * Math.min(1, dt * 11); p.vy += (ay * SPEED - p.vy) * Math.min(1, dt * 11);
    p.x = clamp(p.x + p.vx * dt, 18, W - 18); p.y = clamp(p.y + p.vy * dt, 18, H - 18);
    p.aim = Math.atan2(S.mouse.y - p.y, S.mouse.x - p.x); p.kick *= 0.82;
    const sp = Math.hypot(p.vx, p.vy);
    if (sp > 70 && S.simT - S.lastStep > 230) { S.lastStep = S.simT; sfx.step(); }
    if (sp > 20 || S.tickN % 3 === 0) { S.trail.push({ x: p.x, y: p.y }); if (S.trail.length > 26) S.trail.shift(); }
    if (S.firing) fire();

    for (const e of E) stepEnemy(e, dt);
    hist.push({ t: S.simT, e: snap() }); while (hist[0].t < S.simT - 3500) hist.shift();

    // downstream: 20 Hz snapshots, lossy
    if (S.tickN % 3 === 0) { if (Math.random() >= S.loss) pendSnap.push({ t: S.simT, arrive: S.simT + oneWay(), e: snap() }); else S.lost++; }
    // upstream: 30 Hz input state
    if (S.tickN % 2 === 0) { if (Math.random() >= S.loss) pendIn.push({ t: S.simT, arrive: S.simT + oneWay(), x: p.x, y: p.y }); else S.lost++; }
    for (let i = pendSnap.length - 1; i >= 0; i--) if (pendSnap[i].arrive <= S.simT) {
      const s = pendSnap.splice(i, 1)[0]; let j = rx.length; while (j > 0 && rx[j - 1].t > s.t) j--; rx.splice(j, 0, s);
    }
    while (rx.length > 70) rx.shift();
    for (let i = pendIn.length - 1; i >= 0; i--) if (pendIn[i].arrive <= S.simT) { const q = pendIn.splice(i, 1)[0]; if (q.t > S.sp.t) { S.sp.t = q.t; S.sp.tx = q.x; S.sp.ty = q.y; } }
    pendShot.sort((a, b) => a.arrive - b.arrive);
    while (pendShot.length && pendShot[0].arrive <= S.simT) serverFire(pendShot.shift().k);
    S.sp.x = lerp(S.sp.x, S.sp.tx, 0.25); S.sp.y = lerp(S.sp.y, S.sp.ty, 0.25);

    // client render time: slew towards (server clock − one-way − 50 ms interpolation delay), never past newest snapshot
    const target = S.simT - effRtt() / 2 - 50;
    S.viewT += TICK + clamp((target - (S.viewT + TICK)) * 0.06, -TICK * 0.6, TICK * 0.6);
    S.viewT = Math.min(S.viewT, rx[rx.length - 1].t);
    cView = sample(rx, S.viewT);
    for (let i = 0; i < N_ENEMY; i++) { // predicted-kill timeout → show the respawned drone again
      const c = cl[i];
      if (c.killed && S.simT >= c.killUntil && cView[i][2]) { c.killed = false; c.hp = 100; c.spawn = S.simT; ring(fxC, cView[i][0], cView[i][1], DRONE[i], 50, 500); }
    }
    for (let i = later.length - 1; i >= 0; i--) if (later[i].at <= S.simT) later.splice(i, 1)[0].fn();
    for (let i = fxC.bolts.length - 1; i >= 0; i--) if (S.simT - fxC.bolts[i].t0 > fxC.bolts[i].dur + 120) fxC.bolts.splice(i, 1);
    while (events.length && S.simT - events[0].t0 > EVT_LIFE) events.shift();
    stepFx(fxC, dt); stepFx(fxS, dt);
  }

  /* ───────────── rendering ───────────── */
  function prep(v, fx) {
    const { ctx } = v, k = v.k;
    ctx.setTransform(k, 0, 0, k, 0, 0);
    ctx.fillStyle = '#09090b'; ctx.fillRect(0, 0, W, H);
    if (fx.shake) ctx.translate(rand(-fx.shake, fx.shake), rand(-fx.shake, fx.shake));
  }
  function grid(ctx, tint) {
    ctx.strokeStyle = tint; ctx.lineWidth = 1; ctx.beginPath();
    for (let x = 0; x <= W; x += 40) { ctx.moveTo(x + 0.5, 0); ctx.lineTo(x + 0.5, H); }
    for (let y = 0; y <= H; y += 40) { ctx.moveTo(0, y + 0.5); ctx.lineTo(W, y + 0.5); }
    ctx.stroke();
    ctx.strokeStyle = tint.replace(/[\d.]+\)$/, '0.55)'); ctx.lineWidth = 2; ctx.strokeRect(3, 3, W - 6, H - 6);
  }
  function hexPath(ctx, r) { ctx.beginPath(); for (let i = 0; i < 6; i++) { const a = i * TAU / 6 + Math.PI / 6; ctx[i ? 'lineTo' : 'moveTo'](Math.cos(a) * r, Math.sin(a) * r); } ctx.closePath(); }
  function drone(ctx, x, y, i, o = {}) {
    const col = o.color || DRONE[i], t = S.simT, sc = o.scale === undefined ? 1 : o.scale;
    ctx.save(); ctx.translate(x, y); ctx.scale(sc, sc); ctx.globalAlpha = o.alpha === undefined ? 1 : o.alpha;
    if (o.ghost) {
      ctx.setLineDash([4, 4]); ctx.strokeStyle = o.color; ctx.lineWidth = o.bold ? 2 : 1.2; ctx.beginPath(); ctx.arc(0, 0, ER, 0, TAU); ctx.stroke();
      if (o.bold) { ctx.fillStyle = 'rgba(34,211,238,0.18)'; ctx.fill(); }
      ctx.restore(); return;
    }
    ctx.shadowColor = col; ctx.shadowBlur = 16;
    ctx.save(); ctx.rotate(t * 0.004 * (i % 2 ? 1 : -1)); ctx.strokeStyle = col; ctx.lineWidth = 2.2; ctx.beginPath(); ctx.arc(0, 0, 17, 0, Math.PI * 1.45); ctx.stroke();
    ctx.beginPath(); ctx.arc(0, 0, 17, Math.PI * 1.6, Math.PI * 1.9); ctx.stroke(); ctx.restore();
    hexPath(ctx, 11); ctx.fillStyle = '#16161c'; ctx.fill(); ctx.strokeStyle = col; ctx.lineWidth = 2; ctx.stroke();
    ctx.shadowBlur = 0; ctx.beginPath(); ctx.arc(0, 0, 4 + Math.sin(t * 0.01 + i) * 0.8, 0, TAU); ctx.fillStyle = col; ctx.fill();
    if (o.flash > 0) { hexPath(ctx, 19); ctx.fillStyle = `rgba(255,255,255,${o.flash})`; ctx.fill(); }
    ctx.restore();
    if (o.hp !== undefined && o.hp < 1) {
      ctx.fillStyle = '#27272a'; ctx.fillRect(x - 15, y - 31, 30, 4);
      ctx.fillStyle = o.hp > 0.5 ? COL.ok : o.hp > 0.25 ? COL.gold : COL.hit; ctx.fillRect(x - 15, y - 31, 30 * Math.max(o.hp, 0), 4);
    }
  }
  function ship(ctx, x, y, aim, kick, col, alpha = 1, dashed = false) {
    ctx.save(); ctx.translate(x, y); ctx.rotate(aim); ctx.globalAlpha = alpha; const s = 1 + kick * 0.18;
    ctx.translate(-kick * 4, 0); ctx.scale(s, s);
    if (dashed) ctx.setLineDash([3, 3]); else { ctx.shadowColor = col; ctx.shadowBlur = 18; }
    ctx.beginPath(); ctx.moveTo(15, 0); ctx.lineTo(-10, 10); ctx.lineTo(-5, 0); ctx.lineTo(-10, -10); ctx.closePath();
    if (!dashed) { ctx.fillStyle = col; ctx.fill(); } else { ctx.strokeStyle = col; ctx.lineWidth = 1.6; ctx.stroke(); }
    ctx.restore();
  }
  function drawFx(ctx, fx) {
    ctx.save(); ctx.globalCompositeOperation = 'lighter';
    for (const r of fx.rings) { const f = r.l / r.m; ctx.globalAlpha = (1 - f) * 0.8; ctx.strokeStyle = r.c; ctx.lineWidth = 3 * (1 - f) + 0.5; ctx.beginPath(); ctx.arc(r.x, r.y, 6 + (r.r1 - 6) * (1 - (1 - f) * (1 - f)), 0, TAU); ctx.stroke(); }
    for (const p of fx.parts) { const f = 1 - p.l / p.m; ctx.globalAlpha = f; ctx.fillStyle = p.c; const s = p.s * (0.4 + f * 0.8); ctx.fillRect(p.x - s / 2, p.y - s / 2, s, s); }
    ctx.restore();
  }
  function drawFloats(ctx, fx) {
    ctx.textAlign = 'center';
    for (const f of fx.floats) {
      const k = f.l / f.m, pop = k < 0.12 ? 0.6 + (k / 0.12) * 0.55 : 1.15 - Math.min((k - 0.12) * 0.3, 0.15);
      ctx.save(); ctx.globalAlpha = k > 0.6 ? 1 - (k - 0.6) / 0.4 : 1; ctx.translate(f.x + f.ox, f.y - k * 46); ctx.scale(pop, pop);
      ctx.font = `600 ${f.sz}px "JetBrains Mono", monospace`; ctx.lineWidth = 4; ctx.strokeStyle = 'rgba(9,9,11,0.85)'; ctx.strokeText(f.txt, 0, 0); ctx.fillStyle = f.c; ctx.fillText(f.txt, 0, 0); ctx.restore();
    }
  }
  const tagFont = '500 11px "JetBrains Mono", monospace';

  function renderClient() {
    const v = vw.c, ctx = v.ctx; prep(v, fxC); grid(ctx, 'rgba(103,232,249,0.055)');
    const p = S.player;
    // where the server believes you are (dashed ring) — the gap IS the latency
    const gap = Math.hypot(S.sp.x - p.x, S.sp.y - p.y);
    if (gap > 6) { ship(ctx, S.sp.x, S.sp.y, p.aim, 0, '#a1a1aa', 0.55, true); ctx.fillStyle = 'rgba(161,161,170,0.8)'; ctx.font = tagFont; ctx.textAlign = 'center'; ctx.fillText('server sees you', S.sp.x, S.sp.y - 20); }
    // trail
    ctx.save(); ctx.globalCompositeOperation = 'lighter'; ctx.lineCap = 'round';
    for (let i = 1; i < S.trail.length; i++) { const a = S.trail[i - 1], b = S.trail[i], f = i / S.trail.length; ctx.strokeStyle = `rgba(103,232,249,${f * 0.5})`; ctx.lineWidth = f * 7; ctx.beginPath(); ctx.moveTo(a.x, a.y); ctx.lineTo(b.x, b.y); ctx.stroke(); }
    ctx.restore();
    // drones (as the client sees them: delayed snapshots)
    for (let i = 0; i < N_ENEMY; i++) {
      const q = cView[i], c = cl[i]; if (!q[2] || c.killed) continue;
      const sp = clamp((S.simT - c.spawn) / 350, 0, 1);
      drone(ctx, q[0], q[1], i, { flash: clamp(1 - (S.simT - c.flash) / 130, 0, 1) * 0.9, hp: c.hp / 100, scale: 0.4 + 0.6 * sp, alpha: 0.3 + 0.7 * sp });
    }
    // lasers
    ctx.save(); ctx.globalCompositeOperation = 'lighter'; ctx.lineCap = 'round';
    for (const b of fxC.bolts) {
      const k = (S.simT - b.t0) / b.dur, len = Math.hypot(b.x1 - b.x0, b.y1 - b.y0), dx = Math.cos(b.ang), dy = Math.sin(b.ang);
      const head = Math.min(k, 1) * len, tail = Math.max(head - 150, 0) + (k > 1 ? (k - 1) * b.dur * 1.9 : 0); if (tail >= len) continue;
      const fade = k > 1 ? Math.max(0, 1 - (k - 1) * b.dur / 120) : 1; if (fade <= 0) continue;
      const gx = ctx.createLinearGradient(b.x0 + dx * tail, b.y0 + dy * tail, b.x0 + dx * head, b.y0 + dy * head);
      gx.addColorStop(0, 'rgba(103,232,249,0)'); gx.addColorStop(1, `rgba(180,250,255,${fade})`);
      ctx.strokeStyle = gx; ctx.lineWidth = 8; ctx.globalAlpha = 0.28; ctx.beginPath(); ctx.moveTo(b.x0 + dx * tail, b.y0 + dy * tail); ctx.lineTo(b.x0 + dx * head, b.y0 + dy * head); ctx.stroke();
      ctx.globalAlpha = 1; ctx.lineWidth = 2.4; ctx.stroke();
    }
    ctx.restore();
    drawFx(ctx, fxC);
    // player + muzzle flash
    ship(ctx, p.x, p.y, p.aim, p.kick, COL.me);
    const mz = fxC.muzzle; if (mz && S.simT - mz.t < 70) {
      ctx.save(); ctx.globalCompositeOperation = 'lighter'; ctx.translate(mz.x, mz.y); ctx.rotate(mz.a); const f = 1 - (S.simT - mz.t) / 70;
      ctx.fillStyle = `rgba(200,252,255,${f})`; ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(10 + 16 * f, -5 * f); ctx.lineTo(22 * f + 8, 0); ctx.lineTo(10 + 16 * f, 5 * f); ctx.fill(); ctx.restore();
    }
    // reticle
    const m = S.mouse; ctx.save(); ctx.translate(m.x, m.y); ctx.strokeStyle = 'rgba(103,232,249,0.9)'; ctx.lineWidth = 1.5;
    const rr = 9 + p.kick * 5; ctx.beginPath(); ctx.arc(0, 0, rr, 0, TAU); ctx.moveTo(-rr - 5, 0); ctx.lineTo(-rr + 3, 0); ctx.moveTo(rr - 3, 0); ctx.lineTo(rr + 5, 0); ctx.moveTo(0, -rr - 5); ctx.lineTo(0, -rr + 3); ctx.moveTo(0, rr - 3); ctx.lineTo(0, rr + 5); ctx.stroke(); ctx.restore();
    drawFloats(ctx, fxC);
    // aim line (faint)
    ctx.strokeStyle = 'rgba(103,232,249,0.07)'; ctx.setLineDash([2, 8]); ctx.beginPath(); ctx.moveTo(p.x, p.y); ctx.lineTo(m.x, m.y); ctx.stroke(); ctx.setLineDash([]);
  }

  function renderServer() {
    const v = vw.s, ctx = v.ctx; prep(v, fxS); grid(ctx, 'rgba(251,191,36,0.05)');
    const last = events[events.length - 1], age = last ? S.simT - last.t0 : 1e9, frozen = last && age < FREEZE;
    // drones: authoritative positions (frozen for a beat while the rewind plays)
    const real = frozen ? last.frozen : null;
    for (let i = 0; i < N_ENEMY; i++) {
      const e = E[i], q = real ? real[i] : [e.x, e.y, e.dead ? 0 : 1]; if (!q[2]) continue;
      drone(ctx, q[0], q[1], i, { flash: clamp(1 - (S.simT - e.flashS) / 130, 0, 1) * 0.9, hp: e.hp / 100, alpha: events.length ? 0.55 + 0.45 * (frozen ? 0 : 1) : 1 });
    }
    // rewind trace(s)
    for (const ev of events) {
      const a = S.simT - ev.t0, f = clamp(1 - a / EVT_LIFE, 0, 1), k = ev.k, fz = a < FREEZE;
      ctx.save(); ctx.globalAlpha = Math.min(1, f * 1.6);
      for (let i = 0; i < N_ENEMY; i++) { const g = ev.ghosts[i]; if (!g[2]) continue; const isHit = ev.hit && ev.hit.i === i; if (ev !== last && !isHit) continue; drone(ctx, g[0], g[1], i, { ghost: true, color: isHit ? COL.rew : 'rgba(34,211,238,0.6)', bold: isHit && ev.result !== 'MISS' }); }
      // the shot, drawn through the REWOUND world
      ctx.globalCompositeOperation = 'lighter'; ctx.lineCap = 'round'; ctx.strokeStyle = ev.result === 'HIT' ? COL.rew : '#a1a1aa';
      ctx.lineWidth = fz ? 3 : 1.6; ctx.beginPath(); ctx.moveTo(k.ox, k.oy); ctx.lineTo(k.ox + k.dx * ev.end, k.oy + k.dy * ev.end); ctx.stroke();
      ctx.globalCompositeOperation = 'source-over';
      if (ev.hit) { // time-travel arrow: where the target WAS → where it is NOW
        const g = ev.ghosts[ev.hit.i], r = E[ev.hit.i];
        ctx.setLineDash([5, 5]); ctx.strokeStyle = COL.gold; ctx.lineWidth = 1.5; ctx.beginPath(); ctx.moveTo(g[0], g[1]); ctx.lineTo(r.x, r.y); ctx.stroke(); ctx.setLineDash([]);
        const ang = Math.atan2(r.y - g[1], r.x - g[0]); ctx.save(); ctx.translate(r.x, r.y); ctx.rotate(ang); ctx.fillStyle = COL.gold; ctx.beginPath(); ctx.moveTo(-ER - 2, 0); ctx.lineTo(-ER - 10, -4); ctx.lineTo(-ER - 10, 4); ctx.fill(); ctx.restore();
        ctx.font = tagFont; ctx.textAlign = 'center'; ctx.fillStyle = COL.rew; ctx.fillText(`t − ${ev.rewind} ms`, g[0], g[1] - 30);
        ctx.fillStyle = COL.gold; ctx.fillText(`moved ${Math.round(Math.hypot(r.x - g[0], r.y - g[1]))} px since`, (g[0] + r.x) / 2, (g[1] + r.y) / 2 - 8);
      }
      ctx.restore();
    }
    // player as the server knows it
    ship(ctx, S.sp.x, S.sp.y, S.player.aim, 0, '#e4e4e7', 0.9);
    ctx.fillStyle = 'rgba(228,228,231,0.7)'; ctx.font = tagFont; ctx.textAlign = 'center'; ctx.fillText(`you · −${Math.round(effRtt() / 2)}ms`, S.sp.x, S.sp.y + 28);
    drawFx(ctx, fxS); drawFloats(ctx, fxS);
    // freeze-frame treatment
    if (frozen) {
      const f = 1 - age / FREEZE;
      ctx.fillStyle = `rgba(34,211,238,${0.09 * f})`; ctx.fillRect(0, 0, W, H);
      ctx.fillStyle = `rgba(34,211,238,${0.06 * f})`; for (let y = 0; y < H; y += 4) ctx.fillRect(0, y, W, 1);
    }
    if (last && S.simT - last.t0 < EVT_LIFE) { // verdict banner
      const f = clamp(1 - (S.simT - last.t0) / EVT_LIFE, 0, 1), txt = `⏪ REWIND −${last.rewind}ms  →  ${last.result === 'HIT' ? (last.crit ? `HIT ✓ CRIT −${last.dmg}` : `HIT ✓ −${last.dmg} HP`) : last.result === 'MISS' ? 'MISS' : 'REJECTED (already dead)'}`;
      ctx.font = '600 13px "JetBrains Mono", monospace'; const w = ctx.measureText(txt).width + 28;
      ctx.globalAlpha = Math.min(1, f * 2.2); ctx.fillStyle = 'rgba(9,9,11,0.88)'; ctx.strokeStyle = last.result === 'HIT' ? COL.rew : '#71717a'; ctx.lineWidth = 1;
      ctx.beginPath(); ctx.roundRect(W / 2 - w / 2, 40, w, 30, 8); ctx.fill(); ctx.stroke(); ctx.fillStyle = last.result === 'HIT' ? COL.rew : '#d4d4d8'; ctx.textAlign = 'center'; ctx.fillText(txt, W / 2, 59); ctx.globalAlpha = 1;
    }
  }

  /* ───────────── sizing, input, UI ───────────── */
  function resize() {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    for (const v of [vw.c, vw.s]) {
      const r = v.pane.getBoundingClientRect(); if (!r.width) continue;
      const w = Math.round(r.width * dpr), h = Math.round(r.height * dpr);
      if (v.cv.width !== w || v.cv.height !== h) { v.cv.width = w; v.cv.height = h; }
      v.k = w / W;
    }
  }
  const ro = new ResizeObserver(resize); ro.observe(vw.c.pane); ro.observe(vw.s.pane);
  function setMode(m) {
    S.mode = m; panes.dataset.mode = m;
    document.querySelectorAll('#modes button').forEach((b) => b.setAttribute('aria-pressed', b.dataset.mode === m));
    requestAnimationFrame(resize);
  }
  document.querySelectorAll('#modes button').forEach((b) => (b.onclick = () => setMode(b.dataset.mode)));
  if (matchMedia('(max-width: 760px)').matches) setMode('client');

  const toWorld = (e, cv) => { const r = cv.getBoundingClientRect(); return { x: clamp((e.clientX - r.left) / r.width * W, 0, W), y: clamp((e.clientY - r.top) / r.height * H, 0, H) }; };
  for (const v of [vw.c, vw.s]) {
    v.cv.addEventListener('pointermove', (e) => { const w = toWorld(e, v.cv); if (S.touch && S.touch.id === e.pointerId) { S.touch.x = w.x; S.touch.y = w.y; if (Math.hypot(w.x - S.touch.sx, w.y - S.touch.sy) > 14) S.touch.moved = true; } if (e.pointerType !== 'touch') S.mouse = w; });
    v.cv.addEventListener('pointerdown', (e) => {
      ensureAudio(); panes.focus({ preventScroll: true }); const w = toWorld(e, v.cv);
      try { v.cv.setPointerCapture(e.pointerId); } catch {}
      if (e.pointerType === 'touch') { S.touch = { id: e.pointerId, sx: w.x, sy: w.y, x: w.x, y: w.y, moved: false, t0: performance.now() }; }
      else if (e.button === 0) { S.mouse = w; S.firing = true; }
      e.preventDefault();
    });
    const up = (e) => {
      if (S.touch && S.touch.id === e.pointerId) { const t = S.touch; if (!t.moved && performance.now() - t.t0 < 350) { S.mouse = { x: t.x, y: t.y }; S.player.aim = Math.atan2(t.y - S.player.y, t.x - S.player.x); fire(); } S.touch = null; }
      else if (e.pointerType !== 'touch') S.firing = false;
    };
    v.cv.addEventListener('pointerup', up); v.cv.addEventListener('pointercancel', up);
    v.cv.addEventListener('contextmenu', (e) => e.preventDefault());
  }
  panes.addEventListener('pointerenter', () => (S.hover = true));
  panes.addEventListener('pointerleave', () => (S.hover = false));
  const typing = (t) => t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT');
  const MOVE = new Set(['w', 'a', 's', 'd', 'arrowup', 'arrowdown', 'arrowleft', 'arrowright']);
  window.addEventListener('keydown', (e) => {
    const k = e.key.toLowerCase(), act = (S.hover || document.activeElement === panes) && !typing(e.target);
    if (!act || e.ctrlKey || e.metaKey || e.altKey) return;
    if (MOVE.has(k)) { ensureAudio(); S.keys.add(k); e.preventDefault(); }
    else if (k === ' ' && e.target.tagName !== 'BUTTON') { ensureAudio(); S.spaceDown = true; S.firing = true; e.preventDefault(); }
  });
  window.addEventListener('keyup', (e) => { const k = e.key.toLowerCase(); S.keys.delete(k); if (k === ' ' && S.spaceDown) { S.spaceDown = false; S.firing = false; } });
  window.addEventListener('blur', () => { S.keys.clear(); S.firing = false; });
  window.addEventListener('pointerup', () => { if (!S.spaceDown) S.firing = false; });

  const ping = $('ping'), loss = $('loss');
  ping.oninput = () => { S.rtt = +ping.value; $('pingO').textContent = `${S.rtt} ms`; };
  loss.oninput = () => { S.loss = +loss.value / 100; $('lossO').textContent = `${loss.value} %`; };
  $('spike').onclick = () => { ensureAudio(); S.spikeUntil = S.simT + 1800; sfx.spike(); fxC.shake = Math.max(fxC.shake, 4); };

  /* ───────────── telemetry ───────────── */
  const T = { rtt: $('sRtt'), rew: $('sRew'), acc: $('sAcc'), kills: $('sKills'), lost: $('sLost'), fps: $('sFps'), cTag: $('tagC'), sTag: $('tagS'), cTel: $('telC'), sTel: $('telS') };
  function hud() {
    const r = Math.round(effRtt()), spiking = S.simT < S.spikeUntil;
    T.rtt.textContent = r; T.rtt.parentElement.parentElement.classList.toggle('warn', spiking);
    T.rew.textContent = S.lastRewind ? `−${S.lastRewind}` : '—';
    T.acc.textContent = S.shots ? `${Math.round(S.sHits / S.shots * 100)}` : '—';
    T.kills.textContent = S.kills; T.lost.textContent = S.lost; T.fps.textContent = Math.round(S.fps);
    T.cTag.textContent = 'CLIENT · PREDICTED · +0ms';
    T.sTag.textContent = `SERVER · AUTHORITATIVE · input −${Math.round(r / 2)}ms`;
    const p = S.player;
    T.cTel.textContent = `pos ${p.x.toFixed(0)},${p.y.toFixed(0)}  aim ${(p.aim * 57.3).toFixed(0)}°  drones seen −${Math.round(S.simT - S.viewT)}ms`;
    T.sTel.textContent = `tick 60Hz  snap 20Hz  shots ${S.shots}  confirmed ${S.sHits}  lag-comp window ${S.lastRewind || 0}ms`;
  }
  setInterval(hud, 150); hud();

  /* ───────────── main loop ───────────── */
  let acc = 0, last = performance.now(), onScreen = true, fAcc = 0, fN = 0;
  new IntersectionObserver((es) => { onScreen = es[0].isIntersecting; last = performance.now(); }).observe(panes);
  document.addEventListener('visibilitychange', () => (last = performance.now()));
  function frame(now) {
    requestAnimationFrame(frame);
    if (!onScreen || document.hidden) return;
    const dt = Math.min(now - last, 100); last = now; acc += dt;
    while (acc >= TICK) { tick(); acc -= TICK; }
    if (S.mode !== 'server') renderClient();
    if (S.mode !== 'client') renderServer();
    fAcc += dt; fN++; if (fAcc >= 500) { S.fps = fN * 1000 / fAcc; fAcc = 0; fN = 0; }
  }
  resize(); requestAnimationFrame(frame);
  window.__cyg = { S, E, cl, fire, events, hist, rx };   // handy for poking in devtools
})();
