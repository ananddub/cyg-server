//! Building: wasm guests, the client bundle and the `cyg build` output folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::cli::BuildArgs;
use crate::config::{CrateInfo, Project};

pub const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// `program arg arg`, for messages.
pub fn cmd_line(cmd: &Command) -> String {
    std::iter::once(cmd.get_program()).chain(cmd.get_args()).map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
}

/// Why `cmd` could not start, with `fix` (what to run) when the program is missing.
fn spawn_error(cmd: &Command, e: &std::io::Error, fix: &str) -> anyhow::Error {
    let prog = cmd.get_program().to_string_lossy().into_owned();
    if e.kind() == std::io::ErrorKind::NotFound {
        anyhow::anyhow!("`{prog}` was not found on PATH. {}", if prog == "cargo" || prog == "rustc" { "Install Rust from https://rustup.rs, then rerun this command." } else { fix })
    } else {
        anyhow::anyhow!("could not start `{}`: {e}. {fix}", cmd_line(cmd))
    }
}

/// Run `cmd` with inherited stdio; a failure names the command and `fix`, what to do about it.
pub fn run_checked(cmd: &mut Command, fix: &str) -> Result<()> {
    let status = cmd.status().map_err(|e| spawn_error(cmd, &e, fix))?;
    if !status.success() {
        bail!("`{}` failed ({status}). {fix}", cmd_line(cmd));
    }
    Ok(())
}

/// Is the `wasm32-unknown-unknown` standard library installed for the toolchain that builds in `dir`?
/// `None` when that cannot be told (no `rustc`): cargo then reports its own error.
pub fn wasm_target_installed(dir: &Path) -> Option<bool> {
    let out = Command::new("rustc").args(["--print", "sysroot"]).current_dir(dir).output().ok()?;
    out.status.success().then_some(())?;
    let sysroot = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    Some(sysroot.join("lib/rustlib").join(WASM_TARGET).join("lib").is_dir())
}

/// What to print of a cargo `--message-format=json…` line: the compiler's own rendering of an
/// error (from any crate) or of a warning from `own` (the user's crate), nothing for warnings raised inside dependency
/// crates (engine-sdk & co. have their own lint policy) or for the other JSON records (artifacts, build scripts).
fn diagnostic_to_show<'a>(line: &'a str, own: Option<&str>) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v["reason"] != "compiler-message" {
        return None;
    }
    let level = v["message"]["level"].as_str()?;
    let is_own = own.is_some_and(|o| v["package_id"].as_str().is_some_and(|id| package_id_names(id, o)));
    let show = match level {
        "warning" => is_own,
        _ => true, // error, error: internal compiler error, note/help attached to nothing, failure-note ...
    };
    show.then(|| v["message"]["rendered"].as_str().map(str::to_string)).flatten()
}

/// Does cargo package id `id` (`path+file:///x/crate#name@0.1.0`, `name 0.1.0 (path+file:///x)`, `path+file:///x/name#0.1.0`) name package `name`?
fn package_id_names(id: &str, name: &str) -> bool {
    id.split_once('#').map_or(false, |(path, rest)| {
        rest.split('@').next() == Some(name) || (rest.split('@').count() == 1 && path.rsplit('/').next() == Some(name))
    }) || id.split_whitespace().next() == Some(name)
}

/// Run a `cargo build`-like `cmd` and print its progress and every error, but warnings only from the crate `own`:
/// the dependency crates (the SDK, the wire crates) are not the user's to fix and buried the real output.
/// Returns the executables cargo built (`compiler-artifact` records), or an error naming the command when cargo fails.
pub fn run_cargo_quiet_deps(cmd: &mut Command, own: Option<&str>, fix: &str) -> Result<Vec<PathBuf>> {
    use std::io::{BufRead as _, BufReader, IsTerminal as _};
    use std::process::Stdio;
    let desc = cmd_line(cmd);
    cmd.arg(if std::io::stderr().is_terminal() { "--message-format=json-diagnostic-rendered-ansi" } else { "--message-format=json" }).stdout(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| spawn_error(cmd, &e, fix))?;
    let stdout = child.stdout.take().context("cargo stdout")?;
    let mut exes = Vec::new();
    for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
        if let Some(text) = diagnostic_to_show(&line, own) {
            eprint!("{text}");
        } else if let Some(exe) = executable_of(&line) {
            exes.push(exe);
        }
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("`{desc}` failed ({status}); the compiler's messages are above. {fix}");
    }
    Ok(exes)
}

