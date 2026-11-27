// Run the end-to-end scenarios in a real browser:
//
//   node sdk/client/web/testing/serve.mjs
//
// then open the printed URL (add `?bench` for the benchmark). The page and the
// game server use different ports, so the browser's CORS rules apply.
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, normalize, sep } from "node:path";
import { fileURLToPath } from "node:url";

import { HOOK_SECRET, JWT_SECRET, startStack } from "./stack.mjs";

const webRoot = fileURLToPath(new URL("../", import.meta.url));
const port = Number(process.env.PORT || 8765);
const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".mjs": "text/javascript",
  ".wasm": "application/wasm",
};

const stack = await startStack();

const server = createServer(async (req, res) => {
  const send = (status, type, body) => {
    res.writeHead(status, { "content-type": type, "cache-control": "no-store" });
    res.end(body);
  };
  const json = (value) => send(200, "application/json", JSON.stringify(value));
  const path = new URL(req.url, "http://localhost").pathname;

  if (path === "/env.json") {
    return json({ base: stack.base, jwtSecret: JWT_SECRET, hookSecret: HOOK_SECRET });
  }
  if (path === "/hooks") {
    if (req.method === "DELETE") stack.hooks.length = 0;
    return json(stack.hooks);
  }
  if (path === "/") {
    res.writeHead(302, { location: "/testing/index.html" });
    return res.end();
  }
  const relative = path.slice(1);
  const file = normalize(join(webRoot, relative));
  const type = types[extname(file)];
  if (!file.startsWith(webRoot + (webRoot.endsWith(sep) ? "" : sep)) || !type) {
    return send(404, "text/plain", "not found");
  }
  try {
    send(200, type, await readFile(file));
  } catch {
    send(404, "text/plain", "not found");
  }
});

server.listen(port, "127.0.0.1", () => {
  console.log(`tests: http://localhost:${port}/testing/index.html`);
});

for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, async () => {
    server.close();
    await stack.stop();
    process.exit(0);
  });
}
