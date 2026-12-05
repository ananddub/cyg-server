//! `cyg new`: write a ready-to-run project.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::cli::{NewArgs, Template};

/// Valid project names: a lowercase letter, then lowercase letters, digits, `-` or `_`.
pub fn validate_name(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok {
        bail!("invalid project name {name:?}: use lowercase letters, digits, '-' or '_', starting with a letter");
    }
    Ok(())
}

/// Where a scaffolded project gets `engine-sdk` and `cyg-shared-engine` from.
#[derive(Debug, Clone)]
pub enum Sdk {
    /// A cyg-server checkout, as the path written into `Cargo.toml` (relative to the project when it can be).
    Path(String),
    /// A git repository holding the workspace (no machine-specific paths at all).
    Git(String),
}

impl Sdk {
    fn dep(&self, krate: &str) -> String {
        match self {
            Sdk::Path(p) => format!("{krate} = {{ path = {:?} }}", format!("{}/crates/{krate}", p.trim_end_matches('/'))),
            Sdk::Git(url) => format!("{krate} = {{ git = {url:?} }}"),
        }
    }
}

/// `to` as a path relative to the directory `from` (both absolute); `to` itself when they share no root.
fn relative(from: &Path, to: &Path) -> PathBuf {
    let (f, t): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    // sharing only the root (`/tmp/x` vs `/home/y/cyg-server`) would climb to the root and back: keep it absolute
    if common < 3 {
        return to.to_path_buf();
    }
    let mut out = PathBuf::new();
    for _ in common..f.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    if out.as_os_str().is_empty() { PathBuf::from(".") } else { out }
}

