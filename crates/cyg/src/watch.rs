//! A tiny polling file watcher (no `notify` dependency): mtime + size snapshots of the Rust
//! sources and manifests that can change the wasm.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub type Snapshot = BTreeMap<PathBuf, (SystemTime, u64)>;

const SKIP_DIRS: &[&str] = &["target", "node_modules", "dist", ".git", ".cyg"];

fn watched(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => true,
        Some("toml") => path.file_name().is_some_and(|n| n == "Cargo.toml" || n == "cyg.toml"),
        _ => false,
    }
}

fn walk(dir: &Path, out: &mut Snapshot) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() {
            let name = e.file_name();
            if !SKIP_DIRS.iter().any(|s| name == *s) && !name.to_string_lossy().starts_with('.') {
                walk(&path, out);
            }
        } else if watched(&path) {
            if let Ok(md) = e.metadata() {
                out.insert(path, (md.modified().unwrap_or(SystemTime::UNIX_EPOCH), md.len()));
            }
        }
    }
}

/// Snapshot every watched file under `roots`. Also follows local path dependencies' roots if given.
pub fn scan(roots: &[PathBuf]) -> Snapshot {
    let mut out = Snapshot::new();
    for r in roots {
        walk(r, &mut out);
    }
    out
}

/// Paths added, removed or modified between two snapshots (sorted).
pub fn changed(old: &Snapshot, new: &Snapshot) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = new
        .iter()
        .filter(|(p, m)| old.get(*p) != Some(m))
        .map(|(p, _)| p.clone())
        .chain(old.keys().filter(|p| !new.contains_key(*p)).cloned())
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn scan_sees_rust_and_manifests_only() {
        let t = tempfile::tempdir().unwrap();
        touch(t.path(), "room/src/lib.rs", "");
        touch(t.path(), "room/Cargo.toml", "");
        touch(t.path(), "cyg.toml", "");
        touch(t.path(), "notes.md", "");
        touch(t.path(), "other.toml", "");
        let snap = scan(&[t.path().to_path_buf()]);
        let names: Vec<_> = snap.keys().map(|p| p.strip_prefix(t.path()).unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(names, ["cyg.toml", "room/Cargo.toml", "room/src/lib.rs"]);
    }

    #[test]
    fn scan_skips_build_and_hidden_dirs() {
        let t = tempfile::tempdir().unwrap();
        for d in ["target", "node_modules", "client/node_modules/x", "dist", ".git", ".cyg"] {
            touch(t.path(), &format!("{d}/a.rs"), "");
        }
        touch(t.path(), "src/ok.rs", "");
        assert_eq!(scan(&[t.path().to_path_buf()]).len(), 1);
    }

    #[test]
    fn changed_reports_added_modified_removed() {
        let t = tempfile::tempdir().unwrap();
        touch(t.path(), "a.rs", "1");
        touch(t.path(), "b.rs", "1");
        let s0 = scan(&[t.path().to_path_buf()]);
        assert!(changed(&s0, &scan(&[t.path().to_path_buf()])).is_empty());
        touch(t.path(), "a.rs", "longer"); // size differs even with a coarse mtime
        touch(t.path(), "c.rs", "");
        std::fs::remove_file(t.path().join("b.rs")).unwrap();
        let ch: Vec<_> = changed(&s0, &scan(&[t.path().to_path_buf()]))
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(ch, ["a.rs", "b.rs", "c.rs"]);
    }
}