/// The `executable` of a `compiler-artifact` record.
fn executable_of(line: &str) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    (v["reason"] == "compiler-artifact").then(|| v["executable"].as_str().map(PathBuf::from)).flatten()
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
    if wasm_target_installed(&krate.dir) == Some(false) {
        bail!("the Rust target {WASM_TARGET} is not installed, so {} cannot be built. Run `rustup target add {WASM_TARGET}`.", krate.package);
    }
    eprintln!("cyg: building {} ({WASM_TARGET}, release)", krate.package);
    run_cargo_quiet_deps(
        Command::new("cargo")
            .args(["build", "--release", "--target", WASM_TARGET, "--manifest-path"])
            .arg(&krate.manifest),
        Some(&krate.package),
        &format!("Fix the errors in {} (`cargo build --release --target {WASM_TARGET}` shows them again), then rerun.", krate.dir.display()),
    )
    .map(drop)?;
    let wasm = target_dir(&krate.manifest)?
        .join(WASM_TARGET)
        .join("release")
        .join(krate.wasm_file_name());
    if !wasm.is_file() {
        bail!(
            "{} was not produced. Add `[lib]` with `crate-type = [\"cdylib\"]` to {} and rerun.",
            wasm.display(),
            krate.manifest.display()
        );
    }
    Ok(wasm)
}

/// Build the room (and the predict wasm when configured). Returns `(room.wasm, predict.wasm)`.
///
/// Single-crate projects build one package: its wasm is verified (`cyg_predict_*` must not reach
/// host imports) and, with `[client] slice = true`, the predict half is tree-shaken into
/// `game.predict.wasm` next to it. The result is also installed at `wasm_module` so
/// `cyg-server --config cyg.toml` finds it without `--wasm`.
pub fn build_wasms(p: &Project) -> Result<(PathBuf, Option<PathBuf>)> {
    let room = build_wasm(&p.room)?;
    if !p.is_single() {
        let predict = p.predict.as_ref().map(build_wasm).transpose()?;
        return Ok((room, predict));
    }
    let bytes = std::fs::read(&room).with_context(|| format!("reading {}", room.display()))?;
    let has_predict = crate::wasm::has_predict_exports(&bytes)?;
    let dst = p.wasm_module_path();
    let mut predict = None;
    if has_predict {
        crate::wasm::verify_predict_pure(&bytes)?;
        if p.client_cfg.slice {
            let sliced = crate::wasm::slice_predict(&bytes)?;
            let out = room.with_file_name("game.predict.wasm");
            std::fs::write(&out, &sliced)?;
            eprintln!("cyg: sliced game.predict.wasm ({} -> {} bytes)", bytes.len(), sliced.len());
            predict = Some(out);
        } else {
            predict = Some(dst.clone());
        }
    }
    if let Some(dir) = dst.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::copy(&room, &dst).with_context(|| format!("installing {}", dst.display()))?;
    Ok((dst, predict))
}

/// File name the browser fetches the prediction module under.
pub fn predict_public_name(p: &Project) -> String {
    match (&p.predict, p.is_single()) {
        (Some(k), _) => k.wasm_file_name(),
        (None, true) if p.client_cfg.slice => "game.predict.wasm".into(),
        (None, _) => "game.wasm".into(),
    }
}

/// Copy the predict wasm to `client/public/` (served as `/<name>.wasm`).
pub fn publish_predict(p: &Project, predict_wasm: &Path) -> Result<Option<PathBuf>> {
    let Some(client) = &p.client else { return Ok(None) };
    if p.predict.is_none() && !p.is_single() {
        return Ok(None);
    }
    let public = client.join("public");
    std::fs::create_dir_all(&public)?;
    let dst = public.join(predict_public_name(p));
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
    run_checked(Command::new("npm").arg(sub).current_dir(client), &format!("Install Node.js (https://nodejs.org) and run `npm {sub}` in {}, or build without the client: `cyg build --no-client`.", client.display()))
}