/// Every file of the project as `(relative path, contents)`.
pub fn files(name: &str, template: Template, sdk: &Sdk) -> Vec<(String, String)> {
    let predict = template == Template::Predict;
    // the matchmake response carries it (`predictWasm`) so `connect…Room(url, { predict: true })` needs no path
    let predict_url = if predict { "# where the browser fetches the prediction module from (announced to clients on join)\npredict_wasm_url = \"/game.predict.wasm\"\n" } else { "" };
    let mut v: Vec<(String, String)> = Vec::new();
    let mut add = |p: &str, c: String| v.push((p.to_string(), c));

    let mut deps = format!("{}\n", sdk.dep("engine-sdk"));
    if predict {
        deps.push_str(&format!("{}\n", sdk.dep("cyg-shared-engine")));
    }
    add(
        "Cargo.toml",
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             # One crate, one wasm: `cyg build` emits game.wasm (cyg_room_*{}).\n\
             [lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n\n\
             [dependencies]\n{deps}\n[workspace]\n",
            if predict { " + cyg_predict_*" } else { "" },
        ),
    );
    add(".gitignore", "/target/\nnode_modules/\ndist/\n.cyg/\ngame.wasm\ngame.cwasm\ngame.predict.wasm\n".into());
    add(
        "cyg.toml",
        format!(
            "# Server config for `cyg dev` / `cyg build`; cyg-server reads this file by default.\n\
             name = \"{name}\"\nwasm_module = \"game.wasm\"\n{predict_url}tick_rate = 30\npatch_rate = 30\nmax_clients = 16\n\n\
             [rooms.main]\nmax_clients = 16\ntick_rate = 30\n\n\
             [client]\n# true: tree-shake the predict exports into a minimal game.predict.wasm for the browser\nslice = {predict}\n\n\
             [cli]\n# `cyg dev` / `cyg build` regenerate the typed client from your Rust types: `room.state`, `room.onAdd(..)`,\n\
             # typed input / messages and `connectMainRoom(..)`. Nothing in it is written by hand, and nothing is listed here:\n\
             # the `#[sync]` fields of your room (`MapTracker<T>` / `StateTracker<T>`), `ClientMsg`, `ServerMsg`, the `CygInput`\n\
             # enum and the `CygOptions` struct are discovered from src/. (Override with ts_entities, ts_singletons,\n\
             # ts_client, ts_server, ts_input, ts_options.)\n\
             ts_out = \"client/src/cyg.gen.ts\"\nts_web = \"./vendor/cyg-web/cyg_web.js\"\nts_room = \"main\"\n"
        ),
    );
    add("src/lib.rs", if predict { PREDICT_RS.to_string() } else { BASIC_RS.to_string() });
    add(
        "client/package.json",
        format!(
            "{{\n  \"private\": true,\n  \"name\": \"{name}-client\",\n  \"version\": \"0.1.0\",\n  \"type\": \"module\",\n  \"scripts\": {{\n    \"dev\": \"vite\",\n    \"build\": \"tsc --noEmit && vite build\"\n  }},\n  \"devDependencies\": {{\n    \"typescript\": \"^5.0.4\",\n    \"vite\": \"^8.2.1\"\n  }}\n}}\n"
        ),
    );
    add("client/index.html", format!("<!doctype html>\n<html lang=\"en\">\n  <head>\n    <meta charset=\"UTF-8\" />\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n    <link rel=\"icon\" type=\"image/svg+xml\" href=\"/favicon.svg\" />\n    <title>{name}</title>\n    <style>body {{ margin: 0; background: #111; color: #ddd; font: 14px monospace; }} canvas {{ display: block; margin: 0 auto; }}</style>\n  </head>\n  <body>\n    {}\n    <script type=\"module\" src=\"/src/main.ts\"></script>\n  </body>\n</html>\n", if predict { "<canvas id=\"view\" width=\"640\" height=\"480\"></canvas>\n    <pre id=\"out\">connecting…</pre>" } else { "<pre id=\"out\">connecting…</pre>" }));
    add("client/public/favicon.svg", FAVICON_SVG.to_string());
    add("client/vite.config.ts", VITE_CONFIG_TS.to_string());
    add("client/tsconfig.json", "{\n  \"compilerOptions\": {\n    \"target\": \"ESNext\",\n    \"module\": \"ESNext\",\n    \"moduleResolution\": \"bundler\",\n    \"lib\": [\"ESNext\", \"DOM\", \"DOM.Iterable\"],\n    \"strict\": true,\n    \"noEmit\": true,\n    \"skipLibCheck\": true\n  },\n  \"include\": [\"src\"]\n}\n".into());
    add("client/src/env.d.ts", "/// <reference types=\"vite/client\" />\n".into());
    add("client/src/main.ts", if predict { PREDICT_MAIN_TS.to_string() } else { BASIC_MAIN_TS.to_string() });
    add(
        "README.md",
        format!(
            "# {name}\n\n```sh\ncyg dev     # build game.wasm, run cyg-server, rebuild + regenerate client/src/cyg.gen.ts on save\ncyg build   # release bundle in ./dist (game.wasm, cyg.toml, client/{})\ncd client && npm install && npm run dev   # the browser client on http://localhost:5173\n```\n\n`npm run dev` proxies `/matchmake` and `/ws` to the server `cyg dev` prints (`web_port` in `cyg.toml`, default 3000), so no env var is needed. Set `VITE_SERVER_URL` only to point the client at a different server.\n\n{}",
            if predict { ", game.predict.wasm" } else { "" },
            if predict {
                "`src/lib.rs` is a predicted multiplayer starter: `PlayerSt` is both the synced state and the predicted state\n(`#[derive(StateSync, PredictState)]`), `step` is the one movement function the server runs per input and the\nbrowser runs ahead of the server (`game.predict.wasm`). Arrow keys / WASD move your square.\n"
            } else {
                "`src/lib.rs` is the smallest room: a synced `World` counter. `client/src/cyg.gen.ts` is generated from it.\n"
            }
        ),
    );
    v
}

/// The page icon (`<link rel="icon">` in `client/index.html`), so the browser never asks for a missing /favicon.ico.
const FAVICON_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 32 32\"><rect width=\"32\" height=\"32\" rx=\"6\" fill=\"#111\"/><rect x=\"8\" y=\"8\" width=\"16\" height=\"16\" fill=\"#fc4\"/></svg>\n";

const VITE_CONFIG_TS: &str = r##"import { existsSync, readFileSync } from "node:fs";
import { defineConfig } from "vite";

