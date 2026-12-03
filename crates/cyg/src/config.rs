//! Project discovery: find `cyg.toml`, then the room / predict / client parts by convention.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// `room = "..."`-style directory override, or `predict = false` to switch a part off.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum DirOpt {
    Enabled(bool),
    Dir(String),
}

/// The optional `[cli]` table of `cyg.toml` (every key has a convention-based default).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliSection {
    pub room: Option<String>,
    pub predict: Option<DirOpt>,
    pub client: Option<DirOpt>,
    /// Fully qualified Rust paths of `StateSync` / `CygMessage` / `CygInput` types (rooted at the
    /// room crate, e.g. `my_room::state::World`) to emit TypeScript definitions for.
    #[serde(default)]
    pub dts_types: Vec<String>,
    /// Where the generated definitions go (default `client/src/cyg.generated.d.ts`).
    pub dts_out: Option<String>,
    /// Where the typed client (`cyg.gen.ts`: entity tables, `ServerMsg` + `onMessage`, typed input, `connect<Room>Room`)
    /// is written. Setting it turns the generation on; see [`crate::tsgen`].
    pub ts_out: Option<String>,
    /// Import specifier of cyg-web as seen from `ts_out` (default `cyg-web`).
    pub ts_web: Option<String>,
    /// Room name joined by default (`town` → `TownRoom`, `connectTownRoom`).
    pub ts_room: Option<String>,
    /// Rust paths of the `CygMessage` enums (server → client / client → server) and the `CygInput` enum.
    /// Each one left out is discovered from the sources (`ServerMsg`, `ClientMsg`, the `CygInput` enum).
    pub ts_server: Option<String>,
    pub ts_client: Option<String>,
    pub ts_input: Option<String>,
    /// The join options struct (`#[derive(CygOptions)]`): types `connect<Room>Room(url, { options })`
    /// (discovered when left out).
    pub ts_options: Option<String>,
    /// `"kind=rust::Path"` per synced entity kind, in id-block order. Left out: discovered from the room's
    /// `#[sync]` `MapTracker<T>` / `ArrayTracker<T>` fields ([`crate::discover`]); `[]` means none.
    pub ts_entities: Option<Vec<String>>,
    /// `"name=rust::Path"` per singleton entity (ids right after the last block). Left out: discovered from
    /// the room's `#[sync]` `StateTracker<T>` fields; `[]` means none.
    pub ts_singletons: Option<Vec<String>>,
}

/// The optional `[client]` table of `cyg.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientSection {
    /// Tree-shake the predict exports out of `game.wasm` into `game.predict.wasm`.
    #[serde(default)]
    pub slice: bool,
}

/// A Cargo package the project builds to wasm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateInfo {
    pub dir: PathBuf,
    pub manifest: PathBuf,
    pub package: String,
    /// Artifact stem: `[lib].name` or the package name with `-` -> `_`.
    pub artifact: String,
}

impl CrateInfo {
    pub fn load(dir: &Path) -> Result<Self> {
        let manifest = dir.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest)
            .with_context(|| format!("reading {} (a crate directory named in cyg.toml must hold a Cargo.toml)", manifest.display()))?;
        let v: toml::Value = toml::from_str(&text)
            .with_context(|| format!("parsing {}", manifest.display()))?;
        let package = v
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .with_context(|| format!("{} has no [package].name", manifest.display()))?
            .to_string();
        let artifact = v
            .get("lib")
            .and_then(|l| l.get("name"))
            .and_then(|n| n.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| package.replace('-', "_"));
        Ok(Self { dir: dir.to_path_buf(), manifest, package, artifact })
    }

    pub fn wasm_file_name(&self) -> String {
        format!("{}.wasm", self.artifact)
    }
}

