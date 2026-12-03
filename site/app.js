/* Living background: drifting particles + constellation threads that bend around the pointer. */
(() => {
  'use strict';
  const cv = document.getElementById('bgCanvas');
  const ctx = cv && cv.getContext('2d');
  if (!ctx) return;
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const ACC = '200,255,61', ORG = '255,107,61';
  let w = 0, h = 0, dpr = 1, P = [], last = performance.now(), t = 0, visible = true;
  const ptr = { x: -9999, y: -9999, tx: -9999, ty: -9999, vx: 0, vy: 0, on: 0, a: 0 };
  const LINK = 150, PR = 190;

  function resize() {
    dpr = Math.min(window.devicePixelRatio || 1, 2);
    w = innerWidth; h = innerHeight;
    cv.width = w * dpr; cv.height = h * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const n = Math.min(130, Math.round(w * h / 11000));
    while (P.length < n) P.push(spawn());
    P.length = n;
  }
  function spawn() {
    const z = Math.random();                       // depth: 0 far, 1 near
    return { x: Math.random() * w, y: Math.random() * h, ox: 0, oy: 0, z, r: 0.7 + z * 1.7, s: 0.4 + Math.random() * 0.9, ph: Math.random() * 6.283, hot: Math.random() < 0.12 };
  }
  addEventListener('resize', resize);
  addEventListener('pointermove', (e) => { ptr.tx = e.clientX; ptr.ty = e.clientY; ptr.on = 1; if (ptr.x < -999) { ptr.x = ptr.tx; ptr.y = ptr.ty; } }, { passive: true });
  document.addEventListener('pointerleave', () => { ptr.on = 0; });
  document.addEventListener('visibilitychange', () => { visible = !document.hidden; last = performance.now(); if (visible) requestAnimationFrame(frame); });

  function frame(now) {
    if (!visible) return;
    const dt = Math.min((now - last) / 1000, 0.05); last = now; t += dt;
    // smooth the pointer; track its velocity so quick sweeps push harder
    const nx = ptr.x + (ptr.tx - ptr.x) * (1 - Math.exp(-dt * 9)), ny = ptr.y + (ptr.ty - ptr.y) * (1 - Math.exp(-dt * 9));
    ptr.vx += ((nx - ptr.x) / Math.max(dt, 1e-3) - ptr.vx) * 0.15; ptr.vy += ((ny - ptr.y) / Math.max(dt, 1e-3) - ptr.vy) * 0.15;
    ptr.x = nx; ptr.y = ny; ptr.a += (ptr.on - ptr.a) * (1 - Math.exp(-dt * 4));
    const speed = Math.min(Math.hypot(ptr.vx, ptr.vy) / 1200, 1);
    const sy = scrollY * 0.12;

    ctx.clearRect(0, 0, w, h);
    // drifting nebula: slow luminous blobs give the field depth
    ctx.globalCompositeOperation = 'lighter';
    for (let k = 0; k < 4; k++) {
      const bx = w * (0.5 + 0.42 * Math.sin(t * 0.07 + k * 1.9)) + (ptr.x - w / 2) * 0.03 * (k + 1), by = h * (0.5 + 0.4 * Math.cos(t * 0.05 + k * 2.7)), br = Math.max(w, h) * (0.32 + 0.06 * k);
      const ng = ctx.createRadialGradient(bx, by, 0, bx, by, br), c = ['255,255,255', '200,200,200', '255,255,255', '150,150,150'][k];
      ng.addColorStop(0, `rgba(${c},${k === 2 ? 0.05 : 0.11})`); ng.addColorStop(1, `rgba(${c},0)`); ctx.fillStyle = ng; ctx.fillRect(0, 0, w, h);
    }
    ctx.globalCompositeOperation = 'source-over';
    const g = ctx.createRadialGradient(ptr.x, ptr.y, 0, ptr.x, ptr.y, 420);
    if (ptr.a > 0.01) { g.addColorStop(0, `rgba(${ACC},${0.07 * ptr.a})`); g.addColorStop(1, `rgba(${ACC},0)`); ctx.fillStyle = g; ctx.fillRect(0, 0, w, h); }

    const n = P.length, px = new Float32Array(n), py = new Float32Array(n);
    for (let i = 0; i < n; i++) {
      const p = P[i];
      // procedural flow field (two layered sines) so motion never repeats visibly
      const ang = Math.sin(p.x * 0.0031 + t * 0.21) * 2.2 + Math.cos(p.y * 0.0027 - t * 0.17) * 2.2 + p.ph;
      p.x += Math.cos(ang) * p.s * (8 + 14 * p.z) * dt;
      p.y += Math.sin(ang) * p.s * (8 + 14 * p.z) * dt;
      if (p.x < -20) p.x = w + 20; else if (p.x > w + 20) p.x = -20;
      if (p.y < -20) p.y = h + 20; else if (p.y > h + 20) p.y = -20;
      // pointer: gentle swirl + repel, springs back
      const dx = p.x - ptr.x, dy = p.y - ptr.y, d2 = dx * dx + dy * dy;
      let fx = 0, fy = 0;
      if (ptr.a > 0.01 && d2 < PR * PR) {
        const d = Math.sqrt(d2) || 1, k = (1 - d / PR) ** 2 * ptr.a;
        fx = (dx / d) * k * (46 + 90 * speed) + (-dy / d) * k * 22; fy = (dy / d) * k * (46 + 90 * speed) + (dx / d) * k * 22;
      }
      p.ox += (fx - p.ox) * (1 - Math.exp(-dt * 5)); p.oy += (fy - p.oy) * (1 - Math.exp(-dt * 5));
      px[i] = p.x + p.ox + (ptr.a * (ptr.x - w / 2)) * -0.012 * p.z;
      py[i] = ((p.y + p.oy - sy * p.z) % (h + 40) + h + 40) % (h + 40) - 20;
    }
    // constellation threads
    ctx.lineWidth = 1;
    for (let i = 0; i < n; i++) for (let j = i + 1; j < n; j++) {
      const dx = px[i] - px[j]; if (dx > LINK || dx < -LINK) continue;
      const dy = py[i] - py[j]; const d2 = dx * dx + dy * dy; if (d2 > LINK * LINK) continue;
      let a = (1 - Math.sqrt(d2) / LINK) * 0.22;
      const mx = (px[i] + px[j]) / 2 - ptr.x, my = (py[i] + py[j]) / 2 - ptr.y;
      const near = ptr.a * Math.max(0, 1 - Math.hypot(mx, my) / 260);
      a += near * 0.3;
      ctx.strokeStyle = `rgba(${near > 0.2 ? ACC : '170,170,170'},${a * 1.4})`;
      ctx.beginPath(); ctx.moveTo(px[i], py[i]); ctx.lineTo(px[j], py[j]); ctx.stroke();
    }
    // threads from cursor to nearest nodes
    if (ptr.a > 0.05) for (let i = 0; i < n; i++) {
      const d = Math.hypot(px[i] - ptr.x, py[i] - ptr.y); if (d > 170) continue;
      ctx.strokeStyle = `rgba(${ACC},${(1 - d / 170) * 0.5 * ptr.a})`; ctx.beginPath(); ctx.moveTo(ptr.x, ptr.y); ctx.lineTo(px[i], py[i]); ctx.stroke();
    }
    for (let i = 0; i < n; i++) {
      const p = P[i], tw = 0.55 + 0.45 * Math.sin(t * 1.4 + p.ph * 3);
      const d = Math.hypot(px[i] - ptr.x, py[i] - ptr.y), lit = ptr.a * Math.max(0, 1 - d / 200);
      ctx.fillStyle = p.hot ? `rgba(${ORG},${0.5 + 0.4 * tw})` : lit > 0.05 ? `rgba(${ACC},${0.5 + lit * 0.5})` : `rgba(220,220,220,${(0.25 + 0.5 * p.z) * tw})`;
      ctx.beginPath(); ctx.arc(px[i], py[i], p.r * (1 + lit * 0.9), 0, 6.283); ctx.fill();
    }
    if (!reduce || t < 0.2) requestAnimationFrame(frame);
  }
  resize();
  requestAnimationFrame(frame);
})();

