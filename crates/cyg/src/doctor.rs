//! `cyg doctor`: what this `cyg` will run and use, and what is wrong with it. It changes nothing; it exits non-zero
//! when something it found would make `cyg dev` / `cyg build` fail or run old code.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};

use crate::cli::DoctorArgs;
use crate::config::Project;
use crate::server::Plan;
use crate::{ports, server, stale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    /// Worth knowing, does not fail the command.
    Warn,
    /// Will break `cyg dev` / `cyg build` or run old code: exit status 1.
    Problem,
}

/// One line of the report, with the command that fixes it when it is not `Ok`.
#[derive(Debug, Clone)]
pub struct Item {
    pub level: Level,
    pub what: &'static str,
    pub text: String,
    pub fix: Option<String>,
}

fn item(level: Level, what: &'static str, text: impl Into<String>, fix: Option<&str>) -> Item {
    Item { level, what, text: text.into(), fix: fix.map(str::to_string) }
}

/// First line of `program args`' stdout (or stderr), `None` when it cannot run.
fn first_line(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    let text = if out.stdout.is_empty() { out.stderr } else { out.stdout };
    out.status.success().then(|| String::from_utf8_lossy(&text).lines().next().unwrap_or("").trim().to_string())
}

/// The version a `cyg-server --version` line reports (`cyg-server 0.1.0` -> `0.1.0`).
pub fn parse_version(line: &str) -> Option<&str> {
    line.split_whitespace().nth(1).filter(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit()))
}

/// Judge the `cyg-server` this `cyg` would run. `bin_version`: what it printed for `--version` (`None`: it printed
/// nothing usable, an old binary); `older_than_cyg`: it was built before this `cyg` and is not its sibling.
pub fn judge_server(bin: &Path, bin_version: Option<&str>, cyg_version: &str, older_than_cyg: bool) -> Item {
    let shown = format!("{} (version {})", bin.display(), bin_version.unwrap_or("unknown"));
    match (bin_version, older_than_cyg) {
        (Some(v), false) if v == cyg_version => item(Level::Ok, "cyg-server", format!("{shown}, matches cyg {cyg_version}"), None),
        (Some(v), _) if v != cyg_version => item(
            Level::Problem,
            "cyg-server",
            format!("{shown} does NOT match cyg {cyg_version}"),
            Some("rebuild both from one checkout: `cargo install --path <cyg-server checkout>` and `cargo install --path <checkout>/crates/cyg`"),
        ),
        (None, _) => item(
            Level::Problem,
            "cyg-server",
            format!("{shown}: too old to report a version, it predates this `cyg`"),
            Some("`cargo install --path <cyg-server checkout>` (or `cargo build -p cyg-server` and run cyg from that target dir)"),
        ),
        _ => item(
            Level::Problem,
            "cyg-server",
            format!("{shown} is older than this `cyg` (same version number, older build)"),
            Some("`cargo install --path <cyg-server checkout>`, or put the fresh cyg-server next to `cyg`"),
        ),
    }
}

fn server_item(cyg_version: &str) -> Vec<Item> {
    match server::plan() {
        Plan::Missing => vec![item(
            Level::Problem,
            "cyg-server",
            "none found next to `cyg` or on PATH",
            Some("`cargo install --path <cyg-server checkout>` (then `cyg dev` finds it on PATH)"),
        )],
        Plan::Build { repo, built } => {
            let mut v = vec![item(
                Level::Ok,
                "cyg-server",
                format!("will be built from {} on `cyg dev` (this `cyg` runs from its target dir)", repo.display()),
                None,
            )];
            if let Some(b) = built {
                v.push(item(Level::Ok, "cyg-server", format!("last build: {}", server::describe(&b)), None));
            }
            v
        }
        Plan::Sibling(p) | Plan::OnPath(p) => {
            let version = first_line(&p, &["--version"]).and_then(|l| parse_version(&l).map(str::to_string));
            vec![judge_server(&p, version.as_deref(), cyg_version, server::older_than_cyg(&p))]
        }
    }
}

fn toolchain_items(dir: &Path, need_node: bool) -> Vec<Item> {
    let mut v = Vec::new();
    match (first_line("rustc", &["--version"]), first_line("cargo", &["--version"])) {
        (Some(r), Some(c)) => v.push(item(Level::Ok, "rust", format!("{r}; {c}"), None)),
        (r, c) => {
            let missing = [("rustc", r.is_none()), ("cargo", c.is_none())].iter().filter(|(_, m)| *m).map(|(n, _)| *n).collect::<Vec<_>>().join(" and ");
            v.push(item(Level::Problem, "rust", format!("{missing} not found on PATH"), Some("install Rust from https://rustup.rs, then rerun `cyg doctor`")));
        }
    }
    match crate::builder::wasm_target_installed(dir) {
        Some(true) => v.push(item(Level::Ok, "rust", format!("target {} installed", crate::builder::WASM_TARGET), None)),
        Some(false) => v.push(item(
            Level::Problem,
            "rust",
            format!("target {} is not installed", crate::builder::WASM_TARGET),
            Some(&format!("rustup target add {}", crate::builder::WASM_TARGET)),
        )),
        None => {}
    }
    match (first_line("node", &["--version"]), first_line("npm", &["--version"])) {
        (Some(n), Some(npm)) => v.push(item(Level::Ok, "node", format!("{n}; npm {npm}"), None)),
        _ => v.push(item(
            if need_node { Level::Problem } else { Level::Warn },
            "node",
            "node or npm not found on PATH",
            Some("install Node.js from https://nodejs.org (only the client needs it; `cyg build --no-client` does not)"),
        )),
    }
    v
}

