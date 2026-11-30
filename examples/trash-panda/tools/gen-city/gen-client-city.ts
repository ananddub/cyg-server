// Bakes the FULL town (the server subset in sim/data/city.json plus everything the renderer needs:
// buildings, props, parks, lots, stations, set pieces, dressing, landmarks) for the browser client.
//   bun gen-client-city.ts <path to trash-panda-royale/src/shared> <out file>
import { writeFileSync } from "node:fs";
const [src, out] = process.argv.slice(2);
if (!src || !out) throw new Error("usage: bun gen-client-city.ts <src/shared> <out file>");
const map: any = await import(`${src}/map.ts`);
const json = JSON.stringify(map.CITY);
if (/NaN|Infinity/.test(json)) throw new Error("non-finite in city");
writeFileSync(out, json);
console.log("client city", Object.keys(map.CITY).join(","), (json.length / 1024).toFixed(0) + " KB");