// `npm run dev` serves the page on :5173 while `cyg dev` serves the game server on `web_port` (cyg.toml, default 3000).
// Proxy the server's routes so the page's same-origin calls (/matchmake, /ws) reach it: no env var needed.
// Set VITE_SERVER_URL to talk to a server elsewhere instead (the client then skips the proxy).
// A page without its generated client is a blank error in the browser: say what to run instead.
if (!existsSync(new URL("./src/cyg.gen.ts", import.meta.url))) {
  throw new Error("client/src/cyg.gen.ts not found. Run `cyg build` (or start `cyg dev`) first.");
}

function webPort(): number {
  try {
    // `cyg dev` writes the port it really uses (it moves off a busy default) while it runs
    const dev = JSON.parse(readFileSync(new URL("../.cyg/dev.json", import.meta.url), "utf8"));
    process.kill(dev.pid, 0); // throws when that `cyg dev` is gone (stale file)
    if (Number.isInteger(dev.web_port)) return dev.web_port;
  } catch {}
  try {
    const m = /^\s*web_port\s*=\s*(\d+)/m.exec(readFileSync(new URL("../cyg.toml", import.meta.url), "utf8"));
    if (m) return Number(m[1]);
  } catch {}
  return 3000;
}

const target = `http://localhost:${webPort()}`;

export default defineConfig({
  server: { proxy: { "/matchmake": target, "/ws": { target, ws: true } } },
  build: { outDir: "dist", target: "esnext" },
});
"##;

const BASIC_MAIN_TS: &str = r##"import { connectMainRoom } from "./cyg.gen";

const out = document.getElementById("out")!;
const lines: string[] = [];
function log(line: string) {
  lines.push(line);
  out.textContent = lines.slice(-20).join("\n");
}

const base = import.meta.env.VITE_SERVER_URL || `${location.protocol}//${location.host}`;
const room = await connectMainRoom(base);
log(`joined as ${room.sessionId}`);

// `room.state` is everything the server synced (here the `World` of src/lib.rs), kept live; `room.listen` fires on changes.
// With a `MapTracker<Player>` in the room you also get `room.state.players` and `room.onAdd("players", (player, id) => ..)`.
const { world } = room.state;
room.listen(world, "players", (n) => log(`players: ${n}`));
room.listen(world, "ticks", (n) => n % 30 === 0 && log(`ticks: ${n}`));
"##;

const PREDICT_MAIN_TS: &str = r##"// A predicted multiplayer starter: your square moves the instant you press a key (the SAME `step` the
// server runs, compiled to game.predict.wasm), the server's answer reconciles it, others are interpolated.
import { connectMainRoom, eidOf, rawRoom } from "./cyg.gen";

const canvas = document.getElementById("view") as HTMLCanvasElement;
const g = canvas.getContext("2d")!;
const out = document.getElementById("out")!;
const SCALE = 20; // px per metre
const STEP_MS = 1000 / 30; // the server's tick

const base = import.meta.env.VITE_SERVER_URL || `${location.protocol}//${location.host}`;
// `predict: true`: the server announced game.predict.wasm (`predict_wasm_url` in cyg.toml); the SDK loads it and
// predicts our own player with it, nothing to wire by hand
const room = await connectMainRoom(base, { predict: true });
const raw = rawRoom(room);
const me = eidOf("players", Number(room.sessionId));
await room.ready(8000, () => raw.state.entity(me) !== undefined);

// Other players are drawn a little in the past, between the server's patches.
raw.interpolate({ x: true, z: true }, { delay: 100 });
// The wasm names its own fields (`x`, `z`) and facings: nothing to list here.
const prediction = room.predict.raw;

const keys = new Set<string>();
addEventListener("keydown", (e) => keys.add(e.key.toLowerCase()));
addEventListener("keyup", (e) => keys.delete(e.key.toLowerCase()));
// a key released while the page is not focused never sends `keyup`: forget what is held, or the square keeps walking
addEventListener("blur", () => keys.clear());
document.addEventListener("visibilitychange", () => document.hidden && keys.clear());
const axis = (neg: string[], pos: string[]) => (pos.some((k) => keys.has(k)) ? 100 : 0) - (neg.some((k) => keys.has(k)) ? 100 : 0);