/// Build the client for production; returns its output directory (`dist`).
pub fn build_client(client: &Path) -> Result<PathBuf> {
    ensure_client_deps(client)?;
    eprintln!("cyg: building client in {}", client.display());
    run_checked(
        Command::new("npm").args(["run", "build"]).current_dir(client),
        &format!("Fix the errors above (`cd {} && npm run build` shows them again; a missing `cyg.gen` means `cyg build` has not generated it), or build without the client: `cyg build --no-client`.", client.display()),
    )?;
    let dist = client.join("dist");
    if !dist.is_dir() {
        bail!("client build produced no {}. Check `build.outDir` in {}/vite.config.ts (it must be `dist`) and rerun `cyg build`.", dist.display(), client.display());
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

/// Rewrite `cyg.toml` for the output folder: `wasm_module` points at the sibling wasm
/// and the `[cli]` table (a dev-time concern) is dropped.
pub fn deploy_config(p: &Project) -> Result<String> {
    let mut cfg = p.config.clone();
    if let Some(t) = cfg.as_table_mut() {
        t.remove("cli");
        t.insert("wasm_module".into(), toml::Value::String(format!("{}.wasm", p.wasm_stem())));
    }
    Ok(toml::to_string_pretty(&cfg)?)
}

/// `cyg build`: `<out>/{room.wasm|game.wasm, predict.wasm|game.predict.wasm?, cyg.toml, client/}`.
pub fn build_project(a: &BuildArgs) -> Result<PathBuf> {
    let p = Project::discover(&a.dir)?;
    let out = match &a.out {
        Some(o) if o.is_absolute() => o.clone(),
        Some(o) => std::env::current_dir()?.join(o),
        None => p.root.join("dist"),
    };
    crate::stale::warn(&p, true);
    let (room, predict) = build_wasms(&p)?;
    if let Some(pw) = &predict {
        publish_predict(&p, pw)?;
    }
    crate::dts::generate(&p)?;
    crate::stale::warn(&p, false);
    let dist = match (&p.client, a.no_client) {
        (Some(c), false) => Some(build_client(c)?),
        _ => None,
    };

    std::fs::create_dir_all(&out)?;
    let stem = p.wasm_stem();
    std::fs::copy(&room, out.join(format!("{stem}.wasm")))?;
    // a single wasm that is its own predict module is not shipped twice
    if let Some(pw) = predict.as_ref().filter(|pw| **pw != room) {
        let name = if p.is_single() { "game.predict.wasm" } else { "predict.wasm" };
        std::fs::copy(pw, out.join(name))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(level: &str, pkg: &str) -> String {
        format!(r#"{{"reason":"compiler-message","package_id":"{pkg}","message":{{"level":"{level}","rendered":"{level}: text\n"}}}}"#)
    }

    #[test]
    fn dependency_warnings_are_dropped_but_errors_and_own_warnings_stay() {
        let sdk = "path+file:///x/cyg-server/crates/engine-sdk#engine-sdk@0.1.0";
        let own = "path+file:///x/duel#duel@0.1.0";
        let old = "duel 0.1.0 (path+file:///x/duel)";
        assert_eq!(diagnostic_to_show(&msg("warning", sdk), Some("duel")), None);
        assert_eq!(diagnostic_to_show(&msg("warning", own), Some("duel")).as_deref(), Some("warning: text\n"));
        assert_eq!(diagnostic_to_show(&msg("warning", old), Some("duel")).as_deref(), Some("warning: text\n"));
        assert_eq!(diagnostic_to_show(&msg("error", sdk), Some("duel")).as_deref(), Some("error: text\n"));
        assert_eq!(diagnostic_to_show(&msg("warning", own), None), None, "no own crate: every warning is dropped");
        assert_eq!(diagnostic_to_show(r#"{"reason":"compiler-artifact"}"#, Some("duel")), None);
        assert_eq!(diagnostic_to_show("not json", Some("duel")), None);
    }

    #[test]
    fn failed_and_missing_commands_say_what_to_run() {
        let e = run_checked(Command::new("false").arg("x"), "Do the thing.").unwrap_err().to_string();
        assert!(e.contains("`false x` failed") && e.ends_with("Do the thing."), "{e}");
        let e = run_checked(&mut Command::new("cyg-no-such-program"), "Install it with `apt install x`.").unwrap_err().to_string();
        assert!(e.contains("`cyg-no-such-program` was not found on PATH") && e.contains("apt install x"), "{e}");
        let e = run_checked(&mut Command::new("cargo-no-such"), "f").unwrap_err().to_string();
        assert!(e.contains("not found"), "{e}");
    }

    #[test]
    fn package_ids_of_both_cargo_formats() {
        assert!(package_id_names("path+file:///a/duel#duel@0.1.0", "duel"));
        assert!(package_id_names("path+file:///a/duel#0.1.0", "duel"));
        assert!(!package_id_names("path+file:///a/engine-sdk#engine-sdk@0.1.0", "duel"));
        assert!(package_id_names("duel 0.1.0 (path+file:///a)", "duel"));
    }
}
