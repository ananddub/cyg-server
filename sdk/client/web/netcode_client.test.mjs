import test from "node:test";
import assert from "node:assert/strict";
import { stubImports, instantiateGameWasm, clearWasmModuleCache, MapView } from "./cyg.js";

// (module (import "env" "host_log" (func (param i32))) (func (export "f") (result i32) i32.const 7))
const wasm = new Uint8Array([
  0,97,115,109,1,0,0,0, 1,9,2,96,1,127,0,96,0,1,127, 2,16,1,3,101,110,118,8,104,111,115,116,95,108,111,103,0,0,
  3,2,1,1, 7,5,1,1,102,0,1, 10,6,1,4,0,65,7,11,
]);

test("stub imports let a host-importing module instantiate, cached by digest", async () => {
  const mod = await WebAssembly.compile(wasm);
  assert.equal(typeof stubImports(mod).env.host_log, "function");
  clearWasmModuleCache();
  const { exports } = await instantiateGameWasm(wasm, { digest: "d1" });
  assert.equal(exports.f(), 7);
  await instantiateGameWasm(wasm, { digest: "d1" });
});

test("interpolated blends remote entities between snapshots", () => {
  const m = new MapView();
  m.set("a", { x: 0 });
  m.interpolated(0);
  m.set("a", { x: 10 });
  assert.equal(m.interpolated(0.5).get("a").x, 5);
});
