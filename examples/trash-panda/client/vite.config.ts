import { defineConfig } from "vite";

// A static client: the cyg-server it talks to is VITE_SERVER_URL (default: the page's own origin,
// `cyg-server --web-port` serving matchmaking and the websocket).
export default defineConfig(({ mode }) => ({
  base: mode === "client" ? "./" : "/",
  build: { outDir: "dist", target: "esnext" },
  server: { fs: { allow: ["../../.."] } },
}));
