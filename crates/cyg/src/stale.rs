//! Stale generated files: `cyg.gen.ts` and the published `game.predict.wasm` are built from the room / predict crate's
//! Rust sources. When one is older than those sources the browser runs an out-of-date client, so `cyg dev`, `cyg build`
//! and `cyg doctor` say so. Nothing here changes a generated file.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::Project;

/// A generated file and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stale {
    /// The generated file (may not exist yet).
    pub file: PathBuf,
    /// The newest Rust source it is built from, when that is newer than `file` (`None`: `file` is missing).
    pub newer_source: Option<PathBuf>,
    /// The command that refreshes it.
    pub fix: &'static str,
}

impl Stale {
    /// One warning line. `rebuilding`: this command is about to regenerate the file (it says so instead of asking for a rerun).
    pub fn message(&self, root: &Path, rebuilding: bool) -> String {
        let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
        let what = match &self.newer_source {
            Some(src) => format!("{} is older than the Rust source {}", rel(&self.file), rel(src)),
            None => format!("{} not found", rel(&self.file)),
        };
        if rebuilding {
            format!("cyg: warning: {what}; regenerating it now")
        } else {
            format!("cyg: warning: {what}. Run `{}` to regenerate it.", self.fix)
        }
    }
}

/// `<project>/.cyg/gen.stamp`: touched whenever the typed client was generated, because an unchanged `cyg.gen.ts` is
/// deliberately not rewritten (that would reload every open page) and so keeps an old modification time.
pub fn stamp_path(root: &Path) -> PathBuf {
    root.join(".cyg/gen.stamp")
}

/// Record that the generated client is up to date with the sources as of now.
pub fn touch_stamp(root: &Path) {
    let path = stamp_path(root);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, "");
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// The newest Rust source of the crate in `dir`: `src/**/*.rs`, `build.rs` and `Cargo.toml`.
pub fn newest_source(dir: &Path) -> Option<(PathBuf, SystemTime)> {
    fn consider(path: PathBuf, best: &mut Option<(PathBuf, SystemTime)>) {
        if let Some(t) = mtime(&path) {
            if best.as_ref().is_none_or(|(_, b)| t > *b) {
                *best = Some((path, t));
            }
        }
    }
    fn walk(dir: &Path, best: &mut Option<(PathBuf, SystemTime)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                walk(&path, best);
            } else if path.extension().is_some_and(|x| x == "rs") {
                consider(path, best);
            }
        }
    }
    let mut best = None;
    walk(&dir.join("src"), &mut best);
    for f in ["build.rs", "Cargo.toml"] {
        if dir.join(f).is_file() {
            consider(dir.join(f), &mut best);
        }
    }
    best
}

/// `Some` when `file` is older than the newest source in `crate_dir` (or missing and `must_exist`); the file counts as
/// up to date from its own modification time, or from a later generation `stamp`.
fn check_one(file: PathBuf, crate_dir: &Path, stamp: Option<&Path>, fix: &'static str, must_exist: bool) -> Option<Stale> {
    let Some(own) = mtime(&file) else {
        return must_exist.then_some(Stale { file, newer_source: None, fix });
    };
    let reference = [Some(own), stamp.and_then(mtime)].into_iter().flatten().max()?;
    let (src, t) = newest_source(crate_dir)?;
    (t > reference).then_some(Stale { file, newer_source: Some(src), fix })
}

/// Every generated file of the project that is stale right now (empty: all current).
pub fn check(p: &Project) -> Vec<Stale> {
    let mut out = Vec::new();
    // the typed client, from the room crate's schemas
    if let Some(ts) = &p.cli.ts_out {
        out.extend(check_one(p.root.join(ts), &p.room.dir, Some(&stamp_path(&p.root)), "cyg build", true));
    }
    // the prediction module the browser fetches from client/public/
    if let Some(client) = &p.client {
        if p.predict.is_some() || p.is_single() {
            let file = client.join("public").join(crate::builder::predict_public_name(p));
            let src = p.predict.as_ref().map_or(&p.room.dir, |k| &k.dir);
            // a single-crate project without a predict half never publishes one: only check what exists
            out.extend(check_one(file, src, None, "cyg build", p.predict.is_some()));
        }
    }
    out
}