// Inputs sent and not yet acknowledged by the server (it acknowledges the highest number it has run).
// `pendingWorlds` is something else: it only counts inputs that carry a frozen world snapshot, so it is 0 here.
const unacked = () => {
  const acked = raw.lastCommandAck?.number ?? 0;
  return raw.pendingCommands.filter((c: { number: number }) => c.number > acked).length;
};

let last = performance.now();
let acc = 0;
function frame(now: number) {
  acc += Math.min(250, now - last);
  last = now;
  // one input frame per server tick while a movement key is held, stepped here at once and sent to the server
  // (an idle frame, `Move(0, 0)`, changes nothing, so none is sent)
  for (; acc >= STEP_MS; acc -= STEP_MS) {
    const dx = axis(["a", "arrowleft"], ["d", "arrowright"]);
    const dz = axis(["w", "arrowup"], ["s", "arrowdown"]);
    if (dx || dz) room.predict.move(dx, dz);
  }
  g.fillStyle = "#111";
  g.fillRect(0, 0, canvas.width, canvas.height);
  const at = (x: number, z: number) => [canvas.width / 2 + x * SCALE, canvas.height / 2 + z * SCALE] as const;
  for (const id of raw.state.entityIds()) {
    if (id === me) continue;
    g.fillStyle = "#6af";
    const [px, py] = at(raw.sample(id, "x") ?? 0, raw.sample(id, "z") ?? 0);
    g.fillRect(px - 8, py - 8, 16, 16);
  }
  const mine = prediction.view(0.016, 8); // [x, z]: the prediction, with a server correction eased in
  if (mine.length) {
    g.fillStyle = "#fc4";
    const [px, py] = at(mine[0], mine[1]);
    g.fillRect(px - 8, py - 8, 16, 16);
    out.textContent = `you (${mine[0].toFixed(2)}, ${mine[1].toFixed(2)}) · ${raw.state.entityIds().length} players · ${unacked()} unacked`;
  }
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
"##;

const BASIC_RS: &str = r##"//! The whole game in one crate: `cyg build` compiles it to a single `game.wasm`.

use engine_sdk::{self as cyg, AutoSync, Client, JoinOptions, StateSync, StateTracker};

/// Synced to every client; `#[derive(StateSync)]` also feeds the generated `client/src/cyg.gen.ts`.
#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct World {
    pub players: i32,
    pub ticks: i32,
}

// Every `#[sync]` field is discovered by `cyg build` / `cyg dev`: a `StateTracker<T>` becomes `room.state.<field>`,
// a `MapTracker<T>` becomes `room.state.<field>` (a Map) + `room.onAdd("<field>", ..)`, and `ClientMsg` / `ServerMsg`
// (`#[derive(CygMessage)]`) become `room.msg.*` / `room.onMessage(..)`. Nothing to list in cyg.toml.
// Entity ids are numbered for you in field order (each `MapTracker` gets its own block, a `StateTracker` an id after
// the last block), so a default `StateTracker` and any number of maps never collide.
#[derive(Default, AutoSync)]
pub struct MainRoom {
    #[sync]
    world: StateTracker<World>,
}

#[cyg::room]
impl MainRoom {
    #[on_join]
    fn joined(&mut self, _client: Client, _options: JoinOptions) {
        self.world.state.players += 1;
    }

    #[on_leave]
    fn left(&mut self, _client: Client) {
        self.world.state.players -= 1;
    }

    #[on_tick]
    fn tick(&mut self) {
        self.world.state.ticks += 1;
    }
}
"##;

const PREDICT_RS: &str = r##"//! A predicted multiplayer starter in one crate: `cyg build` compiles it to `game.wasm` (the room) and
//! tree-shakes the `#[predict]` step below into `game.predict.wasm`, so the browser runs the very code the server runs.

use cyg_shared_engine::{PredictInput, PredictState};
use engine_sdk::{self as cyg, AutoSync, Client, CygInput, JoinOptions, MapTracker, StateSync};

/// Metres per second at full stick, and the server's fixed step.
pub const SPEED: f32 = 6.0;
pub const DT: f32 = 1.0 / 30.0;

