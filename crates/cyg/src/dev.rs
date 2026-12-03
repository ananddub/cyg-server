//! `cyg dev`: build, serve, watch. Backend only: it never starts a client dev server.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::cli::DevArgs;
use crate::config::Project;
use crate::{dts, ports, server, watch};

/// A child process that is killed when dropped.
struct Proc {
    name: &'static str,
    child: Child,
}

impl Proc {
    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Arguments handed to `cyg-server` (pure; unit-tested). `wasm` is passed (`--wasm`) only for
/// the multi-crate layout; single-crate projects rely on `cyg-server` reading `wasm_module`
/// from the config.
pub fn server_args(config: &Path, wasm: Option<&Path>, port: Option<u16>, web_port: u16) -> Vec<String> {
    let mut v = vec!["--config".into(), config.display().to_string()];
    if let Some(w) = wasm {
        v.push("--wasm".into());
        v.push(w.display().to_string());
    }
    v.push("--web-port".into());
    v.push(web_port.to_string());
    if let Some(p) = port {
        v.push("--port".into());
        v.push(p.to_string());
    }
    v
}

/// What the client sees as its server.
pub fn server_url(web_port: u16) -> String {
    format!("http://localhost:{web_port}")
}

/// The port `npm run dev` (Vite) serves the browser client on.
pub const CLIENT_URL: &str = "http://localhost:5173";

/// What to do after `cyg new`: the game server has no page of its own (`GET /` is 404; it serves `/matchmake`, `/ws`
/// and `/health`), the page is the Vite client in `client/`, which proxies to the server.
pub fn next_steps_after_new(dir: &Path, client: bool) -> String {
    let mut s = format!("next:\n  cd {}\n  cyg dev                                   # the game server (terminal 1)\n", dir.display());
    if client {
        s.push_str(&format!("  cd client && npm install && npm run dev   # the browser client (terminal 2), then open {CLIENT_URL}\n"));
    }
    s
}

/// The `cyg dev` banner: what runs where and how to open the game (same steps as `cyg new` printed).
pub fn dev_banner(name: &str, web_port: u16, client: Option<&Path>) -> String {
    let mut s = format!("\n  {name}  ->  game server {} (API only: /matchmake, /ws, /health; `/` is not a page)\n", server_url(web_port));
    match client {
        Some(dir) => s.push_str(&format!(
            "\n  to play, in a second terminal:\n    cd {}\n    npm install      # first time only\n    npm run dev      # then open {CLIENT_URL}\n",
            dir.display()
        )),
        None => s.push_str("\n  (no client/ directory: connect your own client to the server above)\n"),
    }
    s
}

/// Set by SIGINT / SIGTERM sent to `cyg` itself (a terminal's Ctrl-C reaches the whole process group, a `kill` does not).
fn stop_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        if let Err(e) = signal_hook::flag::register(sig, flag.clone()) {
            eprintln!("cyg: warning: cannot watch signal {sig}: {e}");
        }
    }
    flag
}

