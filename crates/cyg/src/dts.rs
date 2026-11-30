//! `client/src/cyg.generated.d.ts` from the room's `StateSync` / `CygMessage` / `CygInput` types.
//!
//! The definitions are static trait methods, so they are produced by a tiny generated binary
//! (`<target>/cyg-gen/<room>/`) that links the room crate natively and calls
//! `engine_sdk::write_dts`. It reuses the project's `Cargo.lock` and target directory.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::builder::run_checked;
use crate::config::Project;

struct Meta {
    target_dir: PathBuf,
    workspace_root: PathBuf,
    engine_sdk_dep: String,
}

fn metadata(p: &Project) -> Result<Meta> {
    let out = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1", "--manifest-path"])
        .arg(&p.room.manifest)
        .output()
        .context("failed to run `cargo metadata`")?;
    if !out.status.success() {
        bail!("cargo metadata failed:\n{}", String::from_utf8_lossy(&out.stderr));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let pkg = v["packages"]
        .as_array()
        .and_then(|a| a.iter().find(|k| k["name"] == p.room.package.as_str()))
        .context("room package missing from cargo metadata")?;
    let dep = pkg["dependencies"]
        .as_array()
        .and_then(|a| a.iter().find(|d| d["name"] == "engine-sdk"))
        .context("the room crate does not depend on engine-sdk")?;
    let engine_sdk_dep = match dep["path"].as_str() {
        Some(path) => format!("{{ path = {path:?} }}"),
        None => format!("{:?}", dep["req"].as_str().unwrap_or("*")),
    };
    Ok(Meta {
        target_dir: PathBuf::from(v["target_directory"].as_str().context("no target_directory")?),
        workspace_root: PathBuf::from(v["workspace_root"].as_str().context("no workspace_root")?),
        engine_sdk_dep,
    })
}

/// The generator's `main.rs` for `types` (pure; unit-tested).
pub fn gen_main_rs(types: &[String], room_ident: &str) -> String {
    let mut s = String::from(
        "#![allow(unused_imports)]\nuse engine_sdk::{CygInput, CygMessage, StateSync};\n\nfn main() {\n    let out = std::env::args().nth(1).expect(\"output path\");\n    let defs: Vec<&str> = vec![\n",
    );
    for t in types {
        let t = t.trim();
        let t = if t.starts_with(room_ident) { t.to_string() } else { format!("{room_ident}::{t}") };
        s.push_str(&format!("        <{t}>::ts_definition(),\n"));
    }
    s.push_str("    ];\n    engine_sdk::write_dts(out, &defs).expect(\"write d.ts\");\n}\n");
    s
}

/// The generator's `Cargo.toml` (pure; unit-tested).
pub fn gen_manifest(room_ident: &str, room_pkg: &str, room_dir: &Path, engine_sdk_dep: &str) -> String {
    format!(
        "[package]\nname = \"cyg-gen\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\nengine-sdk = {engine_sdk_dep}\n{room_ident} = {{ package = {room_pkg:?}, path = {:?} }}\n",
        room_dir.display().to_string()
    )
}

fn write_if_changed(path: &Path, text: &str) -> Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)?;
    Ok(true)
}

/// Generate the definitions when `[cli].dts_types` is set. Returns the file written (or kept).
pub fn generate(p: &Project) -> Result<Option<PathBuf>> {
    let Some(out) = p.dts_out() else { return Ok(None) };
    let meta = metadata(p)?;
    let ident = p.room.artifact.clone();
    let dir = meta.target_dir.join("cyg-gen").join(&p.room.package);
    std::fs::create_dir_all(dir.join("src"))?;
    write_if_changed(&dir.join("Cargo.toml"), &gen_manifest(&ident, &p.room.package, &p.room.dir, &meta.engine_sdk_dep))?;
    write_if_changed(&dir.join("src/main.rs"), &gen_main_rs(&p.cli.dts_types, &ident))?;
    let lock = meta.workspace_root.join("Cargo.lock");
    if lock.is_file() && !dir.join("Cargo.lock").exists() {
        std::fs::copy(&lock, dir.join("Cargo.lock"))?;
    }
    eprintln!("cyg: generating {}", out.display());
    let tmp = dir.join("generated.d.ts");
    run_checked(
        Command::new("cargo")
            .args(["run", "--quiet", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .arg("--")
            .arg(&tmp)
            .env("CARGO_TARGET_DIR", &meta.target_dir),
    )?;
    let text = std::fs::read_to_string(&tmp)?;
    write_if_changed(&out, &text)?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_rs_calls_each_type_and_qualifies_bare_paths() {
        let s = gen_main_rs(&["my_room::state::World".into(), " Input ".into()], "my_room");
        assert!(s.contains("<my_room::state::World>::ts_definition(),"), "{s}");
        assert!(s.contains("<my_room::Input>::ts_definition(),"), "{s}");
        assert!(s.contains("engine_sdk::write_dts(out, &defs)"));
    }

    #[test]
    fn manifest_is_standalone_and_renames_the_room_dependency() {
        let m = gen_manifest("my_room", "my-room", Path::new("/p/room"), "{ path = \"/sdk\" }");
        let v: toml::Value = toml::from_str(&m).expect("valid toml");
        assert!(v.get("workspace").is_some(), "must opt out of the enclosing workspace");
        let dep = &v["dependencies"]["my_room"];
        assert_eq!(dep["package"].as_str(), Some("my-room"));
        assert_eq!(dep["path"].as_str(), Some("/p/room"));
        assert_eq!(v["dependencies"]["engine-sdk"]["path"].as_str(), Some("/sdk"));
    }

    #[test]
    fn write_if_changed_skips_identical_content() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("sub/x.d.ts");
        assert!(write_if_changed(&f, "a").unwrap());
        assert!(!write_if_changed(&f, "a").unwrap());
        assert!(write_if_changed(&f, "b").unwrap());
    }
}
