// A Node resolve hook for the game's shared modules, which are written for Vite: `./x.js` names
// `./x.ts`, and `./city.json` is imported without an import attribute.
import { fileURLToPath } from "node:url";

export async function resolve(specifier, context, next) {
  try {
    const r = await next(specifier, context);
    return specifier.endsWith(".json") ? { ...r, importAttributes: { type: "json" } } : r;
  } catch (err) {
    if (err?.code === "ERR_MODULE_NOT_FOUND" && specifier.endsWith(".js")) return next(specifier.slice(0, -3) + ".ts", context);
    if (err?.code === "ERR_IMPORT_ATTRIBUTE_MISSING" && specifier.endsWith(".json")) {
      const r = await next(specifier, { ...context, importAttributes: { type: "json" } });
      return { ...r, importAttributes: { type: "json" } };
    }
    throw err;
  }
}
void fileURLToPath;
