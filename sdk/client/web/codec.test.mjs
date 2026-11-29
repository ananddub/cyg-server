import test from "node:test";
import assert from "node:assert/strict";
import { defineMessage } from "./cyg.js";

const M = defineMessage([
  ["Unit", []],
  ["All", [["a","i8"],["b","u8"],["c","i16"],["d","u16"],["e","i32"],["f","u32"],["g","i64"],["h","u64"],["i","f32"],["j","f64"],["k","bool"],["l","vec2"],["m","vec3"],["s","string"]]],
]);

test("unit variant is a single tag byte", () => {
  assert.deepEqual([...M.Unit()], [0]);
  assert.deepEqual(M.decode(M.Unit()), { type: "Unit" });
});

test("full roundtrip incl. negatives and 64-bit", () => {
  const v = { a: -5, b: 250, c: -300, d: 60000, e: -70000, f: 4000000000, g: -123456789012, h: 9007199254740991, i: 1.5, j: -2.25, k: true, l: { x: 1, y: -2 }, m: { x: 1, y: 2, z: 3 }, s: "héllo✓" };
  const bytes = M.All(v);
  assert.deepEqual(M.decode(bytes), { type: "All", ...v });
});

test("exact LE bytes match Rust layout", () => {
  const N = defineMessage({ A: [["x", "i32"], ["y", "i64"], ["s", "string"]] });
  assert.deepEqual([...N.A({ x: -2, y: -1, s: "hi" })],
    [0, 0xfe, 0xff, 0xff, 0xff, 255, 255, 255, 255, 255, 255, 255, 255, 2, 104, 105]);
});

test("truncated, unknown tag, invalid utf8 -> null", () => {
  const bytes = M.All({ s: "abc" });
  for (let n = 0; n < bytes.length; n++) assert.equal(M.decode(bytes.subarray(0, n)), null);
  assert.equal(M.decode(new Uint8Array([9])), null);
  const S = defineMessage({ T: [["s", "string"]] });
  assert.equal(S.decode(new Uint8Array([0, 1, 0xff])), null);
});

test("long string truncates on a char boundary", () => {
  const S = defineMessage({ T: [["s", "string"]] });
  const out = S.decode(S.T({ s: "é".repeat(200) }));
  assert.equal(out.s, "é".repeat(127)); // 254 bytes
});

test("non-finite floats decode to 0", () => {
  const F = defineMessage({ T: [["v", "vec2"], ["f", "f32"]] });
  const b = F.T({ v: { x: NaN, y: Infinity }, f: -Infinity });
  assert.deepEqual(F.decode(b), { type: "T", v: { x: 0, y: 0 }, f: 0 });
});
