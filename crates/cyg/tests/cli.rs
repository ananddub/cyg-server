//! End-to-end: the real `cyg` binary scaffolds, builds and (ignored, slow) serves projects.
//!
//! Cargo output is shared in `<repo>/target/cyg-test` so the wasm builds of the engine crates
//! are paid once. Client builds need an installed `node_modules`; the trash-panda client's is
//! symlinked into scaffolds (client assertions are skipped when it is absent).

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

fn cyg() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cyg"));
    c.env("CARGO_TARGET_DIR", repo().join("target/cyg-test"));
    c
}

fn ok(out: Output, what: &str) -> Output {
    assert!(
        out.status.success(),
        "{what} failed ({}):\n{}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn link_node_modules(project: &Path) -> bool {
    #[cfg(unix)]
    {
        let nm = repo().join("examples/trash-panda/client/node_modules");
        if nm.is_dir() {
            std::os::unix::fs::symlink(nm, project.join("client/node_modules")).unwrap();
            return true;
        }
    }
    let _ = project;
    false
}

fn scaffold(dir: &Path, name: &str, template: &str) -> PathBuf {
    ok(cyg().args(["new", name, "--template", template, "--dir"]).arg(dir).output().unwrap(), "cyg new");
    dir.join(name)
}

fn assert_wasm(p: &Path) {
    let b = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    assert_eq!(&b[..4], b"\0asm", "{} is not wasm", p.display());
}

#[test]
fn help_and_version_work() {
    let out = ok(cyg().arg("--help").output().unwrap(), "--help");
    let text = String::from_utf8_lossy(&out.stdout);
    for cmd in ["new", "init", "dev", "build"] {
        assert!(text.contains(cmd), "help lists {cmd}: {text}");
    }
    ok(cyg().arg("--version").output().unwrap(), "--version");
    assert!(!cyg().arg("bogus").output().unwrap().status.success());
}

#[test]
fn new_rejects_bad_names_and_existing_dirs() {
    let t = tempfile::tempdir().unwrap();
    let bad = cyg().args(["new", "Bad Name", "--dir"]).arg(t.path()).output().unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("invalid project name"));
    scaffold(t.path(), "ok", "basic");
    let again = cyg().args(["new", "ok", "--dir"]).arg(t.path()).output().unwrap();
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("not empty"));
}

#[test]
fn build_outside_a_project_explains_itself() {
    let t = tempfile::tempdir().unwrap();
    let out = cyg().args(["build", "--dir"]).arg(t.path()).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no cyg.toml found"));
}

