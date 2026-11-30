//! Locating the `cyg-server` binary.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};

use crate::builder::run_checked;

/// The cyg-server workspace this CLI was compiled from (when it still exists).
pub fn source_repo() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?.to_path_buf();
    root.join("src/main.rs").is_file().then_some(root)
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "cyg-server.exe" } else { "cyg-server" }
}

/// Candidate paths without side effects: next to `cyg`, then `PATH`.
pub fn find_installed() -> Option<PathBuf> {
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            let p = dir.join(exe_name());
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(exe_name())).find(|p| p.is_file())
}

/// Find `cyg-server`, building it from the source checkout when it isn't installed.
pub fn locate() -> Result<PathBuf> {
    if let Some(p) = find_installed() {
        return Ok(p);
    }
    let Some(repo) = source_repo() else {
        bail!("cyg-server not found next to `cyg` or on PATH (install it with `cargo install --path <cyg-server>`)");
    };
    eprintln!("cyg: building cyg-server");
    run_checked(Command::new("cargo").args(["build", "-p", "cyg-server", "--manifest-path"]).arg(repo.join("Cargo.toml")))?;
    let target = crate::builder::target_dir(&repo.join("Cargo.toml"))?;
    Ok(target.join("debug").join(exe_name()))
}
