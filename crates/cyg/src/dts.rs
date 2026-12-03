//! `client/src/cyg.generated.d.ts` from the room's `StateSync` / `CygMessage` / `CygInput` types.
//!
//! The definitions are static trait methods, so they are produced by a tiny generated binary
//! (`<target>/cyg-gen/<room>/`) that links the room crate natively and calls
//! `engine_sdk::write_dts`. It reuses the project's `Cargo.lock` and target directory.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::builder::run_checked;

const GEN_FIX: &str = "Fix the errors in the room crate (it must compile natively, `cargo check` in the room directory shows them), then run `cyg build`.";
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

/// Separates the definitions in the generator's `defs` file (one per requested type, in order).
pub const DEF_SEP: &str = "\n//--cyg-def--\n";

fn qualify(t: &str, room_ident: &str) -> String {
    let t = t.trim();
    if t.starts_with(room_ident) { t.to_string() } else { format!("{room_ident}::{t}") }
}

/// The generator's `main.rs` (pure; unit-tested): writes the `.d.ts` of `types` to `argv[1]` and, when
/// `extra` types are given, every definition (`types` then `extra`) joined by [`DEF_SEP`] to `argv[2]`.
pub fn gen_main_rs(types: &[String], extra: &[String], schemas: &[(bool, String)], room_ident: &str) -> String {
    let mut s = String::from(
        "#![allow(unused_imports)]\nuse engine_sdk::{CygInput, CygMessage, CygOptions, StateSync};\n\nfn main() {\n    let mut args = std::env::args().skip(1);\n    let out = args.next().expect(\"output path\");\n    let defs: Vec<&str> = vec![\n",
    );
    for t in types {
        s.push_str(&format!("        <{}>::ts_definition(),\n", qualify(t, room_ident)));
    }
    s.push_str("    ];\n    engine_sdk::write_dts(out, &defs).expect(\"write d.ts\");\n");
    if !extra.is_empty() || !schemas.is_empty() {
        s.push_str("    let all: Vec<&str> = defs.into_iter().chain([\n");
        for t in extra {
            s.push_str(&format!("        <{}>::ts_definition(),\n", qualify(t, room_ident)));
        }
        for (is_input, t) in schemas {
            let tr = if *is_input { "CygInput" } else { "CygMessage" };
            s.push_str(&format!("        <{} as {tr}>::schema_json(),\n", qualify(t, room_ident)));
        }
        s.push_str(&format!(
            "    ]).collect();\n    let defs_out = args.next().expect(\"defs path\");\n    std::fs::write(defs_out, all.join({DEF_SEP:?})).expect(\"write defs\");\n"
        ));
    }
    s.push_str("}\n");
    s
}