/* CYG showcase - code viewer, interactive experiment cards, hero arena. */
(() => {
  'use strict';
  const $ = (id) => document.getElementById(id);

  /* ───────────── copy buttons ───────────── */
  const QS = 'cargo install --path crates/cyg\ncyg new my-game\ncd my-game && cyg dev\n# second terminal:\ncd my-game/client && npm install && npm run dev';
  async function copy(text, btn, done) {
    try { await navigator.clipboard.writeText(text); }
    catch {
      const t = document.createElement('textarea'); t.value = text; document.body.appendChild(t);
      t.select(); try { document.execCommand('copy'); } catch {} t.remove();
    }
    const old = btn.textContent; btn.textContent = done; setTimeout(() => (btn.textContent = old), 1400);
  }
  $('copy').onclick = (e) => copy(QS, e.currentTarget, 'Copied ✓');
  $('copy2').onclick = (e) => copy('cargo install --path crates/cyg', e.currentTarget, 'Copied ✓');

  /* ───────────── scroll reveal + bars ───────────── */
  const io = new IntersectionObserver((es) => es.forEach((e) => {
    if (e.isIntersecting) { e.target.classList.add('in'); io.unobserve(e.target); }
  }), { threshold: 0.15 });
  document.querySelectorAll('.reveal').forEach((el) => io.observe(el));
  /* ───────────── code viewer ───────────── */
  const RUST = `use cyg_shared_engine::{PredictInput, PredictState};
use engine_sdk::{self as cyg, AutoSync, Client, CygInput, JoinOptions, MapTracker, StateSync};

#[derive(Default, Clone, PartialEq, StateSync, PredictState)]
pub struct PlayerSt { pub x: f32, pub z: f32 }

#[derive(Clone, Copy, PartialEq, PredictInput, CygInput)]
pub enum Cmd {
    Move { dx: i8, dz: i8 },
    Dash { dx: i8, dz: i8 },
}

#[derive(Default, AutoSync)]
pub struct MainRoom { #[sync] players: MapTracker<PlayerSt> }

#[cyg::room(max_clients = 16)]
impl MainRoom {
    // The one step: the server runs it for every input, the browser runs it ahead.
    #[predict]
    fn step(p: &mut PlayerSt, cmd: &Cmd) {
        let (dx, dz, k) = match *cmd {
            Cmd::Move { dx, dz } => (dx, dz, 1.0),
            Cmd::Dash { dx, dz } => (dx, dz, 3.0),
        };
        p.x += f32::from(dx) / 100.0 * k * 0.2;
        p.z += f32::from(dz) / 100.0 * k * 0.2;
    }

    #[on_join]
    fn joined(&mut self, c: Client, _o: JoinOptions) {
        self.players.insert(c.id(), PlayerSt::default());
    }

    #[on_step]
    fn input(&mut self, c: Client, _n: u32, cmd: &Cmd) {
        if let Some(p) = self.players.get_mut(c.id()) { Self::step(p, cmd); }
    }
}`;
  const TS = `import { connectMainRoom, eidOf, rawRoom } from "./cyg.gen";

const room = await connectMainRoom(location.origin);
const raw = rawRoom(room);
const me = eidOf("players", Number(room.sessionId));
await room.ready(8000, () => raw.state.entity(me) !== undefined);

// The same step, compiled to WASM: instant here, reconciled on ack.
const wasm = new Uint8Array(await (await fetch("/game.predict.wasm")).arrayBuffer());
const prediction = await raw.predictWasm(me, wasm);

room.onAdd("players", (p, id) => sprites.spawn(id, p));
room.onRemove("players", (_, id) => sprites.kill(id));

// one typed input frame per server tick: stepped here at once, and sent
setInterval(() => prediction.command(room.input.Move(stick.x, stick.y), undefined), 1000 / 30);

// without prediction: room.move(dx, dy) sends one Move frame (= room.sendInput(room.input.Move(dx, dy)))
// and any other command is built, then sent
addEventListener("pointerdown", () => room.sendInput(room.input.Dash(stick.x, stick.y)));`;
  /* walkthrough steps: tab + 1-based inclusive line ranges to spotlight */
  const STEPS = [
    { lang: 'rs', r: [[4, 5], [13, 14]] },
    { lang: 'rs', r: [[7, 11], [18, 27]] },
    { lang: 'ts', r: [[8, 10]] },
  ];
  const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  function highlight(src, lang) {
    const kw = lang === 'rs'
      ? 'use|pub|struct|enum|impl|fn|let|mut|if|match|in|for|self|const|mod'
      : 'import|from|const|let|await|for|of|new|return|async|function|switch|case|break';
    const re = new RegExp([
      '(\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/)',
      '("(?:[^"\\\\]|\\\\.)*"|`(?:[^`\\\\]|\\\\.)*`)',
      '(#\\[[^\\]]*\\])',
      '\\b(' + kw + ')\\b',
      '\\b([A-Z][A-Za-z0-9_]*|f32|u32|u64|i32)\\b',
      '\\b(\\d+(?:\\.\\d+)?)\\b',
      '\\b([a-z_][A-Za-z0-9_]*)(?=\\()',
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
  const view = $('codeView').firstElementChild; let curSrc = RUST, curLang = 'rs', curStep = 0;
  const cards = [...document.querySelectorAll('#csCards .cs-card')];
  function show(lang, step) {
    const src = lang === 'rs' ? RUST : TS;
    const rows = highlight(src, lang);
    const ranges = (step >= 0 && STEPS[step].lang === lang) ? STEPS[step].r : null;
    view.classList.toggle('spot', !!ranges);
    view.innerHTML = rows.map((h, i) => {
      const n = i + 1, on = ranges && ranges.some(([a, b]) => n >= a && n <= b);
      return `<span class="ln${on ? ' hl' : ''}">${h || ' '}</span>`;
    }).join('');
    $('lines').textContent = `${rows.length} lines`;
    $('tabRs').setAttribute('aria-selected', lang === 'rs');
    $('tabTs').setAttribute('aria-selected', lang === 'ts');
    curSrc = src; curLang = lang;
    const first = view.querySelector('.ln.hl');
    if (first) view.scrollTop = Math.max(0, first.offsetTop - 40);
  }
  function pick(step) {
    curStep = step;
    cards.forEach((c, i) => c.setAttribute('aria-pressed', i === step));
    show(STEPS[step].lang, step);
  }
  cards.forEach((c, i) => {
    c.onclick = () => pick(i);
    c.onmouseenter = () => { if (curStep !== i) pick(i); };
    c.onfocus = () => { if (curStep !== i) pick(i); };
  });
  $('tabRs').onclick = () => show('rs', curStep);
  $('tabTs').onclick = () => show('ts', curStep);
  pick(0);
  $('codeCopy').onclick = async (e) => {
    const b = e.currentTarget;
    try { await navigator.clipboard.writeText(curSrc); } catch { const t = document.createElement('textarea'); t.value = curSrc; document.body.appendChild(t); t.select(); try { document.execCommand('copy'); } catch {} t.remove(); }
    b.classList.add('done'); b.querySelector('span').textContent = 'Copied!'; clearTimeout(b._t); b._t = setTimeout(() => { b.classList.remove('done'); b.querySelector('span').textContent = 'Copy'; }, 1600);
  };



  /* shared helpers (used by the experiment cards below) */
  const TAU = Math.PI * 2;
  const rand = (a, b) => a + Math.random() * (b - a);
  const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
  const lerp = (a, b, t) => a + (b - a) * t;

  /* ═════════════ interactive comparison cards ═════════════ */
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const seen = new Map(); // element → visible?
  const vis = new IntersectionObserver((es) => es.forEach((e) => seen.set(e.target, e.isIntersecting)), { rootMargin: '80px' });
  const watch = (el) => { seen.set(el, false); vis.observe(el); return () => seen.get(el) && !document.hidden; };
  function tween(from, to, ms, fn) {
    if (reduced) return fn(to);
    const t0 = performance.now();
    (function s(n) { const k = Math.min((n - t0) / ms, 1), e = 1 - Math.pow(1 - k, 3); fn(from + (to - from) * e); if (k < 1) requestAnimationFrame(s); })(t0);
  }
  function segGroup(root, onPick) {
    root.querySelectorAll('button').forEach((b) => (b.onclick = () => { root.querySelectorAll('button').forEach((x) => x.setAttribute('aria-pressed', x === b)); onPick(b); }));
  }
  function fitCanvas(cv) {
    const dpr = Math.min(window.devicePixelRatio || 1, 2), r = cv.getBoundingClientRect(), w = Math.round(r.width * dpr), h = Math.round(r.height * dpr);
    if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; }
    return { ctx: cv.getContext('2d'), w: r.width, h: r.height, dpr };
  }

  /* ── 01 payload shrinker ── */
  (() => {
    const rows = [...document.querySelectorAll('#plRows .pl-row')], range = $('plRange');
    const size = { json: (n) => 142 * n, schema: (n) => 48 * n, cyg: (n) => 4 + 7 * n };
    let base = 'json', n = 1;
    const shown = { json: 142, schema: 48, cyg: 11 }, saveShown = { v: 92 };
    function cells(replay) {
      const unit = Math.max(1, Math.ceil(size.json(n) / 142));
      $('plUnit').textContent = unit === 1 ? '1 byte' : `${unit} bytes`;
      rows.forEach((r) => {
        const k = r.dataset.k, cnt = Math.max(1, Math.ceil(size[k](n) / unit)), host = r.querySelector('.pl-cells'), have = host.children.length;
        if (replay) host.textContent = '';
        const cur = host.children.length;
        if (cnt > cur) { const f = document.createDocumentFragment(); for (let i = cur; i < cnt; i++) { const c = document.createElement('i'); if (!reduced) c.style.animationDelay = `${Math.min(i, 150) * 4}ms`; f.appendChild(c); } host.appendChild(f); }
        else while (host.children.length > cnt) host.lastChild.remove();
        tween(shown[k], size[k](n), 450, (v) => { r.querySelector('.pl-v span').textContent = Math.round(v).toLocaleString(); }); shown[k] = size[k](n);
      });
      const sv = Math.round((1 - size.cyg(n) / size[base](n)) * 100);
      tween(saveShown.v, sv, 450, (v) => ($('plSave').textContent = `${Math.round(v)}%`)); saveShown.v = sv;
      $('plVs').textContent = base === 'json' ? 'than JSON' : 'than Colyseus Schema';
    }
    range.oninput = () => { n = +range.value; $('plN').textContent = n; cells(false); };
    segGroup($('plBase'), (b) => { base = b.dataset.b; cells(false); rows.forEach((r) => r.classList.toggle('ref', r.dataset.k === base)); });
    rows.forEach((r) => (r.onclick = () => { if (r.dataset.k !== 'cyg') { base = r.dataset.k; $('plBase').querySelectorAll('button').forEach((x) => x.setAttribute('aria-pressed', x.dataset.b === base)); rows.forEach((q) => q.classList.toggle('ref', q.dataset.k === base)); cells(false); } }));
    rows[0].classList.add('ref');
    const o = new IntersectionObserver((es, ob) => { if (es[0].isIntersecting) { cells(true); ob.disconnect(); } }, { threshold: 0.3 }); o.observe($('cPayload'));
    cells(true);
  })();

  /* ── 02 frame-time waveform ── */
  (() => {
    const cv = $('wvCv'), onv = watch(cv), N = 200, BUDGET = 16.6, YMAX = 40;
    const bad = new Array(N).fill(BUDGET), flags = []; // flags: {x (sample index), ms}
    let load = 1, acc = 0, last = performance.now(), gc = 0, drop = 0, tail = 0, hist = [];
    $('wvLoad').querySelectorAll('button').forEach((b) => (b.onclick = () => { load = +b.dataset.l; $('wvLoad').querySelectorAll('button').forEach((x) => x.setAttribute('aria-pressed', x === b)); }));
    function push() {
      let v = BUDGET + (Math.random() - 0.5) * 4.5 * (1 + (load - 1) * 0.25);
      if (tail > 0) { v = BUDGET + 14 * (tail === 2 ? 0.55 : 1) + Math.random() * 1.2; tail--; if (tail === 0) { /* recovery sample */ } }
      else if (Math.random() < 0.007 * load) { tail = 2; v = BUDGET + 13.8; gc++; drop++; flags.push({ i: N - 1, ms: 14 }); }
      bad.push(v); bad.shift(); for (const f of flags) f.i--; while (flags.length && flags[0].i < 0) flags.shift();
      hist.push(v); if (hist.length > 400) hist.shift();
    }
    function draw() {
      const { ctx, w, h, dpr } = fitCanvas(cv); ctx.setTransform(dpr, 0, 0, dpr, 0, 0); ctx.clearRect(0, 0, w, h);
      const padL = 34, padB = 16, pw = w - padL - 6, ph = h - padB - 8, Y = (ms) => 6 + ph - (ms / YMAX) * ph;
      ctx.font = '10px "JetBrains Mono", monospace'; ctx.textBaseline = 'middle';
      ctx.strokeStyle = 'rgba(255,255,255,0.05)'; ctx.fillStyle = '#6b6b78'; ctx.lineWidth = 1;
      for (const m of [0, 10, 20, 30, 40]) { ctx.beginPath(); ctx.moveTo(padL, Y(m) + 0.5); ctx.lineTo(w - 6, Y(m) + 0.5); ctx.stroke(); ctx.textAlign = 'right'; ctx.fillText(m, padL - 6, Y(m)); }
      ctx.setLineDash([4, 4]); ctx.strokeStyle = 'rgba(255,255,255,0.35)'; ctx.beginPath(); ctx.moveTo(padL, Y(BUDGET)); ctx.lineTo(w - 6, Y(BUDGET)); ctx.stroke(); ctx.setLineDash([]);
      ctx.fillStyle = 'rgba(255,255,255,0.8)'; ctx.textAlign = 'left'; ctx.fillText('16.6ms · 60 FPS budget', padL + 6, Y(BUDGET) - 9);
      const X = (i) => padL + (i / (N - 1)) * pw;
      // V8 - jagged
      ctx.save(); ctx.shadowColor = '#ff6b3d'; ctx.shadowBlur = 8; ctx.strokeStyle = '#ff6b3d'; ctx.lineWidth = 1.8; ctx.lineJoin = 'round'; ctx.beginPath();
      for (let i = 0; i < N; i++) { const x = X(i), y = Y(bad[i]); i ? ctx.lineTo(x, y) : ctx.moveTo(x, y); } ctx.stroke(); ctx.restore();
      // CYG - flat
      ctx.save(); ctx.shadowColor = '#c8ff3d'; ctx.shadowBlur = 10; ctx.strokeStyle = '#c8ff3d'; ctx.lineWidth = 2.2; ctx.beginPath(); ctx.moveTo(padL, Y(BUDGET)); ctx.lineTo(w - 6, Y(BUDGET)); ctx.stroke(); ctx.restore();
      // GC flags
      let edge = -1e9;
      for (const f of flags) {
        const x = X(f.i), y = Y(bad[Math.max(0, Math.min(N - 1, f.i + 1))]) - 4; if (x < padL + 4) continue;
        ctx.strokeStyle = 'rgba(255,107,61,0.55)'; ctx.beginPath(); ctx.moveTo(x, y); ctx.lineTo(x, 8); ctx.stroke();
        const label = `GC Pause: ${f.ms}ms`, tw = ctx.measureText(label).width + 12, lx = Math.min(Math.max(x - tw / 2, padL), w - tw - 6);
        if (lx < edge + 4) { ctx.strokeStyle = 'rgba(255,107,61,0.55)'; continue; } edge = lx + tw;
        ctx.fillStyle = '#ff6b3d'; ctx.beginPath(); ctx.roundRect(lx, 4, tw, 16, 4); ctx.fill();
        ctx.fillStyle = '#18080b'; ctx.textAlign = 'center'; ctx.fillText(label, lx + tw / 2, 12.5);
      }
    }
    function loop(now) {
      requestAnimationFrame(loop); if (!onv()) { last = now; return; }
      acc += Math.min(now - last, 100); last = now; while (acc >= 50) { push(); acc -= 50; } draw();
      const s = [...hist].sort((a, b) => a - b), p99 = s.length ? s[Math.floor(s.length * 0.99)] : BUDGET;
      $('wvBad').textContent = `p99 ${p99.toFixed(1)} ms`; $('wvGc').textContent = gc; $('wvDrop').textContent = drop;
    }
    requestAnimationFrame(loop);
  })();

  /* ── 03 live room inspector ── */
  (() => {
    const seg = $('arSeg'), host = $('riPeers'); let hz = 30, tickN = 0;
    const peers = [['host-eu', 'WebRTC', 18], ['p-ravi', 'WebRTC', 42], ['p-mika', 'WebRTC', 67], ['p-lena', 'WebSocket', 96]].map(([n, tr, base]) => ({ n, tr, base, ping: base, hist: Array(18).fill(base) }));
    host.innerHTML = peers.map((p, i) => `<div class="ri-row" data-i="${i}"><span class="ri-n">${p.n}</span><span class="ri-t ${p.tr === 'WebRTC' ? 'rtc' : 'ws'}">${p.tr}</span><span class="ri-spark"></span><b class="ri-ms">0 ms</b></div>`).join('');
    const rows = [...host.children];
    rows.forEach((r) => { const sp = r.querySelector('.ri-spark'); for (let i = 0; i < 18; i++) sp.appendChild(document.createElement('i')); });
    function paint() {
      peers.forEach((p, i) => {
        p.ping = Math.max(4, p.base + Math.sin(performance.now() / 900 + i * 2) * p.base * 0.12 + rand(-3, 3));
        p.hist.push(p.ping); p.hist.shift();
        const bars = rows[i].querySelectorAll('.ri-spark i');
        p.hist.forEach((v, k) => { bars[k].style.height = Math.round(clamp(v / 120, 0.08, 1) * 100) + '%'; });
        rows[i].querySelector('.ri-ms').textContent = Math.round(p.ping) + ' ms';
      });
      const snap = 11 * peers.length + 6;
      $('riSnap').textContent = snap; $('riBw').textContent = (snap * hz * peers.length / 1000).toFixed(2);
    }
    function set(v) { hz = v; seg.querySelectorAll('button').forEach((b) => b.setAttribute('aria-pressed', +b.dataset.hz === v)); }
    segGroup(seg, (b) => set(+b.dataset.hz));
    let last = performance.now(), acc = 0;
    (function loop(now) { acc += (now - last) / 1000 * hz; last = now; tickN += Math.floor(acc); acc -= Math.floor(acc); $('riTick').textContent = tickN.toLocaleString(); requestAnimationFrame(loop); })(last);
    paint(); setInterval(paint, 200);
  })();

  /* ── 04 sub-tick alpha ── */
  (() => {
    const cv = $('alCv'), onv = watch(cv), MON = 144, rate = $('alRate'); let hz = 30;
    const pos = (t) => 0.5 + 0.5 * Math.sin(t * 1.15) * 0.9 + 0.08 * Math.sin(t * 3.1);  // server-side authoritative motion
    const trailRaw = [], trailLerp = []; let start = performance.now(), lastFrame = start;
    rate.oninput = () => { hz = +rate.value; $('alRateO').textContent = `${hz} Hz`; $('alRaw').textContent = `${hz} pos/s`; trailRaw.length = trailLerp.length = 0; };
    function draw(now) {
      requestAnimationFrame(draw); if (!onv()) { lastFrame = now; return; }
      const { ctx, w, h, dpr } = fitCanvas(cv); ctx.setTransform(dpr, 0, 0, dpr, 0, 0); ctx.clearRect(0, 0, w, h);
      const t = (now - start) / 1000, td = 1 / hz, k = Math.floor(t / td), alpha = (t - k * td) / td;
      const p0 = pos((k - 1) * td), p1 = pos(k * td), raw = p1, smooth = p0 + (p1 - p0) * alpha; // snapshots k-1 → k, alpha = sub-tick progress
      const L = 112, R = w - 16, X = (p) => L + p * (R - L), laneH = (h - 12) / 2, yA = 6 + laneH * 0.5, yB = 6 + laneH * 1.5 + 6;
      ctx.font = '10px "JetBrains Mono", monospace'; ctx.textBaseline = 'middle';
      const lane = (y, col, name, trail, p, steps) => {
        ctx.strokeStyle = 'rgba(255,255,255,0.07)'; ctx.beginPath(); ctx.moveTo(L, y + 0.5); ctx.lineTo(R, y + 0.5); ctx.stroke();
        ctx.fillStyle = '#6b6b78'; ctx.textAlign = 'left'; ctx.fillText(name, 4, y - 7); ctx.fillText(steps, 4, y + 7);
        trail.push({ p, t: now }); while (trail.length && now - trail[0].t > 700) trail.shift();
        for (const s of trail) { const a = 1 - (now - s.t) / 700; ctx.fillStyle = col; ctx.globalAlpha = a * 0.55; ctx.fillRect(X(s.p) - 1, y - 7, 2, 14); }
        ctx.globalAlpha = 1; ctx.save(); ctx.shadowColor = col; ctx.shadowBlur = 14; ctx.fillStyle = col; ctx.beginPath(); ctx.arc(X(p), y, 7, 0, TAU); ctx.fill(); ctx.restore();
        ctx.fillStyle = '#09090b'; ctx.beginPath(); ctx.arc(X(p), y, 2.5, 0, TAU); ctx.fill();
      };
      // server tick markers on the raw lane
      ctx.fillStyle = 'rgba(255,107,61,0.9)'; ctx.globalAlpha = 0.9; ctx.beginPath(); ctx.arc(X(raw), yA, 11, 0, TAU); ctx.strokeStyle = 'rgba(255,107,61,0.3)'; ctx.stroke(); ctx.globalAlpha = 1;
      lane(yA, '#ff6b3d', 'no alpha', trailRaw, raw, `${hz} Hz steps`);
      lane(yB, '#c8ff3d', 'CYG alpha', trailLerp, smooth, `${MON} Hz smooth`);
      $('alBar').style.transform = `scaleX(${alpha.toFixed(3)})`; $('alVal').textContent = alpha.toFixed(2);
    }
    requestAnimationFrame(draw);
  })();
})();

/* ═════════════ HERO ARENA ═════════════
   One full-bleed canvas. Your ship is driven by local prediction (instant). A hollow
   "server" ghost shows where the authoritative room last confirmed you, one round trip
   behind. Flip prediction off and your own ship snaps to that delayed truth, so you feel
   what raw netcode feels like. Idle for a moment and an autopilot plays for you. */
(() => {
  'use strict';
  const hero = document.getElementById('demo'), cv = document.getElementById('arena');
  const ctx = cv && cv.getContext('2d');
  if (!ctx) return;
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const VOLT = '200,255,61', EMBER = '255,107,61', STEEL = '127,168,216';
  const TAU = Math.PI * 2, rand = (a, b) => a + Math.random() * (b - a), clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
  const $ = (id) => document.getElementById(id);
  const A = { w: 0, h: 0, dpr: 1, t: 0, pred: true, lag: 120, visible: true, idle: 0, kills: 0, shots: 0, confirmed: 0, bytes: 11, last: performance.now() };
  const ship = { x: 0, y: 0, vx: 0, vy: 0, a: -0.6, trail: [] };
  const hist = [];                       // ship position ring: where the server will see you
  const tgt = { x: 0, y: 0, on: false, down: false, key: new Set(), touch: false };
  const drones = [], bolts = [], parts = [], rings = [], later = [];
  let nextFire = 0, auto = { t: 0, x: 0, y: 0 };

  function resize() {
    const r = hero.getBoundingClientRect();
    A.dpr = Math.min(devicePixelRatio || 1, 2); A.w = r.width; A.h = r.height;
    cv.width = Math.round(A.w * A.dpr); cv.height = Math.round(A.h * A.dpr);
    ctx.setTransform(A.dpr, 0, 0, A.dpr, 0, 0);
    // play zone: the whole hero on desktop; on phones only the gap between the copy and the dock
    const hr = hero.getBoundingClientRect(), c = hero.querySelector('.hero-copy').getBoundingClientRect(), d = hero.querySelector('.dock-zone').getBoundingClientRect();
    A.small = A.w < 700;
    A.y0 = A.small ? c.bottom - hr.top + 10 : 80; A.y1 = A.small ? d.top - hr.top - 10 : A.h - 120;
    if (!ship.x) { ship.x = A.w * (A.small ? .5 : .66); ship.y = (A.y0 + A.y1) / 2; tgt.x = ship.x; tgt.y = ship.y; }
  }
  new ResizeObserver(resize).observe(hero); resize();

  /* drones: server-owned, wander on smooth orbits so a rewind is deterministic */
  function spawnDrone() {
    const side = Math.random() < .5;
    drones.push({ x: side ? -30 : A.w + 30, y: rand(A.y0, A.y1), a: side ? rand(-.4, .4) : Math.PI + rand(-.4, .4), s: rand(46, 90), w: rand(.5, 1.4), ph: rand(0, TAU), hp: 1, pend: 0, r: rand(13, 19), born: A.t });
  }
  function burst(x, y, n, rgb, sp = 220) {
    for (let i = 0; i < n; i++) { const a = rand(0, TAU), s = rand(.2, 1) * sp; parts.push({ x, y, vx: Math.cos(a) * s, vy: Math.sin(a) * s, l: 0, m: rand(.4, .9), rgb, r: rand(1, 2.6) }); }
  }
  const ring = (x, y, rgb, r1 = 54, m = .55) => rings.push({ x, y, rgb, r1, l: 0, m });
  const at = (ms, fn) => later.push({ t: A.t + ms / 1000, fn });

  function histAt(tSec) {                 // position of the ship tSec ago
    const want = A.t - tSec;
    for (let i = hist.length - 1; i >= 0; i--) if (hist[i].t <= want) return hist[i];
    return hist[0] || ship;
  }
  const shown = () => (A.pred ? ship : histAt(A.lag / 1000));   // what *you* see as your ship

  function fire(tx, ty) {
    const o = shown(), ang = Math.atan2(ty - o.y, tx - o.x), dx = Math.cos(ang), dy = Math.sin(ang);
    A.shots++;
    const d = A.pred ? 0 : A.lag;         // without prediction even the muzzle flash waits for the server
    at(d, () => { bolts.push({ x: o.x, y: o.y, dx, dy, l: 0, len: Math.max(A.w, A.h) * 1.1 }); burst(o.x + dx * 18, o.y + dy * 18, 6, VOLT, 120); });
    // authoritative hit test against drones at fire time (the "rewind")
    let best = null;
    for (const e of drones) {
      if (e.hp <= 0) continue;
      const cx = e.x - o.x, cy = e.y - o.y, p = cx * dx + cy * dy; if (p < 0) continue;
      const perp = Math.abs(cx * dy - cy * dx); if (perp < e.r + 6 && (!best || p < best.p)) best = { e, p };
    }
    if (best) {
      const e = best.e; e.hp = 0; e.pend = 1;
      const hx = o.x + dx * best.p, hy = o.y + dy * best.p;
      at(d, () => { burst(hx, hy, 10, EMBER, 180); });                  // predicted impact
      at(A.lag, () => { burst(e.x, e.y, 34, EMBER, 340); ring(e.x, e.y, STEEL, 64, .7); ring(e.x, e.y, EMBER, 36, .45); e.dead = true; A.kills++; A.confirmed++; });
    }
  }

  /* input */
  const rectOf = () => cv.getBoundingClientRect();
  const local = (e) => { const r = rectOf(); return { x: e.clientX - r.left, y: e.clientY - r.top }; };
  const interactive = (t) => t.closest && t.closest('a,button,.dock,.quick,input,pre');
  hero.addEventListener('pointermove', (e) => {
    if (e.pointerType === 'touch') return;
    const p = local(e); tgt.x = p.x; tgt.y = p.y; tgt.on = true; A.idle = 0;
  });
  hero.addEventListener('pointerleave', () => { tgt.on = false; tgt.down = false; });
  hero.addEventListener('pointerdown', (e) => {
    if (interactive(e.target)) return;
    const p = local(e); A.idle = 0;
    if (e.pointerType === 'touch') { tgt.x = p.x; tgt.y = p.y; tgt.touch = true; fire(p.x, p.y); return; }
    tgt.x = p.x; tgt.y = p.y; tgt.on = true; tgt.down = true; nextFire = 0;
  });
  addEventListener('pointerup', () => { tgt.down = false; });
  const typing = (t) => t && /INPUT|TEXTAREA|SELECT/.test(t.tagName);
  addEventListener('keydown', (e) => {
    if (typing(e.target) || e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key.toLowerCase();
    if ('wasd'.includes(k) && k.length === 1 || k.startsWith('arrow')) { if (hero.matches(':hover')) { tgt.key.add(k); A.idle = 0; if (k.startsWith('arrow')) e.preventDefault(); } }
    else if (k === ' ' && hero.matches(':hover') && e.target.tagName !== 'BUTTON') { tgt.down = true; A.idle = 0; e.preventDefault(); }
  });
  addEventListener('keyup', (e) => { const k = e.key.toLowerCase(); tgt.key.delete(k); if (k === ' ') tgt.down = false; });
  addEventListener('blur', () => { tgt.key.clear(); tgt.down = false; });

  /* dock */
  function pills(id, key, fn) {
    const root = $(id); if (!root) return;
    root.querySelectorAll('button').forEach((b) => b.addEventListener('click', () => {
      root.querySelectorAll('button').forEach((x) => x.setAttribute('aria-pressed', x === b)); fn(b.dataset[key]); A.idle = 0;
    }));
  }
  pills('dkPred', 'p', (v) => { A.pred = v === '1'; hero.dataset.pred = v; });
  pills('dkLag', 'ms', (v) => { A.lag = +v; });
  const hud = { rtt: $('hRtt'), kills: $('hKills'), acc: $('hAcc'), wire: $('wire'), gap: $('hGap') };
  const hex = (n) => n.toString(16).toUpperCase().padStart(2, '0');
  let wireN = 0;
  setInterval(() => {
    if (!A.visible) return;
    hud.rtt.textContent = A.lag; hud.kills.textContent = A.kills;
    hud.acc.textContent = A.shots ? Math.round(A.confirmed / A.shots * 100) + '%' : '-';
    const s = shown(), g = histAt(A.lag / 1000); hud.gap.textContent = Math.round(Math.hypot(ship.x - g.x, ship.y - g.y));
    // a real-looking 11-byte move delta: op, entity, x(2), y(2), flags/seq
    const x = Math.round(ship.x * 8) & 0xffff, y = Math.round(ship.y * 8) & 0xffff;
    const bytes = [0x07, 0x01, x >> 8, x & 255, y >> 8, y & 255, (wireN >> 8) & 255, wireN & 255];
    wireN = (wireN + 1) & 0xffff;
    hud.wire.innerHTML = bytes.map((b, i) => `<b${i < 2 ? ' class="op"' : ''}>${hex(b)}</b>`).join('');
  }, 90);

  /* simulation */
  function autopilot(dt) {
    auto.t += dt;
    const cx = A.w * (A.small ? .5 : .64), cy = (A.y0 + A.y1) / 2, ry = (A.y1 - A.y0) / 2;
    tgt.x = cx + Math.cos(auto.t * .55) * A.w * (A.small ? .34 : .22); tgt.y = cy + Math.sin(auto.t * .83) * ry * .8;
    let near = null, nd = 1e9;
    for (const e of drones) { if (e.hp <= 0) continue; const d = Math.hypot(e.x - ship.x, e.y - ship.y); if (d < nd) { nd = d; near = e; } }
    if (near && nd < Math.max(A.w, A.h) * .6 && A.t > nextFire) { fire(near.x + Math.cos(near.ph) * 0, near.y); nextFire = A.t + rand(.5, .9); }
  }
  function step(dt) {
    A.t += dt; A.idle += dt;
    const manual = A.idle < 3.2;
    if (!manual) autopilot(dt); else auto.t = 0;
    // steering: keys nudge the target, pointer sets it
    if (tgt.key.size) {
      const k = tgt.key, ax = (k.has('d') || k.has('arrowright') ? 1 : 0) - (k.has('a') || k.has('arrowleft') ? 1 : 0), ay = (k.has('s') || k.has('arrowdown') ? 1 : 0) - (k.has('w') || k.has('arrowup') ? 1 : 0);
      ship.vx += ax * 1500 * dt; ship.vy += ay * 1500 * dt;
    } else {
      const dx = tgt.x - ship.x, dy = tgt.y - ship.y, d = Math.hypot(dx, dy);
      if (d > 4) { const f = Math.min(d * 9, 1500) / d; ship.vx += dx * f * dt * (manual ? 1 : .8); ship.vy += dy * f * dt * (manual ? 1 : .8); }
    }
    const damp = Math.exp(-dt * 3.4); ship.vx *= damp; ship.vy *= damp;
    const sp = Math.hypot(ship.vx, ship.vy), mx = 620; if (sp > mx) { ship.vx *= mx / sp; ship.vy *= mx / sp; }
    ship.x = clamp(ship.x + ship.vx * dt, 20, A.w - 20); ship.y = A.small ? clamp(ship.y + ship.vy * dt, A.y0, A.y1) : clamp(ship.y + ship.vy * dt, 20, A.h - 20);
    const aim = Math.atan2(tgt.y - ship.y, tgt.x - ship.x); let da = aim - ship.a; da = Math.atan2(Math.sin(da), Math.cos(da)); ship.a += da * Math.min(1, dt * 14);
    hist.push({ t: A.t, x: ship.x, y: ship.y, a: ship.a }); while (hist.length && hist[0].t < A.t - 1.2) hist.shift();
    ship.trail.push({ x: shown().x, y: shown().y, l: 0 });
    for (let i = ship.trail.length - 1; i >= 0; i--) { ship.trail[i].l += dt; if (ship.trail[i].l > .6) ship.trail.splice(i, 1); }
    if (manual && tgt.down && A.t > nextFire) { fire(tgt.x, tgt.y); nextFire = A.t + .16; }
    // drones
    if (drones.filter((e) => !e.dead).length < (A.w < 700 ? 5 : 9) && Math.random() < dt * 1.4) spawnDrone();
    for (let i = drones.length - 1; i >= 0; i--) {
      const e = drones[i]; if (e.dead || e.x < -80 || e.x > A.w + 80 && A.t - e.born > 4) { drones.splice(i, 1); continue; }
      e.a += Math.sin(A.t * e.w + e.ph) * dt * .9; e.x += Math.cos(e.a) * e.s * dt; e.y += Math.sin(e.a) * e.s * dt;
      if (e.y < A.y0 - 20 || e.y > A.y1 + 20) e.a = -e.a;
    }
    for (let i = bolts.length - 1; i >= 0; i--) { bolts[i].l += dt; if (bolts[i].l > .14) bolts.splice(i, 1); }
    for (let i = parts.length - 1; i >= 0; i--) { const p = parts[i]; p.l += dt; if (p.l > p.m) { parts.splice(i, 1); continue; } p.x += p.vx * dt; p.y += p.vy * dt; p.vx *= .94; p.vy *= .94; }
    for (let i = rings.length - 1; i >= 0; i--) { rings[i].l += dt; if (rings[i].l > rings[i].m) rings.splice(i, 1); }
    for (let i = later.length - 1; i >= 0; i--) if (later[i].t <= A.t) { later[i].fn(); later.splice(i, 1); }
  }

  /* drawing */
  function chevron(x, y, a, s) {
    ctx.save(); ctx.translate(x, y); ctx.rotate(a); ctx.beginPath();
    ctx.moveTo(s, 0); ctx.lineTo(-s * .8, s * .62); ctx.lineTo(-s * .38, 0); ctx.lineTo(-s * .8, -s * .62); ctx.closePath(); ctx.restore();
  }
  function draw() {
    ctx.clearRect(0, 0, A.w, A.h);
    ctx.globalCompositeOperation = 'lighter';
    // you-trail: a soft ribbon
    const tr = ship.trail;
    for (let i = 1; i < tr.length; i++) {
      const k = 1 - tr[i].l / .6; ctx.strokeStyle = `rgba(${VOLT},${k * .5})`; ctx.lineWidth = 1 + k * 6; ctx.lineCap = 'round';
      ctx.beginPath(); ctx.moveTo(tr[i - 1].x, tr[i - 1].y); ctx.lineTo(tr[i].x, tr[i].y); ctx.stroke();
    }
    ctx.globalCompositeOperation = 'source-over';
    // drones
    for (const e of drones) {
      const dying = e.hp <= 0, al = dying ? .35 : 1, r = e.r;
      ctx.save(); ctx.translate(e.x, e.y); ctx.rotate(e.a + A.t * .6 * 0);
      const g = ctx.createRadialGradient(0, 0, 0, 0, 0, r * 3); g.addColorStop(0, `rgba(${EMBER},${.28 * al})`); g.addColorStop(1, `rgba(${EMBER},0)`);
      ctx.fillStyle = g; ctx.fillRect(-r * 3, -r * 3, r * 6, r * 6);
      ctx.beginPath(); for (let i = 0; i < 6; i++) { const a = i / 6 * TAU; ctx.lineTo(Math.cos(a) * r, Math.sin(a) * r); } ctx.closePath();
      ctx.fillStyle = `rgba(20,10,8,${.85 * al})`; ctx.fill(); ctx.strokeStyle = `rgba(${EMBER},${al})`; ctx.lineWidth = 1.6; ctx.setLineDash(dying ? [3, 3] : []); ctx.stroke(); ctx.setLineDash([]);
      ctx.beginPath(); ctx.arc(0, 0, r * .28, 0, TAU); ctx.fillStyle = `rgba(${EMBER},${al})`; ctx.fill(); ctx.restore();
    }
    // bolts
    ctx.globalCompositeOperation = 'lighter';
    for (const b of bolts) {
      const k = 1 - b.l / .14, x2 = b.x + b.dx * b.len, y2 = b.y + b.dy * b.len, g = ctx.createLinearGradient(b.x, b.y, x2, y2);
      g.addColorStop(0, `rgba(${VOLT},${k})`); g.addColorStop(1, `rgba(${VOLT},0)`);
      ctx.strokeStyle = g; ctx.lineWidth = 2.5 * k + .5; ctx.beginPath(); ctx.moveTo(b.x, b.y); ctx.lineTo(x2, y2); ctx.stroke();
    }
    for (const p of parts) { const k = 1 - p.l / p.m; ctx.fillStyle = `rgba(${p.rgb},${k})`; ctx.beginPath(); ctx.arc(p.x, p.y, p.r * (.4 + k), 0, TAU); ctx.fill(); }
    for (const r of rings) { const k = r.l / r.m; ctx.strokeStyle = `rgba(${r.rgb},${1 - k})`; ctx.lineWidth = 1.5; ctx.beginPath(); ctx.arc(r.x, r.y, 6 + (r.r1 - 6) * (1 - Math.pow(1 - k, 3)), 0, TAU); ctx.stroke(); }
    ctx.globalCompositeOperation = 'source-over';
    // server ghost + tether (only meaningful when predicting)
    const gh = histAt(A.lag / 1000), me = shown();
    if (A.pred) {
      ctx.strokeStyle = `rgba(${STEEL},.28)`; ctx.setLineDash([2, 5]); ctx.lineWidth = 1; ctx.beginPath(); ctx.moveTo(ship.x, ship.y); ctx.lineTo(gh.x, gh.y); ctx.stroke(); ctx.setLineDash([]);
      chevron(gh.x, gh.y, gh.a, 15); ctx.strokeStyle = `rgba(${STEEL},.85)`; ctx.lineWidth = 1.4; ctx.stroke();
      ctx.beginPath(); ctx.arc(gh.x, gh.y, 27, 0, TAU); ctx.strokeStyle = `rgba(${STEEL},.18)`; ctx.stroke();
    } else {
      // raw mode: show where your input *wants* to be as a ghost reticle
      chevron(ship.x, ship.y, ship.a, 15); ctx.strokeStyle = `rgba(${EMBER},.5)`; ctx.setLineDash([3, 4]); ctx.lineWidth = 1.2; ctx.stroke(); ctx.setLineDash([]);
    }
    // your ship
    const ang = A.pred ? ship.a : gh.a, col = A.pred ? VOLT : EMBER;
    const gl = ctx.createRadialGradient(me.x, me.y, 0, me.x, me.y, 54); gl.addColorStop(0, `rgba(${col},.32)`); gl.addColorStop(1, `rgba(${col},0)`);
    ctx.fillStyle = gl; ctx.fillRect(me.x - 54, me.y - 54, 108, 108);
    chevron(me.x, me.y, ang, 17); ctx.fillStyle = `rgb(${col})`; ctx.shadowColor = `rgba(${col},.9)`; ctx.shadowBlur = 18; ctx.fill(); ctx.shadowBlur = 0;
    // crosshair
    if (tgt.on && A.idle < 3.2) {
      ctx.strokeStyle = 'rgba(255,255,255,.55)'; ctx.lineWidth = 1.2; ctx.beginPath(); ctx.arc(tgt.x, tgt.y, 9, 0, TAU);
      ctx.moveTo(tgt.x - 15, tgt.y); ctx.lineTo(tgt.x - 5, tgt.y); ctx.moveTo(tgt.x + 5, tgt.y); ctx.lineTo(tgt.x + 15, tgt.y); ctx.moveTo(tgt.x, tgt.y - 15); ctx.lineTo(tgt.x, tgt.y - 5); ctx.moveTo(tgt.x, tgt.y + 5); ctx.lineTo(tgt.x, tgt.y + 15); ctx.stroke();
    }
  }

  new IntersectionObserver((es) => { A.visible = es[0].isIntersecting; A.last = performance.now(); }).observe(hero);
  function frame(now) {
    requestAnimationFrame(frame);
    if (!A.visible || document.hidden) return;
    const dt = Math.min((now - A.last) / 1000, .05); A.last = now;
    if (reduce) { if (A.t > 0) return; for (let i = 0; i < 80; i++) step(1 / 30); draw(); return; }
    step(dt); draw();
  }
  for (let i = 0; i < 4; i++) spawnDrone(), drones[i].x = rand(A.w * .1, A.w * .9);
  requestAnimationFrame(frame);
  window.__arena = { A, ship, drones };
})();

