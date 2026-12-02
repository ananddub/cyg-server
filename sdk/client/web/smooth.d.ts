/** Display smoothing for a predicted entity (see `smooth.js`). */
export const FOLLOW_MS: number;
export const OFFSET_MS: number;
/** Shortest signed arc, radians. */
export function wrapPi(a: number): number;

export type Pose<F extends string = string> = Record<F, number>;

/** The names of `E`'s numeric fields: what a drawn / sampled read of an entity can ask for (`"yaww"` is a compile error). */
export type NumKeys<E> = { [F in Extract<keyof E, string>]: E[F] extends number ? F : never }[Extract<keyof E, string>];

export interface PoseSmootherOptions<F extends string = string> {
  /** Every smoothed channel. */
  channels: readonly F[];
  /** The channels that are radians (followed the short way across the seam). */
  angles?: readonly F[];
  /** Channels a server correction is owed on, and the teleport distance is measured over (default: the first three). */
  position?: readonly F[];
  /** Channels that snap when a `frame` key changes (a roof-local frame). */
  local?: readonly F[];
  /** Keys whose change means a new frame of reference (mode, vehicle). */
  frame?: readonly F[];
  /** The channel that never dips under the raw floor `min(prev, cur)` (default `"y"`; `null`: none). */
  floor?: F | null;
  /** Follower time constant, ms (default `FOLLOW_MS`). */
  followMs?: number;
  /** How long a correction takes to ease away, ms (default `OFFSET_MS`). */
  offsetMs?: number;
  /** Step size (m) that counts as a teleport and snaps (default 4). */
  snapDistance?: number;
  /** `false`: draw the plain extrapolated target, no follower (default `true`). */
  smooth?: boolean;
}

/** `F`: the channel names (`keyof` the entity, see `NumKeys`): a typo in `display` / `pose` fails to compile. */
export class PoseSmoother<F extends string = string> {
  constructor(options: PoseSmootherOptions<F>);
  channels: readonly F[];
  position: readonly F[];
  smooth: boolean;
  prev: Pose<F>;
  cur: Pose<F>;
  /** What the display still owes the last correction, per position channel (m). */
  off: Record<string, number>;
  sample(state: object): Pose<F>;
  rebuild(state: object, stepping: boolean): void;
  commit(before: Pose<F>): void;
  owe(delta: number[]): number;
  clearOwed(): void;
  snap(): void;
  setAlpha(alpha: number): void;
  decay(dtMs: number): void;
  display(field: F, raw: number): number;
  /** The whole drawn pose into `out` (reused when given): `out[k] = display(k, state[k])`, one follower advance. */
  pose<O extends Partial<Pose<F>> = Pose<F>>(state: object, out?: O, fields?: readonly F[]): O;
}