/// Print one warning per stale file (`rebuilding`: see [`Stale::message`]). Returns how many there were.
pub fn warn(p: &Project, rebuilding: bool) -> usize {
    // a file that does not exist yet is no news to a command that is about to create it
    let stale: Vec<_> = check(p).into_iter().filter(|s| !rebuilding || s.newer_source.is_some()).collect();
    for s in &stale {
        eprintln!("{}", s.message(&p.root, rebuilding));
    }
    stale.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, FileTimes};
    use std::time::Duration;

    fn set(p: &Path, t: SystemTime) {
        File::options().write(true).open(p).unwrap().set_times(FileTimes::new().set_modified(t)).unwrap();
    }

    fn project(root: &Path) -> Project {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("client/src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname=\"g\"\nversion=\"0.0.0\"\n").unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("client/package.json"), "{}").unwrap();
        std::fs::write(root.join("cyg.toml"), "[cli]\nts_out = \"client/src/cyg.gen.ts\"\n").unwrap();
        Project::discover(root).unwrap()
    }

    #[test]
    fn a_generated_client_older_than_the_rust_source_is_stale_and_unchanged() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        let gen_ts = t.path().join("client/src/cyg.gen.ts");
        let now = SystemTime::now();
        // missing: must be generated
        let s = check(&p);
        assert_eq!(s.len(), 1);
        assert!(s[0].newer_source.is_none() && s[0].message(&p.root, false).contains("client/src/cyg.gen.ts not found. Run `cyg build`"));
        // current
        std::fs::write(&gen_ts, "x").unwrap();
        set(&gen_ts, now);
        set(&t.path().join("src/lib.rs"), now - Duration::from_secs(60));
        set(&t.path().join("Cargo.toml"), now - Duration::from_secs(60));
        assert!(check(&p).is_empty());
        // a source edit after generation
        set(&t.path().join("src/lib.rs"), now + Duration::from_secs(60));
        let s = check(&p);
        let m = s[0].message(&p.root, false);
        assert!(m.contains("client/src/cyg.gen.ts is older than the Rust source src/lib.rs") && m.contains("Run `cyg build`"), "{m}");
        assert!(s[0].message(&p.root, true).contains("regenerating it now"));
        // the file was not touched, and a generation stamp (an unchanged output is not rewritten) clears it
        assert_eq!(std::fs::read_to_string(&gen_ts).unwrap(), "x");
        touch_stamp(&p.root);
        set(&stamp_path(&p.root), now + Duration::from_secs(120));
        assert!(check(&p).is_empty());
    }

    #[test]
    fn a_published_predict_wasm_is_checked_against_its_crate_only_when_it_exists_or_is_expected() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        std::fs::write(t.path().join("client/src/cyg.gen.ts"), "x").unwrap();
        touch_stamp(&p.root);
        let now = SystemTime::now();
        set(&t.path().join("src/lib.rs"), now - Duration::from_secs(60));
        set(&t.path().join("Cargo.toml"), now - Duration::from_secs(60));
        // single crate, nothing published: nothing to warn about
        assert!(check(&p).is_empty());
        let public = t.path().join("client/public");
        std::fs::create_dir_all(&public).unwrap();
        let name = crate::builder::predict_public_name(&p);
        std::fs::write(public.join(&name), "w").unwrap();
        set(&public.join(&name), now - Duration::from_secs(300));
        let s = check(&p);
        assert_eq!(s.len(), 1);
        assert!(s[0].message(&p.root, false).contains(&format!("client/public/{name} is older than the Rust source src/lib.rs")));
    }
}
