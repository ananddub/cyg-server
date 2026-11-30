//! Building: wasm guests, the client bundle and the `cyg build` output folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::cli::BuildArgs;
use crate::config::{CrateInfo, Project};

pub const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// Run `cmd` with inherited stdio; a failure names the command.
pub fn run_checked(cmd: &mut Command) -> Result<()> {
    let desc = format!("{cmd:?}");
    let status = cmd.status().with_context(|| format!("failed to spawn {desc}"))?;
    if !status.success() {
        bail!("{desc} exited with {status}");
    }
    Ok(())
}

/// The Cargo target directory of the workspace/package owning `manifest`.
pub fn target_dir(manifest: &Path) -> Result<PathBuf> {
    let out = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1", "--manifest-path"])
        .arg(manifest)
        .output()
        .context("failed to run `cargo metadata`")?;
    if !out.status.success() {
        bail!("cargo metadata failed:\n{}", String::from_utf8_lossy(&out.stderr));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    v["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .context("cargo metadata has no target_directory")
}

/// Release-build `krate` for `wasm32-unknown-unknown`; returns the `.wasm` path.
pub fn build_wasm(krate: &CrateInfo) -> Result<PathBuf> {
    eprintln!("cyg: building {} ({WASM_TARGET}, release)", krate.package);
    run_checked(
        Command::new("cargo")
            .args(["build", "--release", "--target", WASM_TARGET, "--manifest-path"])
            .arg(&krate.manifest),
    )?;
    let wasm = target_dir(&krate.manifest)?
        .join(WASM_TARGET)
        .join("release")
        .join(krate.wasm_file_name());
    if !wasm.is_file() {
        bail!(
            "{} was not produced; is `crate-type = [\"cdylib\"]` set in {}?",
            wasm.display(),
            krate.manifest.display()
        );
    }
    Ok(wasm)
}

/// Build the room (and the predict wasm when configured). Returns `(room.wasm, predict.wasm)`.
pub fn build_wasms(p: &Project) -> Result<(PathBuf, Option<PathBuf>)> {
    let room = build_wasm(&p.room)?;
    let predict = p.predict.as_ref().map(build_wasm).transpose()?;
    Ok((room, predict))
}

/// Copy the predict wasm to `client/public/` (served as `/<name>.wasm`).
pub fn publish_predict(p: &Project, predict_wasm: &Path) -> Result<Option<PathBuf>> {
    let (Some(client), Some(krate)) = (&p.client, &p.predict) else { return Ok(None) };
    let public = client.join("public");
    std::fs::create_dir_all(&public)?;
    let dst = public.join(krate.wasm_file_name());
    std::fs::copy(predict_wasm, &dst)
        .with_context(|| format!("copying predict wasm to {}", dst.display()))?;
    Ok(Some(dst))
}

/// `npm install` (or `npm ci` with a lockfile) when `node_modules` is missing.
pub fn ensure_client_deps(client: &Path) -> Result<()> {
    if client.join("node_modules").is_dir() {
        return Ok(());
    }
    let sub = if client.join("package-lock.json").is_file() { "ci" } else { "install" };
    eprintln!("cyg: npm {sub} in {}", client.display());
    run_checked(Command::new("npm").arg(sub).current_dir(client))
}

/// Build the client for production; returns its output directory (`dist`).
pub fn build_client(client: &Path) -> Result<PathBuf> {
    ensure_client_deps(client)?;
    eprintln!("cyg: building client in {}", client.display());
    run_checked(Command::new("npm").args(["run", "build"]).current_dir(client))?;
    let dist = client.join("dist");
    if !dist.is_dir() {
        bail!("client build produced no {}", dist.display());
    }
    Ok(dist)
}

pub fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

/// Rewrite `cyg.toml` for the output folder: `wasm_module` points at the sibling `room.wasm`
/// and the `[cli]` table (a dev-time concern) is dropped.
pub fn deploy_config(p: &Project) -> Result<String> {
    let mut cfg = p.config.clone();
    if let Some(t) = cfg.as_table_mut() {
        t.remove("cli");
        t.insert("wasm_module".into(), toml::Value::String("room.wasm".into()));
    }
    Ok(toml::to_string_pretty(&cfg)?)
}

/// `cyg build`: `<out>/{room.wasm, predict.wasm?, cyg.toml, client/}`.
pub fn build_project(a: &BuildArgs) -> Result<PathBuf> {
    let p = Project::discover(&a.dir)?;
    let out = match &a.out {
        Some(o) if o.is_absolute() => o.clone(),
        Some(o) => std::env::current_dir()?.join(o),
        None => p.root.join("dist"),
    };
    let (room, predict) = build_wasms(&p)?;
    if let Some(pw) = &predict {
        publish_predict(&p, pw)?;
    }
    crate::dts::generate(&p)?;
    let dist = match (&p.client, a.no_client) {
        (Some(c), false) => Some(build_client(c)?),
        _ => None,
    };

    std::fs::create_dir_all(&out)?;
    std::fs::copy(&room, out.join("room.wasm"))?;
    if let Some(pw) = &predict {
        std::fs::copy(pw, out.join("predict.wasm"))?;
    }
    std::fs::write(out.join("cyg.toml"), deploy_config(&p)?)?;
    if let Some(d) = dist {
        let dst = out.join("client");
        if dst.exists() {
            std::fs::remove_dir_all(&dst)?;
        }
        copy_dir(&d, &dst)?;
    }
    Ok(out)
}
