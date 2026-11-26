// @ts-nocheck — Deterministic f32 math helpers for AssemblyScript game rooms.
// Avoids host/browser libm differences on prediction & replay paths.

export const PI: f32 = 3.14159265;
export const TAU: f32 = 6.28318531;

export function fround(x: f64): f32 {
  return <f32>x;
}

export function clamp(v: f32, lo: f32, hi: f32): f32 {
  return v < lo ? lo : v > hi ? hi : v;
}

export function lerp(a: f32, b: f32, t: f32): f32 {
  return a + (b - a) * clamp(t, 0.0, 1.0);
}

export function wrapAngle(a: f32): f32 {
  let r = a % TAU;
  if (r > PI) r -= TAU;
  if (r < -PI) r += TAU;
  return r;
}

/** Deterministic Bhaskara-style f32 sine approximation (~0.001 max error). */
export function sinF32(x: f32): f32 {
  const a = wrapAngle(x);
  const absA = a < 0.0 ? -a : a;
  const b = <f32>(4.0 / PI);
  const c = <f32>(-4.0 / (PI * PI));
  const y = b * a + c * a * absA;
  return <f32>0.225 * (y * (y < 0.0 ? -y : y) - y) + y;
}

export function cosF32(x: f32): f32 {
  return sinF32(x + PI * 0.5);
}