/// The generator's `Cargo.toml` (pure; unit-tested).
pub fn gen_manifest(room_ident: &str, room_pkg: &str, room_dir: &Path, engine_sdk_dep: &str) -> String {
    format!(
        "[package]\nname = \"cyg-gen\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\nengine-sdk = {engine_sdk_dep}\n{room_ident} = {{ package = {room_pkg:?}, path = {:?} }}\n\n# the generator only prints the room's types and is never debugged: no debuginfo to compile, link and store\n[profile.dev]\ndebug = 0\n",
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

/// Generate what `cyg.toml` asks for: the `.d.ts` (`[cli].dts_types`) and the typed client
/// (`[cli].ts_out`). Returns the `.d.ts` written (or kept).
pub fn generate(p: &Project) -> Result<Option<PathBuf>> {
    let dts_out = p.dts_out();
    let ts = p.ts_gen()?;
    if dts_out.is_none() && ts.is_none() {
        return Ok(None);
    }
    let extra = ts.as_ref().map(|(_, s)| crate::tsgen::type_paths(s)).unwrap_or_default();
    let schemas: Vec<(&str, bool, String)> = ts.as_ref().map(|(_, s)| crate::tsgen::schema_paths(s)).unwrap_or_default();
    let meta = metadata(p)?;
    let ident = p.room.artifact.clone();
    let dir = meta.target_dir.join("cyg-gen").join(&p.room.package);
    std::fs::create_dir_all(dir.join("src"))?;
    write_if_changed(&dir.join("Cargo.toml"), &gen_manifest(&ident, &p.room.package, &p.room.dir, &meta.engine_sdk_dep))?;
    write_if_changed(&dir.join("src/main.rs"), &gen_main_rs(&p.cli.dts_types, &extra, &schemas.iter().map(|(_, i, t)| (*i, t.clone())).collect::<Vec<_>>(), &ident))?;
    let lock = meta.workspace_root.join("Cargo.lock");
    if lock.is_file() && !dir.join("Cargo.lock").exists() {
        std::fs::copy(&lock, dir.join("Cargo.lock"))?;
    }
    let tmp = dir.join("generated.d.ts");
    let defs_tmp = dir.join("generated.defs");
    eprintln!("cyg: generating {}", [dts_out.as_ref(), ts.as_ref().map(|(o, _)| o)].into_iter().flatten().map(|o| o.display().to_string()).collect::<Vec<_>>().join(", "));
    // build quietly (dependency warnings hidden), then run the binary itself: `cargo run` would replay cargo's cached warnings
    let exes = crate::builder::run_cargo_quiet_deps(
        Command::new("cargo").args(["build", "--quiet", "--manifest-path"]).arg(dir.join("Cargo.toml")).env("CARGO_TARGET_DIR", &meta.target_dir),
        None,
        GEN_FIX,
    )?;
    let exe = exes.last().context("cargo built no type generator binary")?;
    let mut cmd = Command::new(exe);
    cmd.arg(&tmp);
    if !extra.is_empty() || !schemas.is_empty() {
        cmd.arg(&defs_tmp);
    }
    run_checked(&mut cmd, GEN_FIX)?;
    if let Some(out) = &dts_out {
        write_if_changed(out, &std::fs::read_to_string(&tmp)?)?;
    }
    if let Some((out, spec)) = ts {
        let text = std::fs::read_to_string(&defs_tmp)?;
        let defs: crate::tsgen::Defs = p
            .cli
            .dts_types
            .iter()
            .chain(&extra)
            .map(|t| qualify(t, &ident))
            .chain(schemas.iter().map(|(_, _, t)| crate::tsgen::schema_key(&qualify(t, &ident))))
            .zip(text.split(DEF_SEP).map(str::to_string))
            .collect();
        let spec = qualified(spec, &ident);
        write_if_changed(&out, &crate::tsgen::render(&spec, &defs)?)?;
        crate::stale::touch_stamp(&p.root);
    }
    Ok(dts_out)
}

/// `spec` with every Rust path qualified by the room crate (as the generator calls them).
fn qualified(mut s: crate::tsgen::Spec, ident: &str) -> crate::tsgen::Spec {
    let q = |o: &mut Option<String>| *o = o.take().map(|t| qualify(&t, ident));
    q(&mut s.server);
    q(&mut s.client);
    q(&mut s.input);
    q(&mut s.options);
    for (_, t) in s.entities.iter_mut().chain(s.singletons.iter_mut()) {
        *t = qualify(t, ident);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_rs_calls_each_type_and_qualifies_bare_paths() {
        let s = gen_main_rs(&["my_room::state::World".into(), " Input ".into()], &[], &[], "my_room");
        assert!(s.contains("<my_room::state::World>::ts_definition(),"), "{s}");
        assert!(s.contains("<my_room::Input>::ts_definition(),"), "{s}");
        assert!(s.contains("engine_sdk::write_dts(out, &defs)"));
        assert!(!s.contains("defs_out"), "no defs file unless the typed client is generated");
    }

    #[test]
    fn main_rs_writes_every_definition_for_the_typed_client() {
        let s = gen_main_rs(&["my_room::A".into()], &["B".into()], &[(false, "M".into()), (true, "I".into())], "my_room");
        assert!(s.contains("<my_room::A>::ts_definition(),") && s.contains("<my_room::B>::ts_definition(),"), "{s}");
        assert!(s.contains("//--cyg-def--"));
        assert!(s.contains("<my_room::M as CygMessage>::schema_json(),") && s.contains("<my_room::I as CygInput>::schema_json(),"), "{s}");
    }

    #[test]
    fn spec_paths_are_qualified_like_the_generator_calls_them() {
        let spec = crate::tsgen::Spec { server: Some("msg::S".into()), entities: vec![("p".into(), "my_room::P".into())], ..Default::default() };
        let q = qualified(spec, "my_room");
        assert_eq!(q.server.as_deref(), Some("my_room::msg::S"));
        assert_eq!(q.entities[0].1, "my_room::P");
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
        // dev profile only: the generator is never debugged; release is untouched (the generator is not built with it)
        assert_eq!(v["profile"]["dev"]["debug"].as_integer(), Some(0));
        assert!(v["profile"].get("release").is_none());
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
