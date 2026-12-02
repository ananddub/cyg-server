/**
 * Display smoothing for a predicted entity: the critically-damped follower every cyg game wants
 * for its own player, written once.
 *
 * The prediction steps at the simulation rate (30 Hz) but the screen draws at 60+; drawing the raw
 * prediction stair-steps. `PoseSmoother` keeps the last two steps (`prev`, `cur`), extrapolates the
 * drawn target `cur + (cur - prev) * alpha` (`alpha` = how far into the next step the frame is) and
 * chases it with one critically-damped follower (`followMs`), all channels with the same
 * coefficients. There is no per-axis reversal guard: a stop or a turn overshoots the target by at
 * most a step and the follower rounds it off, so nothing crawls, stalls or steps at the sim rate.
 *
 *  - angles (`angles`) are followed through the short way across the seam (`wrapPi`);
 *  - the `floor` channel (usually `y`) never goes under the raw floor `min(prev, cur)`, so a
 *    landing never dips below the ground, a roof or a car right below;
 *  - a `frame` key change (mount / dismount: the `local` channels change frame of reference) or a
 *    teleport-sized step (`snapDistance` m) snaps the follower;
 *  - a server correction is owed to the screen as an offset on the `position` channels that eases
 *    away (`offsetMs`) instead of popping;
 *  - `smooth: false` draws the plain extrapolated target (what a lag-compensation rewind
 *    reconstructs, and what tests want).
 *
 * Plain JavaScript, no DOM: Node runs it as is.
 */

/** Follower smoothing time (ms): about the critically-damped time constant. */
export const FOLLOW_MS = 30;
/** How long (ms) the visible difference of a server correction takes to ease away. */
export const OFFSET_MS = 60;

/** Shortest signed arc, radians. */
export function wrapPi(a) {
  a = (a + Math.PI) % (2 * Math.PI);
  if (a < 0) a += 2 * Math.PI;
  return a - Math.PI;
}

export class PoseSmoother {
  /**
   * @param {object} o
   * @param {string[]} o.channels      every smoothed channel
   * @param {string[]} [o.angles]      the channels that are radians
   * @param {string[]} [o.position]    channels a correction is owed on, and the teleport distance is measured over
   * @param {string[]} [o.local]       channels that snap when a `frame` key changes
   * @param {string[]} [o.frame]       keys whose change means a new frame of reference (mode, vehicle)
   * @param {string | null} [o.floor]  the channel that never dips under the raw floor
   * @param {number} [o.followMs] @param {number} [o.offsetMs] @param {number} [o.snapDistance] @param {boolean} [o.smooth]
   */
  constructor(o) {
    this.channels = o.channels;
    this.channelSet = new Set(o.channels);
    this.angles = new Set(o.angles ?? []);
    this.position = o.position ?? o.channels.slice(0, 3);
    this.local = o.local ?? [];
    this.frameKeys = o.frame ?? [];
    this.floor = o.floor === undefined ? "y" : o.floor;
    this.followMs = o.followMs ?? FOLLOW_MS;
    this.offsetMs = o.offsetMs ?? OFFSET_MS;
    this.snapDistance = o.snapDistance ?? 4;
    this.smooth = o.smooth ?? true;
    this.prev = this.blank();
    this.cur = this.blank();
    /** What the display still owes the last correction, per position channel (m). */
    this.off = Object.fromEntries(this.position.map((k) => [k, 0]));
    this.alpha = 1;
    this.dtMs = 1000 / 60;
    this.frameNo = 0;
    this.fs = null;
    this.fv = Object.fromEntries(this.channels.map((k) => [k, 0]));
    this.fFrame = -1;
    this.fKeys = this.frameKeys.map(() => 0);
  }

  blank() {
    const p = {};
    for (const k of this.channels) p[k] = 0;
    for (const k of this.frameKeys) p[k] = 0;
    return p;
  }

  /** Read a pose off `state` (missing channels are 0). */
  sample(state) {
    const p = {};
    for (const k of this.channels) p[k] = state[k] ?? 0;
    for (const k of this.frameKeys) p[k] = state[k] ?? 0;
    return p;
  }

  /**
   * The prediction was rebuilt (`stepping` false: a server patch moved the whole body, so the
   * previous sample moves with it and the extrapolation keeps its velocity) or stepped
   * (`stepping` true: `prev` is set by `commit`). `state` is the new raw prediction.
   */
  rebuild(state, stepping) {
    const o = this.cur;
    this.cur = this.sample(state);
    if (stepping) return;
    for (const k of this.channels) {
      const d = this.cur[k] - o[k];
      this.prev[k] += this.angles.has(k) ? wrapPi(d) : d;
    }
  }