#[test]
fn basic_scaffold_builds_wasm_types_and_client() {
    let t = tempfile::tempdir().unwrap();
    let p = scaffold(t.path(), "arena", "basic");
    assert!(p.join("client/src/vendor/cyg-web/cyg_web.js").is_file());
    assert!(p.join("client/public/favicon.svg").is_file(), "the page has an icon: no /favicon.ico 404");
    assert!(std::fs::read_to_string(p.join("client/index.html")).unwrap().contains(r#"rel="icon""#));
    let client = link_node_modules(&p);
    if !client {
        // no npm packages available: still prove the wasm + types half
        std::fs::remove_dir_all(p.join("client")).unwrap();
    }
    // run from a nested directory: config discovery walks up
    let out = t.path().join("out");
    ok(cyg().args(["build", "--dir"]).arg(p.join("src")).arg("--out").arg(&out).output().unwrap(), "cyg build");

    assert_wasm(&out.join("game.wasm"));
    assert_wasm(&p.join("game.wasm"));
    assert!(!out.join("game.predict.wasm").exists(), "basic has no predict wasm");
    let cfg: toml::Value = toml::from_str(&std::fs::read_to_string(out.join("cyg.toml")).unwrap()).unwrap();
    assert_eq!(cfg["wasm_module"].as_str(), Some("game.wasm"));
    assert!(cfg.get("cli").is_none(), "[cli] is dev-time only");
    if client {
        assert!(out.join("client/index.html").is_file());
        let gen_ts = std::fs::read_to_string(p.join("client/src/cyg.gen.ts")).unwrap();
        assert!(gen_ts.contains("export interface World") && gen_ts.contains("players: number;") && gen_ts.contains("connectMainRoom"), "{gen_ts}");
        assert!(out.join("client/index.html").is_file());
    }
}

#[test]
fn predict_scaffold_builds_both_wasms_and_publishes_predict_to_the_client() {
    let t = tempfile::tempdir().unwrap();
    let p = scaffold(t.path(), "duel", "predict");
    let main_ts = std::fs::read_to_string(p.join("client/src/main.ts")).unwrap();
    assert!(main_ts.contains(r#"addEventListener("blur", () => keys.clear())"#), "held keys are forgotten on focus loss");
    let client = link_node_modules(&p);
    let out = t.path().join("dist-out");
    ok(cyg().args(["build", "--dir"]).arg(&p).arg("--out").arg(&out).output().unwrap(), "cyg build");
    assert_wasm(&out.join("game.wasm"));
    let sliced = out.join("game.predict.wasm");
    assert_wasm(&sliced);
    assert!(
        std::fs::metadata(&sliced).unwrap().len() < std::fs::metadata(out.join("game.wasm")).unwrap().len(),
        "slice = true shrinks the browser module"
    );
    let m = walrus::Module::from_buffer(&std::fs::read(&sliced).unwrap()).unwrap();
    assert_eq!(m.imports.iter().count(), 0, "sliced predict has no host imports");
    assert!(m.exports.iter().any(|e| e.name.starts_with("cyg_predict_")));
    assert!(!m.exports.iter().any(|e| e.name.starts_with("cyg_room_")));
    if client {
        let gen_ts = std::fs::read_to_string(p.join("client/src/cyg.gen.ts")).unwrap();
        assert!(gen_ts.contains("export interface PlayerSt") && gen_ts.contains("Move(dx: number, dz: number)"), "{gen_ts}");
        assert!(p.join("client/public/game.predict.wasm").is_file());
        assert!(out.join("client/game.predict.wasm").is_file(), "public/ files ship with the bundle");
    }
    // a second build is idempotent
    ok(cyg().args(["build", "--dir"]).arg(&p).arg("--out").arg(&out).output().unwrap(), "cyg build again");
}

#[test]
fn trash_panda_is_discovered_without_configuration() {
    // examples/ is not on main; skip when the reference example is absent.
    if !repo().join("examples/trash-panda/Cargo.toml").is_file() { return; }
    let p = cyg::config::Project::discover(&repo().join("examples/trash-panda/src")).unwrap();
    assert_eq!(p.name, "trash-panda");
    assert_eq!(p.room.package, "trash-panda");
    assert!(p.is_single(), "one crate holds room + predict");
    assert!(p.predict.is_none() && p.client_cfg.slice);
    assert!(p.client.as_ref().unwrap().join("package.json").is_file());
    assert_eq!(p.web_port(), 3000);
    assert!(p.dts_out().is_none(), "the typed client replaces the loose .d.ts");
    let (out, spec) = p.ts_gen().unwrap().unwrap();
    assert!(out.ends_with("examples/trash-panda/client/src/net/cyg.gen.ts"));
    assert_eq!((spec.room.as_deref(), spec.entities.len(), spec.singletons.len()), (Some("town"), 9, 2));
    assert_eq!(spec.input.as_deref(), Some("trash_panda::sim::predict::Cmd"));
}

/// Full `cyg build --dir examples/trash-panda` (rebuilds the example's client bundle in place).
#[test]
#[ignore = "slow: builds trash-panda wasm + its client bundle"]
fn trash_panda_builds() {
    let t = tempfile::tempdir().unwrap();
    ok(
        cyg().args(["build", "--dir"]).arg(repo().join("examples/trash-panda")).arg("--out").arg(t.path()).output().unwrap(),
        "cyg build trash-panda",
    );
    assert_wasm(&t.path().join("game.wasm"));
    assert_wasm(&t.path().join("game.predict.wasm"));
    assert!(t.path().join("client/index.html").is_file());
    assert!(t.path().join("client/game.predict.wasm").is_file());
    let gen_ts = std::fs::read_to_string(repo().join("examples/trash-panda/client/src/net/cyg.gen.ts")).unwrap();
    for needle in ["export type ServerMsg", "export interface RoundSt", "export interface InputApi", "export class TownRoom", "export const connectTownRoom"] {
        assert!(gen_ts.contains(needle), "cyg.gen.ts lacks `{needle}`");
    }
}

#[cfg(unix)]
fn wait_port(port: u16, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if TcpStream::connect(("localhost", port)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

#[cfg(unix)]
/// Kills the whole process group (cyg, cyg-server) so nothing outlives the test.
struct Kill(std::process::Child);
#[cfg(unix)]
impl Drop for Kill {
    fn drop(&mut self) {
        let pgid = self.0.id();
        let _ = Command::new("kill").args(["-TERM", "--", &format!("-{pgid}")]).status();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `cyg dev` brings up only the game server (no client dev server), then rebuilds on a source edit.
#[cfg(unix)]
#[test]
#[ignore = "slow: builds cyg-server, binds fixed ports 18280/13280"]
fn dev_serves_server_and_reloads() {
    let t = tempfile::tempdir().unwrap();
    let p = scaffold(t.path(), "live", "basic");
    let log = std::fs::File::create(t.path().join("dev.log")).unwrap();
    use std::os::unix::process::CommandExt;
    let child = cyg()
        .process_group(0)
        .args(["dev", "--port", "18280", "--web-port", "13280", "--dir"])
        .arg(&p)
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let _guard = Kill(child);
    let log_text = || std::fs::read_to_string(t.path().join("dev.log")).unwrap_or_default();
    assert!(wait_port(13280, Duration::from_secs(300)), "server never listened:\n{}", log_text());
    assert!(log_text().contains("http://localhost:13280"), "prints the server URL:\n{}", log_text());
    assert!(log_text().contains("npm run dev") && log_text().contains("http://localhost:5173"), "prints how to open the game:\n{}", log_text());
    assert!(!log_text().contains("VITE") && !log_text().contains("added "), "dev must not run npm / vite itself:\n{}", log_text());

    let lib = p.join("src/lib.rs");
    let src = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(&lib, format!("{src}\n// edited\n")).unwrap();
    let end = Instant::now() + Duration::from_secs(120);
    while !log_text().contains("cyg: reloaded") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(log_text().contains("cyg: reloaded"), "no hot reload:\n{}", log_text());
    // a broken edit keeps the old server and reports the failure
    std::fs::write(&lib, format!("{src}\nfn broken( {{\n")).unwrap();
    let end = Instant::now() + Duration::from_secs(120);
    while !log_text().contains("build failed") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(log_text().contains("build failed, keeping the running server"), "{}", log_text());
    assert!(wait_port(13280, Duration::from_secs(5)), "server must survive a failed rebuild");
}

/// A SIGTERM / SIGINT sent to `cyg` alone (not its process group) must stop its `cyg-server` child too.
#[cfg(unix)]
#[test]
#[ignore = "slow: builds cyg-server, binds fixed ports 18281/13281"]
fn dev_stops_cyg_server_when_cyg_gets_a_signal() {
    use std::os::unix::process::CommandExt;
    for (sig, port) in [("-TERM", 13281u16), ("-INT", 13282u16)] {
        let t = tempfile::tempdir().unwrap();
        let p = scaffold(t.path(), "sig", "basic");
        let log = std::fs::File::create(t.path().join("dev.log")).unwrap();
        let child = cyg()
            .process_group(0)
            .args(["dev", "--port", &(port + 5000).to_string(), "--web-port", &port.to_string(), "--dir"])
            .arg(&p)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let mut guard = Kill(child);
        let log_text = || std::fs::read_to_string(t.path().join("dev.log")).unwrap_or_default();
        assert!(wait_port(port, Duration::from_secs(300)), "server never listened:\n{}", log_text());
        // the signal goes to `cyg` only
        ok(Command::new("kill").args([sig, &guard.0.id().to_string()]).output().unwrap(), "kill");
        let end = Instant::now() + Duration::from_secs(10);
        while guard.0.try_wait().unwrap().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(guard.0.try_wait().unwrap().is_some(), "cyg did not exit on {sig}:\n{}", log_text());
        let end = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("localhost", port)).is_ok() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(TcpStream::connect(("localhost", port)).is_err(), "cyg-server still holds port {port} after {sig}:\n{}", log_text());
    }
}

/// `cyg doctor` with a PATH that has no Rust toolchain fails and says what to install.
#[test]
fn doctor_with_a_wrong_path_fails_and_names_the_fix() {
    let t = tempfile::tempdir().unwrap();
    let out = cyg().arg("doctor").current_dir(t.path()).env("PATH", t.path()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("FAIL  rust") && text.contains("rustc and cargo not found on PATH") && text.contains("https://rustup.rs"), "{text}");
    assert!(text.contains(env!("CARGO_BIN_EXE_cyg")) && text.contains("version 0.1.0"), "{text}");
}

/// A `cyg-server` on PATH that is older than `cyg` (or reports another version) is a problem; a fresh matching one is not.
#[cfg(unix)]
#[test]
fn doctor_flags_a_stale_or_mismatched_cyg_server() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    // `cyg` outside the checkout's target dir, so the server is looked up on PATH
    let bin = t.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_cyg"), bin.join("cyg")).unwrap();
    let srv = t.path().join("srv");
    std::fs::create_dir_all(&srv).unwrap();
    let fake = |version: &str| {
        std::fs::write(srv.join("cyg-server"), format!("#!/bin/sh\necho 'cyg-server {version}'\n")).unwrap();
        std::fs::set_permissions(srv.join("cyg-server"), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let doctor = || {
        let out = Command::new(bin.join("cyg")).arg("doctor").current_dir(t.path()).env("PATH", format!("{}:/usr/bin:/bin", srv.display())).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let version = env!("CARGO_PKG_VERSION");
    // another version
    fake("9.9.9");
    let (okay, text) = doctor();
    assert!(!okay && text.contains("does NOT match cyg") && text.contains("cargo install --path"), "{text}");
    // the right version but built long before cyg
    fake(version);
    let old = std::time::SystemTime::now() - Duration::from_secs(86_400 * 30);
    std::fs::File::options().write(true).open(srv.join("cyg-server")).unwrap().set_modified(old).unwrap();
    let (okay, text) = doctor();
    assert!(!okay && text.contains("is older than this `cyg`"), "{text}");
    // fresh and matching
    std::fs::File::options().write(true).open(srv.join("cyg-server")).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
    let (_, text) = doctor();
    assert!(text.contains(&format!("matches cyg {version}")), "{text}");
}