#[derive(Debug, Clone)]
pub struct Project {
    pub root: PathBuf,
    pub config_path: PathBuf,
    /// The whole `cyg.toml`.
    pub config: toml::Value,
    pub cli: CliSection,
    pub client_cfg: ClientSection,
    pub name: String,
    pub room: CrateInfo,
    pub predict: Option<CrateInfo>,
    /// Directory of the optional web client (holds `package.json`); only bundled by `cyg build`.
    pub client: Option<PathBuf>,
}

/// The error for a `[table]` of `cyg.toml` that does not parse (an unknown key is the usual cause: serde names the valid ones).
fn bad_table(table: &str, config: &Path, e: toml::de::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "[{table}] in {} is invalid: {}. Fix or remove that key in {} (the keys are listed in crates/cyg/README.md).",
        config.display(),
        e.message(),
        config.display()
    )
}

/// Walk up from `start` to the nearest directory containing `cyg.toml`.
pub fn find_config(start: &Path) -> Result<PathBuf> {
    let start = start
        .canonicalize()
        .with_context(|| format!("project directory {} does not exist", start.display()))?;
    for dir in start.ancestors() {
        let candidate = dir.join("cyg.toml");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    bail!(
        "no cyg.toml found in {} or any parent. Run `cyg new <name>` to create a project, or point at one with `--dir <project>`.",
        start.display()
    )
}

fn resolve(root: &Path, opt: &Option<DirOpt>, default: &str, marker: &str) -> Option<PathBuf> {
    match opt {
        Some(DirOpt::Enabled(false)) => None,
        Some(DirOpt::Dir(d)) => Some(root.join(d)),
        Some(DirOpt::Enabled(true)) | None => {
            let p = root.join(default);
            p.join(marker).is_file().then_some(p)
        }
    }
}

impl Project {
    /// Discover the project containing `dir`.
    pub fn discover(dir: &Path) -> Result<Self> {
        let config_path = find_config(dir)?;
        let root = config_path.parent().expect("file has a parent").to_path_buf();
        let text = std::fs::read_to_string(&config_path)
            .with_context(|| format!("reading {}", config_path.display()))?;
        let config: toml::Value =
            toml::from_str(&text).with_context(|| format!("parsing {}", config_path.display()))?;
        let cli: CliSection = match config.get("cli") {
            Some(v) => v.clone().try_into().map_err(|e| bad_table("cli", &config_path, e))?,
            None => CliSection::default(),
        };
        let client_cfg: ClientSection = match config.get("client") {
            Some(v) => v.clone().try_into().map_err(|e| bad_table("client", &config_path, e))?,
            None => ClientSection::default(),
        };
        let name = config
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::to_string)
            .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "game".into());

        let room_dir = match &cli.room {
            Some(d) => root.join(d),
            None if root.join("room/Cargo.toml").is_file() => root.join("room"),
            None if root.join("Cargo.toml").is_file() => root.clone(),
            None => bail!(
                "no room crate found: expected {0}/room/Cargo.toml or {0}/Cargo.toml. Create one (`cyg new <name>` makes a project), or set `room = \"<dir>\"` under [cli] in {0}/cyg.toml",
                root.display()
            ),
        };
        for key in ["port", "web_port"] {
            if let Some(v) = config.get(key) {
                if !v.as_integer().is_some_and(|p| (1..=65535).contains(&p)) {
                    bail!("`{key} = {v}` in {} is not a port. Set it to a number from 1 to 65535, e.g. `{key} = {}`.", config_path.display(), if key == "port" { 8080 } else { 3000 });
                }
            }
        }
        let room = CrateInfo::load(&room_dir)?;
        let predict = resolve(&root, &cli.predict, "predict", "Cargo.toml")
            .map(|d| CrateInfo::load(&d))
            .transpose()?;
        let client = resolve(&root, &cli.client, "client", "package.json");
        Ok(Self { root, config_path, config, cli, client_cfg, name, room, predict, client })
    }

    /// Single-crate layout: the project root itself is the one package holding room + predict.
    pub fn is_single(&self) -> bool {
        self.room.dir == self.root
    }

    /// Base name of the built artifacts: `game` for the single layout, `room` otherwise.
    pub fn wasm_stem(&self) -> &'static str {
        if self.is_single() { "game" } else { "room" }
    }

    /// Where `cyg-server` looks for the module: `wasm_module` (relative to `cyg.toml`), default
    /// `game.wasm`.
    pub fn wasm_module_path(&self) -> PathBuf {
        let rel = self.config.get("wasm_module").and_then(|v| v.as_str()).unwrap_or("game.wasm");
        self.root.join(rel)
    }

    /// `web_port` from `cyg.toml` (the server default is 3000).
    pub fn web_port(&self) -> u16 {
        self.config_port("web_port").unwrap_or(crate::ports::DEFAULT_WEB_PORT)
    }

    /// A port the user wrote in `cyg.toml` (`port` or `web_port`); `None` when the key is absent.
    pub fn config_port(&self, key: &str) -> Option<u16> {
        self.config.get(key).and_then(|v| v.as_integer()).map(|p| p as u16)
    }

    /// The typed-client generation (`[cli] ts_out`): where it goes and what it covers.
    pub fn ts_gen(&self) -> Result<Option<(PathBuf, crate::tsgen::Spec)>> {
        let Some(out) = &self.cli.ts_out else { return Ok(None) };
        // what `cyg.toml` does not say, the room's sources do
        let found = (self.cli.ts_entities.is_none()
            || self.cli.ts_singletons.is_none()
            || self.cli.ts_server.is_none()
            || self.cli.ts_client.is_none()
            || self.cli.ts_input.is_none()
            || self.cli.ts_options.is_none())
        .then(|| crate::discover::scan(&self.room.dir))
        .unwrap_or_default();
        let pairs = |explicit: &Option<Vec<String>>, what: &str, found: &[(String, String)]| match explicit {
            Some(items) => crate::tsgen::parse_pairs(items, what),
            None => Ok(found.to_vec()),
        };
        let spec = crate::tsgen::Spec {
            web: self.cli.ts_web.clone().unwrap_or_else(|| "cyg-web".into()),
            room: self.cli.ts_room.clone(),
            server: self.cli.ts_server.clone().or(found.server.clone()),
            client: self.cli.ts_client.clone().or(found.client.clone()),
            input: self.cli.ts_input.clone().or(found.input.clone()),
            options: self.cli.ts_options.clone().or(found.options.clone()),
            entities: pairs(&self.cli.ts_entities, "ts_entities", &found.entities)?,
            singletons: pairs(&self.cli.ts_singletons, "ts_singletons", &found.singletons)?,
        };
        for note in &found.notes {
            eprintln!("cyg: note: {note}");
        }
        Ok(Some((self.root.join(out), spec)))
    }

    pub fn dts_out(&self) -> Option<PathBuf> {
        if self.cli.dts_types.is_empty() {
            return None;
        }
        let default = if self.is_single() { "client/src/cyg.d.ts" } else { "client/src/cyg.generated.d.ts" };
        let rel = self.cli.dts_out.as_deref().unwrap_or(default);
        Some(self.root.join(rel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn krate(root: &Path, dir: &str, pkg: &str, extra: &str) {
        write(root, &format!("{dir}/Cargo.toml"), &format!("[package]\nname = \"{pkg}\"\n{extra}"));
    }

    #[test]
    fn finds_cyg_toml_in_parents() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "name = \"g\"\n");
        write(t.path(), "a/b/c/keep", "");
        let found = find_config(&t.path().join("a/b/c")).unwrap();
        assert_eq!(found, t.path().canonicalize().unwrap().join("cyg.toml"));
    }

    #[test]
    fn missing_cyg_toml_is_a_clear_error() {
        let t = tempfile::tempdir().unwrap();
        let err = find_config(t.path()).unwrap_err().to_string();
        assert!(err.contains("no cyg.toml found") && err.contains("Run `cyg new <name>`") && err.contains("--dir"), "{err}");
        assert!(find_config(&t.path().join("nope")).is_err());
    }

    #[test]
    fn discovers_room_predict_client_by_convention() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "name = \"demo\"\nweb_port = 4100\n");
        krate(t.path(), "room", "demo-room", "");
        krate(t.path(), "predict", "demo-predict", "[lib]\nname = \"custom_predict\"\n");
        write(t.path(), "client/package.json", "{}");
        let p = Project::discover(t.path()).unwrap();
        assert_eq!(p.name, "demo");
        assert_eq!(p.web_port(), 4100);
        assert_eq!(p.room.artifact, "demo_room");
        assert_eq!(p.room.wasm_file_name(), "demo_room.wasm");
        assert_eq!(p.predict.as_ref().unwrap().wasm_file_name(), "custom_predict.wasm");
        assert!(p.client.as_ref().unwrap().ends_with("client"));
        assert!(p.dts_out().is_none());
    }

    #[test]
    fn root_package_is_the_room_when_there_is_no_room_dir() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "");
        krate(t.path(), ".", "solo", "");
        let p = Project::discover(t.path()).unwrap();
        assert_eq!(p.room.package, "solo");
        assert!(p.predict.is_none() && p.client.is_none());
        assert_eq!(p.web_port(), 3000);
        // name falls back to the directory name
        assert_eq!(p.name, t.path().file_name().unwrap().to_string_lossy());
    }

    #[test]
    fn single_crate_layout_and_client_slice() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "[client]\nslice = true\n");
        krate(t.path(), ".", "solo", "");
        let p = Project::discover(t.path()).unwrap();
        assert!(p.is_single() && p.client_cfg.slice);
        assert!(p.dts_out().is_none());
        write(t.path(), "cyg.toml", "[cli]\ndts_types = [\"solo::W\"]\n");
        let p = Project::discover(t.path()).unwrap();
        assert!(p.dts_out().unwrap().ends_with("client/src/cyg.d.ts"));
        write(t.path(), "cyg.toml", "[client]\nslice = true\n");
        let p = Project::discover(t.path()).unwrap();
        assert_eq!(p.wasm_stem(), "game");
        assert!(p.wasm_module_path().ends_with("game.wasm"));
        write(t.path(), "cyg.toml", "wasm_module = \"out/x.wasm\"\n");
        let p = Project::discover(t.path()).unwrap();
        assert!(!p.client_cfg.slice && p.wasm_module_path().ends_with("out/x.wasm"));
        write(t.path(), "cyg.toml", "[client]\nslice = 3\n");
        assert!(Project::discover(t.path()).unwrap_err().to_string().contains("[client]"));
    }

    #[test]
    fn a_wrong_config_key_names_the_key_the_valid_ones_and_the_fix() {
        let t = tempfile::tempdir().unwrap();
        krate(t.path(), "room", "r", "");
        write(t.path(), "cyg.toml", "[cli]\nts_ou = \"x.ts\"\n");
        let e = Project::discover(t.path()).unwrap_err().to_string();
        assert!(e.contains("[cli]") && e.contains("ts_ou") && e.contains("ts_out") && e.contains("Fix or remove that key"), "{e}");
        write(t.path(), "cyg.toml", "[client]\nslices = true\n");
        let e = Project::discover(t.path()).unwrap_err().to_string();
        assert!(e.contains("[client]") && e.contains("slices") && e.contains("slice"), "{e}");
    }

    #[test]
    fn a_port_that_is_not_a_port_is_rejected_with_an_example() {
        let t = tempfile::tempdir().unwrap();
        krate(t.path(), "room", "r", "");
        for bad in ["web_port = 70000", "web_port = \"3000\"", "port = 0"] {
            write(t.path(), "cyg.toml", &format!("{bad}\n"));
            let e = Project::discover(t.path()).unwrap_err().to_string();
            assert!(e.contains("is not a port") && e.contains("1 to 65535") && e.contains("e.g. `"), "{bad}: {e}");
        }
        write(t.path(), "cyg.toml", "web_port = 4100\nport = 9000\n");
        let p = Project::discover(t.path()).unwrap();
        assert_eq!((p.web_port(), p.config_port("port")), (4100, Some(9000)));
    }

    #[test]
    fn multi_crate_layout_is_not_single() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "");
        krate(t.path(), "room", "r", "");
        let p = Project::discover(t.path()).unwrap();
        assert!(!p.is_single());
        assert_eq!(p.wasm_stem(), "room");
    }

    #[test]
    fn cli_table_overrides_and_disables() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "cyg.toml",
            "name = \"x\"\n[cli]\nroom = \"server\"\npredict = false\nclient = \"web\"\ndts_types = [\"x_srv::S\"]\ndts_out = \"web/t.d.ts\"\n",
        );
        krate(t.path(), "server", "x-srv", "");
        krate(t.path(), "predict", "x-predict", "");
        write(t.path(), "web/package.json", "{}");
        let p = Project::discover(t.path()).unwrap();
        assert_eq!(p.room.package, "x-srv");
        assert!(p.predict.is_none(), "predict = false wins over the convention");
        assert!(p.client.as_ref().unwrap().ends_with("web"));
        assert!(p.dts_out().unwrap().ends_with("web/t.d.ts"));
    }

    #[test]
    fn dts_out_defaults_next_to_the_client_sources() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "[cli]\ndts_types = [\"a::B\"]\n");
        krate(t.path(), "room", "r", "");
        let p = Project::discover(t.path()).unwrap();
        assert!(p.dts_out().unwrap().ends_with("client/src/cyg.generated.d.ts"));
    }

    #[test]
    fn missing_room_and_bad_config_error_out() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "name = \"x\"\n");
        assert!(Project::discover(t.path()).unwrap_err().to_string().contains("no room crate"));
        write(t.path(), "cyg.toml", "name = [\n");
        assert!(Project::discover(t.path()).is_err());
        write(t.path(), "cyg.toml", "[cli]\ndts_types = 3\n");
        krate(t.path(), "room", "r", "");
        assert!(Project::discover(t.path()).unwrap_err().to_string().contains("[cli]"));
    }

    #[test]
    fn ts_gen_discovers_what_cyg_toml_leaves_out() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cyg.toml", "[cli]\nts_out = \"c/gen.ts\"\n");
        krate(t.path(), ".", "solo", "");
        write(
            t.path(),
            "src/lib.rs",
            "#[derive(StateSync)] pub struct P {}\n#[derive(StateSync)] pub struct W {}\n#[derive(CygMessage)] pub enum ClientMsg { A }\n#[derive(AutoSync)] pub struct R { #[sync] players: MapTracker<P>, #[sync] world: StateTracker<W> }\n",
        );
        let (out, spec) = Project::discover(t.path()).unwrap().ts_gen().unwrap().unwrap();
        assert!(out.ends_with("c/gen.ts"));
        assert_eq!(spec.entities, [("players".to_string(), "P".to_string())]);
        assert_eq!(spec.singletons, [("world".to_string(), "W".to_string())]);
        assert_eq!(spec.client.as_deref(), Some("ClientMsg"));
        // explicit keys win, `[]` switches a part off
        write(t.path(), "cyg.toml", "[cli]\nts_out = \"c/gen.ts\"\nts_entities = []\nts_singletons = [\"w=solo::W\"]\nts_client = \"solo::Other\"\n");
        let (_, spec) = Project::discover(t.path()).unwrap().ts_gen().unwrap().unwrap();
        assert!(spec.entities.is_empty());
        assert_eq!(spec.singletons, [("w".to_string(), "solo::W".to_string())]);
        assert_eq!(spec.client.as_deref(), Some("solo::Other"));
    }
}