  /** A step happened from the pose `before` (a copy of `cur` taken ahead of it). */
  commit(before) { this.prev = before; }

  /** Owe the screen a correction of `delta` (one number per `position` channel): eased away, or snapped when teleport-sized. Returns its size. */
  owe(delta) {
    const mag = Math.hypot(...delta);
    if (mag === 0) return 0;
    if (mag < this.snapDistance) this.position.forEach((k, i) => { this.off[k] += delta[i]; });
    else this.clearOwed();
    return mag;
  }

  clearOwed() { for (const k of this.position) this.off[k] = 0; }

  /** A teleport: draw from here, don't glide. */
  snap() {
    this.clearOwed();
    this.prev = { ...this.cur };
    this.fs = null;
  }

  /** Fraction (0..1) of a simulation step elapsed since `cur` was reached; call once per drawn frame. */
  setAlpha(a) { this.frameNo++; this.alpha = a < 0 ? 0 : a > 1 ? 1 : a; }

  /** Ease the owed offset away (once per frame). */
  decay(dtMs) {
    const k = Math.exp(-dtMs / this.offsetMs);
    for (const c of this.position) this.off[c] *= k;
    this.dtMs = dtMs;
  }

  /** The drawn value of `field`; `raw` is what the game logic reads (returned for channels not smoothed). */
  display(field, raw) {
    if (!this.channelSet.has(field)) return raw;
    this.follow();
    const out = this.smooth ? this.fs[field] : this.target()[field];
    return (this.angles.has(field) ? wrapPi(out) : out) + (this.off[field] ?? 0);
  }

  /**
   * The whole drawn pose in one call: `out[k] = display(k, state[k])` for each of `fields` (default:
   * every channel). One follower advance and no per-field lookups, so a render loop reading a dozen
   * channels does not pay for each. `out` is reused when given, so nothing is allocated.
   */
  pose(state, out = {}, fields = this.channels) {
    this.follow();
    const smooth = this.smooth, fs = this.fs, off = this.off;
    const t = smooth ? null : this.target();
    for (let i = 0; i < fields.length; i++) {
      const k = fields[i];
      if (!this.channelSet.has(k)) { out[k] = state[k]; continue; }
      const v = smooth ? fs[k] : t[k];
      out[k] = (this.angles.has(k) ? wrapPi(v) : v) + (off[k] ?? 0);
    }
    return out;
  }

  target() {
    const a = this.alpha, p = this.prev, c = this.cur, t = {};
    for (const k of this.channels) {
      const d = this.angles.has(k) ? wrapPi(c[k] - p[k]) : c[k] - p[k];
      t[k] = c[k] + d * a;
    }
    return t;
  }

  /** Advance the follower to this frame (once per `frameNo`). */
  follow() {
    if (this.fFrame === this.frameNo && this.fs) return;
    const p = this.prev, c = this.cur;
    const t = this.target();
    const dist = (a, b) => Math.hypot(...this.position.map((k) => a[k] - b[k]));
    const jump = dist(c, p) >= this.snapDistance;
    const gap = this.fs ? dist(this.fs, t) : 0;
    const frame = this.frameKeys.some((k, i) => c[k] !== this.fKeys[i]);
    this.fKeys = this.frameKeys.map((k) => c[k]);
    const dt = Math.min(250, Math.max(0, this.dtMs)) / 1000;
    if (!this.fs || jump || gap >= this.snapDistance) {
      this.fs = { ...t };
      for (const k of this.channels) this.fv[k] = 0;
    } else {
      const s = this.fs, v = this.fv;
      const om = 2000 / this.followMs, x = om * dt;
      const e = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x);
      for (const k of this.channels) {
        if (frame && this.local.includes(k)) { s[k] = t[k]; v[k] = 0; continue; }
        if (this.angles.has(k)) s[k] = t[k] + wrapPi(s[k] - t[k]);
        const ch = s[k] - t[k], tmp = (v[k] + om * ch) * dt;
        v[k] = (v[k] - om * tmp) * e;
        s[k] = t[k] + (ch + tmp) * e;
      }
      const f = this.floor;
      if (f) {
        const floor = Math.min(c[f], p[f]);
        if (s[f] < floor) { s[f] = floor; if (v[f] < 0) v[f] = 0; }
      }
    }
    this.fFrame = this.frameNo;
  }
}