fn port_items(p: Option<&Project>) -> Vec<Item> {
    let (udp, web) = match p {
        Some(p) => (
            (p.config_port("port").unwrap_or(ports::DEFAULT_UDP_PORT), p.config_port("port").is_some()),
            (p.web_port(), p.config_port("web_port").is_some()),
        ),
        None => ((ports::DEFAULT_UDP_PORT, false), (ports::DEFAULT_WEB_PORT, false)),
    };
    match ports::resolve(udp, web) {
        Ok((udp, web)) => {
            let line = |name: &str, c: &ports::Chosen, want: u16| match c.moved_from {
                Some(_) => format!("{name} {want} is busy: `cyg dev` would use {} instead", c.port),
                None => format!("{name} {} is free", c.port),
            };
            let moved = udp.moved_from.is_some() || web.moved_from.is_some();
            vec![item(
                if moved { Level::Warn } else { Level::Ok },
                "ports",
                format!("{}; {}", line("web (TCP)", &web, web.moved_from.unwrap_or(web.port)), line("game (UDP)", &udp, udp.moved_from.unwrap_or(udp.port))),
                None,
            )]
        }
        Err(e) => vec![item(Level::Problem, "ports", format!("{e:#}"), None)],
    }
}

fn generated_items(p: &Project) -> Vec<Item> {
    let stale = stale::check(p);
    if stale.is_empty() {
        return vec![item(Level::Ok, "generated", "cyg.gen.ts and game.predict.wasm are current", None)];
    }
    stale.iter().map(|s| item(Level::Warn, "generated", s.message(&p.root, false).trim_start_matches("cyg: warning: ").to_string(), None)).collect()
}

/// The whole report for the project at `dir` (or the defaults when `dir` is in no project).
pub fn report(dir: &Path) -> Vec<Item> {
    let cyg_version = env!("CARGO_PKG_VERSION");
    let me = std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_else(|_| "unknown".into());
    let mut v = vec![item(Level::Ok, "cyg", format!("{me} (version {cyg_version})"), None)];
    v.extend(server_item(cyg_version));
    let project = match Project::discover(dir) {
        Ok(p) => Some(p),
        Err(e) => {
            let not_a_project = crate::config::find_config(dir).is_err();
            v.push(if not_a_project {
                item(Level::Warn, "project", format!("{} is in no cyg project (checking the default ports)", dir.display()), Some("`cyg new <name>`, or `--dir <project>`"))
            } else {
                item(Level::Problem, "project", format!("{e:#}"), None)
            });
            None
        }
    };
    let work_dir = project.as_ref().map(|p| p.room.dir.clone()).unwrap_or_else(|| dir.to_path_buf());
    v.extend(toolchain_items(&work_dir, project.as_ref().is_some_and(|p| p.client.is_some())));
    if let Some(p) = &project {
        v.push(item(Level::Ok, "project", format!("{} ({})", p.name, p.root.display()), None));
    }
    v.extend(port_items(project.as_ref()));
    if let Some(p) = &project {
        v.extend(generated_items(p));
    }
    v
}

/// Print the report; the number of problems.
pub fn print(items: &[Item]) -> usize {
    for i in items {
        let tag = match i.level {
            Level::Ok => "ok  ",
            Level::Warn => "warn",
            Level::Problem => "FAIL",
        };
        println!("{tag}  {:<10} {}", i.what, i.text);
        if let Some(f) = &i.fix {
            println!("      fix: {f}");
        }
    }
    items.iter().filter(|i| i.level == Level::Problem).count()
}

pub fn run(a: &DoctorArgs) -> Result<()> {
    let dir: PathBuf = a.dir.clone();
    let items = report(&dir);
    let n = print(&items);
    let warnings = items.iter().filter(|i| i.level == Level::Warn).count();
    if n > 0 {
        bail!("cyg doctor found {n} problem{}; fix the lines marked FAIL above", if n == 1 { "" } else { "s" });
    }
    println!("\nno problems found{}", if warnings > 0 { format!(" ({warnings} warning{})", if warnings == 1 { "" } else { "s" }) } else { String::new() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_lines_parse() {
        assert_eq!(parse_version("cyg-server 0.1.0"), Some("0.1.0"));
        assert_eq!(parse_version("error: unexpected argument"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn a_server_is_judged_by_version_and_age() {
        let bin = Path::new("/usr/bin/cyg-server");
        let ok = judge_server(bin, Some("0.1.0"), "0.1.0", false);
        assert_eq!(ok.level, Level::Ok);
        assert!(ok.text.contains("/usr/bin/cyg-server") && ok.text.contains("matches cyg 0.1.0"), "{}", ok.text);
        let other = judge_server(bin, Some("0.2.0"), "0.1.0", false);
        assert!(other.level == Level::Problem && other.text.contains("does NOT match") && other.fix.is_some());
        let old = judge_server(bin, None, "0.1.0", false);
        assert!(old.level == Level::Problem && old.text.contains("too old to report a version"));
        let stale = judge_server(bin, Some("0.1.0"), "0.1.0", true);
        assert!(stale.level == Level::Problem && stale.text.contains("older than this `cyg`") && stale.fix.unwrap().contains("cargo install"));
    }

    #[test]
    fn outside_a_project_the_report_still_names_cyg_and_the_default_ports() {
        let t = tempfile::tempdir().unwrap();
        let r = report(t.path());
        assert!(r.iter().any(|i| i.what == "cyg" && i.text.contains(env!("CARGO_PKG_VERSION"))));
        assert!(r.iter().any(|i| i.what == "project" && i.level == Level::Warn && i.text.contains("no cyg project")));
        assert!(r.iter().any(|i| i.what == "ports"));
        assert!(!r.iter().any(|i| i.what == "generated"));
    }
}