/// One player: the synced state AND the predicted state. `default = "unreliable"` streams the
/// position as often as it changes (mark `#[sync(reliable)]` on what must never be lost).
#[derive(Debug, Clone, PartialEq, Default, StateSync, PredictState)]
#[sync(default = "unreliable")]
pub struct PlayerSt {
    pub x: f32,
    pub z: f32,
}

/// One input frame on the wire: the stick, -100..=100 on each axis.
#[derive(Debug, Clone, Copy, PartialEq, PredictInput, CygInput)]
pub enum Cmd {
    Move { dx: i8, dz: i8 },
}

#[derive(Default, AutoSync)]
pub struct MainRoom {
    #[sync]
    players: MapTracker<PlayerSt>,
}

#[cyg::room(max_clients = 16)]
impl MainRoom {
    #[on_join]
    fn joined(&mut self, client: Client, _options: JoinOptions) {
        self.players.insert(client.id(), PlayerSt::default());
    }

    #[on_leave]
    fn left(&mut self, client: Client) {
        self.players.remove(client.id());
    }

    /// The shared step: the server applies it to every player's input, the browser applies it ahead of
    /// the server to your own (`game.predict.wasm`). Must be pure (no host calls): `cyg build` verifies that.
    #[predict]
    fn step(player: &mut PlayerSt, cmd: &Cmd) {
        let Cmd::Move { dx, dz } = *cmd;
        let stick = |v: i8| f32::from(v.clamp(-100, 100)) / 100.0;
        player.x += stick(dx) * SPEED * DT;
        player.z += stick(dz) * SPEED * DT;
    }

    /// A typed input frame (decoded through `CygInput`), numbered by the client for reconciliation.
    #[on_step]
    fn input(&mut self, client: Client, _number: u32, cmd: &Cmd) {
        if let Some(player) = self.players.get_mut(client.id()) {
            Self::step(player, cmd);
        }
    }
}
"##;

/// Where the cyg-server checkout (for `engine-sdk`, `cyg-shared-engine` and the `cyg-web` bindings) lives.
fn sdk_root(arg: &Option<PathBuf>) -> Result<PathBuf> {
    let root = match arg {
        Some(p) => p.canonicalize().with_context(|| format!("--sdk-path {}", p.display()))?,
        None => crate::server::bundled_sdk()
            .or_else(crate::server::source_repo)
            .context("cannot find the cyg-server sources; pass --sdk-path <checkout>")?,
    };
    if !root.join("crates/engine-sdk/Cargo.toml").is_file() {
        bail!("{} is not a cyg-server checkout (no crates/engine-sdk)", root.display());
    }
    Ok(root)
}

