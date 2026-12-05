//! Locating the `cyg-server` binary.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};


/// The cyg-server workspace this CLI was compiled from (when it still exists).
pub fn source_repo() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?.to_path_buf();
    root.join("src/main.rs").is_file().then_some(root)
}

/// The SDK sources a release archive ships (`sdk/`, laid out like a checkout: `Cargo.toml`, `crates/<name>`).
/// Looked for next to the binary (`<dir>/sdk`, an unpacked archive) and in `<dir>/../share/cyg/sdk` (what `install.sh` writes).
pub fn bundled_sdk() -> Option<PathBuf> {
    bundled_sdk_for(&std::env::current_exe().ok()?)
}

pub(crate) fn bundled_sdk_for(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    [dir.join("sdk"), dir.join("../share/cyg/sdk")]
        .into_iter()
        .find(|c| c.join("crates/engine-sdk/Cargo.toml").is_file())
        .and_then(|c| c.canonicalize().ok())
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "cyg-server.exe" } else { "cyg-server" }
}

/// The sibling of the running `cyg` (an installed pair, or both in the same `target/` dir).
fn sibling() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let p = me.parent()?.join(exe_name());
    p.is_file().then_some(p)
}

/// Is the running `cyg` one built inside the source checkout (`<repo>/target/<profile>/cyg`)?
fn running_from_repo_target(repo: &Path) -> bool {
    std::env::current_exe().is_ok_and(|me| me.starts_with(repo.join("target")))
}

/// `PATH` entry (what `cargo install` leaves behind: may be older than this `cyg`).
fn on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(exe_name())).find(|p| p.is_file())
}

/// Candidate paths without side effects: next to `cyg`, then `PATH`.
pub fn find_installed() -> Option<PathBuf> {
    sibling().or_else(on_path)
}

/// `path (modified <age> ago)`, for the line `cyg dev` prints so a stale binary is visible.
pub fn describe(bin: &Path) -> String {
    let age = std::fs::metadata(bin)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|d| {
            let s = d.as_secs();
            if s >= 86_400 { format!("{} d", s / 86_400) } else if s >= 3600 { format!("{} h", s / 3600) } else { format!("{} min", s / 60) }
        });
    let mut out = format!("cyg-server {}", bin.display());
    if let Some(a) = age {
        out.push_str(&format!(" (modified {a} ago)"));
    }
    if let (Ok(me), Ok(b)) = (std::env::current_exe().and_then(std::fs::metadata), std::fs::metadata(bin)) {
        if let (Ok(m), Ok(t)) = (me.modified(), b.modified()) {
            if older_than_cyg_times(t, m) && sibling().as_deref() != Some(bin) {
                out.push_str("; WARNING: older than this `cyg`, run `cargo build -p cyg-server` or `cargo install --path .`");
            }
        }
    }
    out
}

/// Find `cyg-server`: the one next to `cyg`; else, when `cyg` was built in the source checkout, a build from that
/// checkout (a `cyg-server` left on `PATH` by an old install would otherwise run stale code); else `PATH`.
pub fn locate() -> Result<PathBuf> {
    if let Some(p) = sibling() {
        return Ok(p);
    }
    let repo = source_repo();
    if let Some(repo) = repo.as_ref().filter(|r| running_from_repo_target(r)) {
        return build_from(repo);
    }
    if let Some(p) = on_path() {
        return Ok(p);
    }
    let Some(repo) = repo else {
        bail!("{}", not_found_message());
    };
    build_from(&repo)
}

fn older_than_cyg_times(server: std::time::SystemTime, cyg: std::time::SystemTime) -> bool {
    server < cyg
}

/// Was `bin` built before the running `cyg`, without being its sibling (an installed pair is built together)?
pub fn older_than_cyg(bin: &Path) -> bool {
    let (Ok(me), Ok(b)) = (std::env::current_exe().and_then(std::fs::metadata), std::fs::metadata(bin)) else { return false };
    let (Ok(m), Ok(t)) = (me.modified(), b.modified()) else { return false };
    older_than_cyg_times(t, m) && sibling().as_deref() != Some(bin)
}

/// What `locate` would do, without building or starting anything (for `cyg doctor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// The `cyg-server` next to `cyg`.
    Sibling(PathBuf),
    /// `cyg` runs from the checkout's `target/`: `cyg dev` builds `cyg-server` from there; `built` is the existing result.
    Build { repo: PathBuf, built: Option<PathBuf> },
    /// The `cyg-server` found on `PATH`.
    OnPath(PathBuf),
    /// None of the above.
    Missing,
}

pub fn plan() -> Plan {
    if let Some(p) = sibling() {
        return Plan::Sibling(p);
    }
    let repo = source_repo();
    if let Some(repo) = repo.filter(|r| running_from_repo_target(r)) {
        let built = crate::builder::target_dir(&repo.join("Cargo.toml")).ok().map(|t| t.join("debug").join(exe_name())).filter(|p| p.is_file());
        return Plan::Build { repo, built };
    }
    on_path().map_or(Plan::Missing, Plan::OnPath)
}

/// What to say when no `cyg-server` can be found or built.
pub fn not_found_message() -> String {
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.display().to_string())).unwrap_or_default();
    format!(
        "cyg-server was not found next to `cyg` ({dir}) or on PATH, and the source checkout `cyg` was built from is gone. Install it from a cyg-server checkout: `cargo install --path <checkout>` (then `cyg dev` finds it on PATH), or put a cyg-server binary in {dir}."
    )
}

fn build_from(repo: &Path) -> Result<PathBuf> {
    eprintln!("cyg: building cyg-server from {}", repo.display());
    crate::builder::run_cargo_quiet_deps(Command::new("cargo").args(["build", "-p", "cyg-server", "--manifest-path"]).arg(repo.join("Cargo.toml")), None, "Build it yourself with `cargo build -p cyg-server` in that checkout, or install it: `cargo install --path <checkout>`.").map(drop)?;
    let target = crate::builder::target_dir(&repo.join("Cargo.toml"))?;
    Ok(target.join("debug").join(exe_name()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bundled_sdk_is_found_next_to_the_binary_or_in_share() {
        let t = tempfile::tempdir().unwrap();
        let mk = |sdk: &std::path::Path| {
            std::fs::create_dir_all(sdk.join("crates/engine-sdk")).unwrap();
            std::fs::write(sdk.join("crates/engine-sdk/Cargo.toml"), "").unwrap();
        };
        // an unpacked archive: <archive>/cyg + <archive>/sdk
        let arch = t.path().join("cyg-x86_64-unknown-linux-gnu");
        mk(&arch.join("sdk"));
        assert_eq!(super::bundled_sdk_for(&arch.join("cyg")), Some(arch.join("sdk").canonicalize().unwrap()));
        // an install.sh layout: <prefix>/bin/cyg + <prefix>/share/cyg/sdk
        let prefix = t.path().join("prefix");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        mk(&prefix.join("share/cyg/sdk"));
        assert_eq!(super::bundled_sdk_for(&prefix.join("bin/cyg")), Some(prefix.join("share/cyg/sdk").canonicalize().unwrap()));
        // neither: nothing
        let bare = t.path().join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(super::bundled_sdk_for(&bare.join("cyg")), None);
    }

    #[test]
    fn not_found_message_names_where_it_looked_and_the_install_command() {
        let m = super::not_found_message();
        assert!(m.contains("cyg-server was not found next to `cyg`") && m.contains("on PATH") && m.contains("cargo install --path <checkout>"), "{m}");
    }
}
