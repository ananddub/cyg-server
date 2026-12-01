/** Display smoothing for a predicted entity (see `smooth.js`). */
export const FOLLOW_MS: number;
export const OFFSET_MS: number;
/** Shortest signed arc, radians. */
export function wrapPi(a: number): number;

export type Pose = Record<string, number>;

export interface PoseSmootherOptions {
  /** Every smoothed channel. */
  channels: readonly string[];
  /** The channels that are radians (followed the short way across the seam). */
  angles?: readonly string[];
  /** Channels a server correction is owed on, and the teleport distance is measured over (default: the first three). */
  position?: readonly string[];
  /** Channels that snap when a `frame` key changes (a roof-local frame). */
  local?: readonly string[];
  /** Keys whose change means a new frame of reference (mode, vehicle). */
  frame?: readonly string[];
  /** The channel that never dips under the raw floor `min(prev, cur)` (default `"y"`; `null`: none). */
  floor?: string | null;
  /** Follower time constant, ms (default `FOLLOW_MS`). */
  followMs?: number;
  /** How long a correction takes to ease away, ms (default `OFFSET_MS`). */
  offsetMs?: number;
  /** Step size (m) that counts as a teleport and snaps (default 4). */
  snapDistance?: number;
  /** `false`: draw the plain extrapolated target, no follower (default `true`). */
  smooth?: boolean;
}

export class PoseSmoother {
  constructor(options: PoseSmootherOptions);
  channels: readonly string[];
  position: readonly string[];
  smooth: boolean;
  prev: Pose;
  cur: Pose;
  /** What the display still owes the last correction, per position channel (m). */
  off: Record<string, number>;
  sample(state: object): Pose;
  rebuild(state: object, stepping: boolean): void;
  commit(before: Pose): void;
  owe(delta: number[]): number;
  clearOwed(): void;
  snap(): void;
  setAlpha(alpha: number): void;
  decay(dtMs: number): void;
  display(field: string, raw: number): number;
}