/// Create `<dir>/<name>`; returns its path.
pub fn create(a: &NewArgs) -> Result<PathBuf> {
    validate_name(&a.name)?;
    let checkout = sdk_root(&a.sdk_path)?;
    let root = a.dir.join(&a.name);
    if root.exists() && std::fs::read_dir(&root)?.next().is_some() {
        bail!("{} already exists and is not empty", root.display());
    }
    std::fs::create_dir_all(&root)?;
    let sdk = match &a.sdk_git {
        Some(url) => Sdk::Git(url.clone()),
        None => Sdk::Path(relative(&root.canonicalize()?, &checkout).display().to_string().replace('\\', "/")),
    };
    for (rel, text) in files(&a.name, a.template, &sdk) {
        let path = root.join(&rel);
        std::fs::create_dir_all(path.parent().expect("has parent"))?;
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    }
    // Same dependency versions as the checkout, so an offline `cargo build` resolves.
    let lock = checkout.join("Cargo.lock");
    if lock.is_file() {
        std::fs::copy(&lock, root.join("Cargo.lock"))?;
    }
    // The browser bindings, vendored so the project is self-contained.
    let pkg = checkout.join("sdk/client/web/pkg");
    if pkg.is_dir() {
        let dst = root.join("client/src/vendor/cyg-web");
        std::fs::create_dir_all(&dst)?;
        for f in ["cyg_web.js", "cyg_web.d.ts", "cyg_web_bg.wasm", "cyg_web_bg.wasm.d.ts"] {
            std::fs::copy(pkg.join(f), dst.join(f)).with_context(|| format!("copying {f} from {}", pkg.display()))?;
        }
    } else {
        bail!("{} is missing; build the web bindings first", pkg.display());
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vite_config_names_the_command_when_the_generated_client_is_missing() {
        assert!(VITE_CONFIG_TS.contains("client/src/cyg.gen.ts not found. Run `cyg build`"));
    }

    fn get<'a>(f: &'a [(String, String)], p: &str) -> &'a str {
        &f.iter().find(|(n, _)| n == p).unwrap_or_else(|| panic!("{p} missing")).1
    }

    #[test]
    fn names_are_validated() {
        for ok in ["a", "my-game", "g_2"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "1game", "My", "a b", "a/b", "-x", "é"] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    fn path_sdk() -> Sdk {
        Sdk::Path("../cyg-server".into())
    }

    #[test]
    fn basic_is_a_single_crate_with_client() {
        let f = files("my-game", Template::Basic, &path_sdk());
        for p in ["cyg.toml", "Cargo.toml", "src/lib.rs", "client/package.json", "client/index.html", "client/src/main.ts"] {
            get(&f, p);
        }
        assert!(f.iter().all(|(n, _)| !n.starts_with("room/") && !n.starts_with("predict/") && n != "client/src/cyg.d.ts"));
        assert!(get(&f, "src/lib.rs").contains("#[cyg::room]"));
        assert!(!get(&f, "src/lib.rs").contains("predict"));
        assert!(!get(&f, "client/src/main.ts").contains("predict"));
        let ts = get(&f, "client/src/main.ts");
        assert!(ts.contains("connectMainRoom") && ts.contains("room.state") && ts.contains("room.listen(world"), "{ts}");
        assert!(!ts.contains("rawRoom"));
        assert!(get(&f, ".gitignore").contains("game.wasm"));
        let cfg: toml::Value = toml::from_str(get(&f, "cyg.toml")).unwrap();
        assert_eq!(cfg["cli"]["ts_out"].as_str(), Some("client/src/cyg.gen.ts"));
        // nothing to list: the room's schemas are discovered from src/lib.rs
        for k in ["ts_singletons", "ts_entities", "ts_input", "ts_client", "ts_server", "ts_options"] {
            assert!(cfg["cli"].get(k).is_none(), "{k} is discovered, not written");
        }
    }

    #[test]
    fn predict_template_is_a_working_predicted_multiplayer_starter() {
        let f = files("my-game", Template::Predict, &path_sdk());
        let lib = get(&f, "src/lib.rs");
        // one struct is both the synced and the predicted state, one `step` is both the server's and the browser's
        for needle in ["#[derive(Debug, Clone, PartialEq, Default, StateSync, PredictState)]", "#[sync(default = \"unreliable\")]", "#[predict]", "#[on_step]", "#[cyg::room(max_clients = 16)]", "PredictInput, CygInput"] {
            assert!(lib.contains(needle), "{needle}");
        }
        assert!(lib.contains("player.x += stick(dx)") && lib.contains("Self::step(player, cmd)") && !lib.contains("predict_step"), "a real step, run by the server too: {lib}");
        let ts = get(&f, "client/src/main.ts");
        assert!(ts.contains("{ predict: true }") && ts.contains("room.predict.move(dx, dz)") && ts.contains("game.predict.wasm") && !ts.contains("predictWasm(me"));
        // the "unacked" counter reports real unacknowledged inputs, not `pendingWorlds` (always 0 without a world)
        assert!(ts.contains("raw.pendingCommands") && ts.contains("raw.lastCommandAck") && !ts.contains("prediction.pendingWorlds"), "{ts}");
        let cfg: toml::Value = toml::from_str(get(&f, "cyg.toml")).unwrap();
        assert_eq!(cfg["client"]["slice"].as_bool(), Some(true));
        assert_eq!(cfg["predict_wasm_url"].as_str(), Some("/game.predict.wasm"), "announced to clients on join");
        assert_eq!(cfg["cli"]["ts_out"].as_str(), Some("client/src/cyg.gen.ts"));
        assert_eq!(cfg["cli"]["ts_web"].as_str(), Some("./vendor/cyg-web/cyg_web.js"));
        assert!(cfg["cli"].get("ts_input").is_none() && cfg["cli"].get("ts_entities").is_none(), "discovered from src/lib.rs");
    }

    #[test]
    fn generated_manifests_are_valid_toml_with_clean_sdk_deps() {
        let f = files("my-game", Template::Predict, &path_sdk());
        for p in ["Cargo.toml", "cyg.toml"] {
            toml::from_str::<toml::Value>(get(&f, p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        }
        let m: toml::Value = toml::from_str(get(&f, "Cargo.toml")).unwrap();
        assert_eq!(m["package"]["name"].as_str(), Some("my-game"));
        assert_eq!(m["dependencies"]["engine-sdk"]["path"].as_str(), Some("../cyg-server/crates/engine-sdk"));
        assert_eq!(m["dependencies"]["cyg-shared-engine"]["path"].as_str(), Some("../cyg-server/crates/cyg-shared-engine"));
        assert_eq!(m["lib"]["crate-type"].as_array().unwrap().len(), 2);
        assert!(m.get("workspace").is_some(), "opts out of any enclosing workspace");
        let cfg: toml::Value = toml::from_str(get(&f, "cyg.toml")).unwrap();
        assert_eq!(cfg["name"].as_str(), Some("my-game"));
        assert_eq!(cfg["wasm_module"].as_str(), Some("game.wasm"));
        assert!(cfg["rooms"].get("main").is_some());
        let basic = files("g", Template::Basic, &path_sdk());
        let m: toml::Value = toml::from_str(get(&basic, "Cargo.toml")).unwrap();
        assert!(m["dependencies"].get("cyg-shared-engine").is_none(), "basic needs no predict crate");
    }

    #[test]
    fn git_sdk_leaves_no_machine_path() {
        let f = files("g", Template::Predict, &Sdk::Git("https://example.com/cyg-server".into()));
        let m: toml::Value = toml::from_str(get(&f, "Cargo.toml")).unwrap();
        assert_eq!(m["dependencies"]["engine-sdk"]["git"].as_str(), Some("https://example.com/cyg-server"));
        assert_eq!(m["dependencies"]["cyg-shared-engine"]["git"].as_str(), Some("https://example.com/cyg-server"));
        assert!(!get(&f, "Cargo.toml").contains("path"));
    }

    #[test]
    fn relative_paths_climb_out_of_the_project() {
        assert_eq!(relative(Path::new("/home/a/proj/game"), Path::new("/home/a/cyg-server")), PathBuf::from("../../cyg-server"));
        assert_eq!(relative(Path::new("/home/a/cyg-server/examples/g"), Path::new("/home/a/cyg-server")), PathBuf::from("../.."));
        assert_eq!(relative(Path::new("/home/a"), Path::new("/home/a/x/y")), PathBuf::from("x/y"));
        assert_eq!(relative(Path::new("/home/a"), Path::new("/home/a")), PathBuf::from("."));
        assert_eq!(relative(Path::new("/tmp/x/g"), Path::new("/home/a/cyg-server")), PathBuf::from("/home/a/cyg-server"), "unrelated roots stay absolute");
    }

    #[test]
    fn create_refuses_a_non_empty_directory_and_bad_sdk() {
        let t = tempfile::tempdir().unwrap();
        let mut a = NewArgs { name: "g".into(), template: Template::Basic, dir: t.path().into(), sdk_path: Some(t.path().into()), sdk_git: None };
        assert!(create(&a).unwrap_err().to_string().contains("not a cyg-server checkout"));
        a.sdk_path = None;
        std::fs::create_dir_all(t.path().join("g")).unwrap();
        std::fs::write(t.path().join("g/x"), "").unwrap();
        assert!(create(&a).unwrap_err().to_string().contains("not empty"));
        a.name = "Bad".into();
        assert!(create(&a).unwrap_err().to_string().contains("invalid project name"));
    }
}
