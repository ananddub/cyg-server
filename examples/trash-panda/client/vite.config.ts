import { readFileSync } from "node:fs";
import { defineConfig } from "vite";

// `npm run dev` serves the page on :5173 while `cyg dev` serves the game server on `web_port` (cyg.toml, default 3000).
// Proxy the server's routes so the page's same-origin calls (/matchmake, /ws) reach it: no env var needed.
// Set VITE_SERVER_URL to talk to a server elsewhere instead (the client then skips the proxy).
function webPort(): number {
  try {
    const m = /^\s*web_port\s*=\s*(\d+)/m.exec(readFileSync(new URL("../cyg.toml", import.meta.url), "utf8"));
    if (m) return Number(m[1]);
  } catch {}
  return 3000;
}

const target = `http://localhost:${webPort()}`;

export default defineConfig(({ mode }) => ({
  base: mode === "client" ? "./" : "/",
  build: { outDir: "dist", target: "esnext" },
  server: {
    fs: { allow: ["../../.."] },
    proxy: { "/matchmake": target, "/ws": { target, ws: true } },
  },
}));