/// Sleep up to `total`, waking early when `stop` is set. Returns whether it is set.
fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) -> bool {
    let end = Instant::now() + total;
    while Instant::now() < end {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    stop.load(Ordering::Relaxed)
}

fn spawn_server(bin: &Path, p: &Project, room: &Path, port: Option<u16>, web_port: u16) -> Result<Proc> {
    let child = Command::new(bin)
        .args(server_args(&p.config_path, (!p.is_single()).then_some(room), port, web_port))
        .current_dir(&p.root)
        .spawn()
        .with_context(|| format!("starting {}", bin.display()))?;
    Ok(Proc { name: "cyg-server", child })
}

/// Rebuild everything the sources feed: wasms, predict copy, generated types.
fn rebuild(p: &Project) -> Result<PathBuf> {
    let (room, predict) = crate::builder::build_wasms(p)?;
    if let Some(pw) = &predict {
        crate::builder::publish_predict(p, pw)?;
    }
    if let Err(e) = dts::generate(p) {
        eprintln!("cyg: warning: type generation failed, the generated client is out of date: {e:#}");
    }
    Ok(room)
}

/// The ports `cyg dev` runs the server on. A port set with a flag or in `cyg.toml` is used as is (busy: an error naming
/// the holder); a default that is busy is replaced by the next free port, and the change is printed.
fn resolve_ports(a: &DevArgs, p: &Project) -> Result<(ports::Chosen, ports::Chosen)> {
    let udp = (a.port.or(p.config_port("port")).unwrap_or(ports::DEFAULT_UDP_PORT), a.port.is_some() || p.config_port("port").is_some());
    let web = (a.web_port.unwrap_or_else(|| p.web_port()), a.web_port.is_some() || p.config_port("web_port").is_some());
    let (udp, web) = ports::resolve(udp, web)?;
    if let Some(n) = ports::moved_notice(true, &web) {
        eprintln!("{n}");
    }
    if let Some(n) = ports::moved_notice(false, &udp) {
        eprintln!("{n}");
    }
    Ok((udp, web))
}

/// `<project>/.cyg/dev.json`: the web port and pid of the running `cyg dev`, so the Vite client's proxy follows a
/// port `cyg dev` had to move. Removed when `cyg dev` exits.
struct DevFile(PathBuf);

impl DevFile {
    fn write(root: &Path, web_port: u16) -> Option<Self> {
        let path = root.join(".cyg/dev.json");
        std::fs::create_dir_all(path.parent()?).ok()?;
        std::fs::write(&path, format!("{{\"web_port\":{web_port},\"pid\":{}}}\n", std::process::id())).ok()?;
        Some(Self(path))
    }
}

impl Drop for DevFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn run(a: &DevArgs) -> Result<()> {
    let stop = stop_flag();
    let p = Project::discover(&a.dir)?;
    let (udp, web) = resolve_ports(a, &p)?;
    let (port, web_port) = (Some(udp.port), web.port);
    let _dev_file = DevFile::write(&p.root, web_port);
    crate::stale::warn(&p, true);
    let mut room = match rebuild(&p) {
        Ok(r) => r,
        Err(e) => {
            crate::stale::warn(&p, false);
            return Err(e);
        }
    };
    crate::stale::warn(&p, false);
    let bin = server::locate()?;
    eprintln!("cyg: using {}", server::describe(&bin));
    let mut srv = spawn_server(&bin, &p, &room, port, web_port)?;

    print!("{}", dev_banner(&p.name, web_port, p.client.as_deref()));
    println!("\n  watching {} for changes, Ctrl-C to quit\n", p.root.display());

    let roots = [p.root.clone()];
    let mut snap = watch::scan(&roots);
    loop {
        if sleep_unless_stopped(&stop, Duration::from_millis(400)) {
            eprintln!("cyg: signal received, stopping {}", srv.name);
            srv.stop();
            return Ok(());
        }
        if let Some(status) = srv.child.try_wait()? {
            bail!("{} exited ({status})", srv.name);
        }
        let now = watch::scan(&roots);
        let changed = watch::changed(&snap, &now);
        if changed.is_empty() {
            continue;
        }
        // let an editor finish writing, then take the newest picture
        std::thread::sleep(Duration::from_millis(150));
        snap = watch::scan(&roots);
        let first = changed[0].strip_prefix(&p.root).unwrap_or(&changed[0]);
        eprintln!("cyg: {} changed ({} file(s)); rebuilding", first.display(), changed.len());
        let rebuilt = rebuild(&p);
        if stop.load(Ordering::Relaxed) {
            eprintln!("cyg: signal received, stopping {}", srv.name);
            srv.stop();
            return Ok(());
        }
        match rebuilt {
            Ok(new_room) => {
                room = new_room;
                srv.stop();
                srv = spawn_server(&bin, &p, &room, port, web_port)?;
                eprintln!("cyg: reloaded");
            }
            Err(e) => {
                eprintln!("cyg: build failed, keeping the running server: {e:#}");
                crate::stale::warn(&p, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_args_wire_config_wasm_and_ports() {
        let a = server_args(Path::new("/p/cyg.toml"), Some(Path::new("/t/room.wasm")), None, 3100);
        assert_eq!(a, ["--config", "/p/cyg.toml", "--wasm", "/t/room.wasm", "--web-port", "3100"]);
        let a = server_args(Path::new("c"), None, Some(9000), 1);
        assert_eq!(a, ["--config", "c", "--web-port", "1", "--port", "9000"]);
    }

    #[test]
    fn next_steps_name_the_client_and_its_url() {
        let n = next_steps_after_new(Path::new("/w/duel"), true);
        assert!(n.contains("cd /w/duel") && n.contains("cyg dev") && n.contains("cd client && npm install && npm run dev"), "{n}");
        assert!(n.contains("http://localhost:5173"), "{n}");
        assert!(!next_steps_after_new(Path::new("/w/duel"), false).contains("npm"));
        let b = dev_banner("duel", 3100, Some(Path::new("/w/duel/client")));
        assert!(b.contains("http://localhost:3100") && b.contains("cd /w/duel/client") && b.contains("npm run dev") && b.contains("http://localhost:5173"), "{b}");
        assert!(dev_banner("duel", 3100, None).contains("no client/"));
    }

    #[test]
    fn server_url_uses_the_web_port() {
        assert_eq!(server_url(3100), "http://localhost:3100");
    }
}
