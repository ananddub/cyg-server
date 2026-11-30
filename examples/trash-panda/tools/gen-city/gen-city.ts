// Bakes the (deterministic, seedless) town from the original TypeScript generator into
// sim/data/city.json, and dumps golden vectors for the Rust parity tests.
//   bun gen-city.ts <path to trash-panda-royale/src/shared> <out dir>
import { writeFileSync, mkdirSync } from "node:fs";
const [src, out] = process.argv.slice(2);
if (!src || !out) throw new Error("usage: bun gen-city.ts <src/shared> <out dir>");
mkdirSync(out, { recursive: true });
const map: any = await import(`${src}/map.ts`);
const lanes: any = await import(`${src}/lanes.ts`);
const sewer: any = await import(`${src}/sewer.ts`);
const C = map.CITY;
const strip = (b: any): any => {
  const o: any = { ...b };
  if (b.holes) o.holes = b.holes.map(strip);
  return o;
};
const city = {
  boxes: C.boxes.map(strip),
  ramps: C.ramps,
  pits: C.pits,
  bins: C.bins,
  poles: C.poles,
  loose: C.loose,
  parking: C.parking,
  pickups: C.pickups,
  crossings: C.crossings,
  nav: C.nav,
  spawns: C.spawns,
  plaza: C.plaza,
  roads: C.roads,
};
const json = JSON.stringify(city);
if (/NaN|Infinity/.test(json)) throw new Error("non-finite in city");
writeFileSync(`${out}/city.json`, json);
const fixtures = {
  manholes: sewer.MANHOLES,
  onEdge: sewer.SEWER.onEdge,
  piped: sewer.SEWER.piped,
  lanes: lanes.LANES.map((l: any) => ({ edge: l.edge, fwd: l.fwd, from: l.from, to: l.to, len: l.line.len, next: l.next, pts: l.line.pts })),
  counts: { boxes: C.boxes.length, ramps: C.ramps.length, pits: C.pits.length, bins: C.bins.length, poles: C.poles.length, pickups: C.pickups.length },
};
writeFileSync(`${out}/golden-world.json`, JSON.stringify(fixtures));
console.log("city", C.boxes.length, "boxes", C.ramps.length, "ramps", "manholes", sewer.MANHOLES.length, "lanes", lanes.LANES.length);
