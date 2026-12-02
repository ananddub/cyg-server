//! Zero-config schema discovery: read the room crate's sources and find what `cyg.toml`'s `[cli] ts_*`
//! keys would otherwise have to list by hand.
//!
//! * the room's synced state: every `#[sync]` field of an `AutoSync` struct, `MapTracker<T>` /
//!   `ArrayTracker<T>` (an entity kind, one id block each, in field order) and `StateTracker<T>` (a singleton);
//! * the `#[derive(CygMessage)]` enums named `ClientMsg` / `ServerMsg`, the `#[derive(CygInput)]` enum (`Cmd`
//!   when there are several) and the `#[derive(CygOptions)]` struct (`Options` when there are several).
//!
//! Anything `cyg.toml` sets explicitly wins (see [`crate::config::Project::ts_gen`]). Pure source analysis
//! (`syn`, no cargo, no compilation), so it is cheap enough to run on every `cyg dev` rebuild.

use std::path::{Path, PathBuf};

use syn::{Attribute, Fields, GenericArgument, Item, PathArguments, Type};

/// What the sources declare, as `cyg.toml` would spell it (Rust paths rooted at the room crate).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// `(field name, type path)` of every `MapTracker<T>` / `ArrayTracker<T>` `#[sync]` field, in field order.
    pub entities: Vec<(String, String)>,
    /// `(field name, type path)` of every `StateTracker<T>` `#[sync]` field.
    pub singletons: Vec<(String, String)>,
    pub client: Option<String>,
    pub server: Option<String>,
    pub input: Option<String>,
    pub options: Option<String>,
    /// Things worth telling the user (printed by `cyg build`).
    pub notes: Vec<String>,
}

/// A struct / enum found in the crate: its path from the crate root and what it derives.
#[derive(Debug, Clone)]
struct Ty {
    name: String,
    /// Module chain from the crate root.
    module: Vec<String>,
    /// Every module on the chain is `pub`: the full path is nameable from outside the crate.
    reachable: bool,
    derives: Vec<String>,
    is_enum: bool,
}

impl Ty {
    fn path(&self) -> String {
        // behind a private module the type is only nameable if the crate root re-exports it: use the bare name
        if self.module.is_empty() || !self.reachable { self.name.clone() } else { format!("{}::{}", self.module.join("::"), self.name) }
    }
    fn derives(&self, d: &str) -> bool {
        self.derives.iter().any(|x| x == d)
    }
}

/// A `#[sync]` field of an `AutoSync` struct.
#[derive(Debug, Clone)]
struct SyncField {
    name: String,
    tracker: String,
    inner: String,
}

#[derive(Debug, Default)]
struct Crate {
    types: Vec<Ty>,
    /// `(struct name, its #[sync] fields)` of every `#[derive(AutoSync)]` struct.
    rooms: Vec<(String, Vec<SyncField>)>,
    /// Self types of `#[..room] impl X`.
    room_impls: Vec<String>,
    /// Whether any source mentions `for_entity` (the singleton id is then the user's business).
    mentions_for_entity: bool,
}

fn derives_of(attrs: &[Attribute]) -> Vec<String> {
    let mut out = Vec::new();
    for a in attrs.iter().filter(|a| a.path().is_ident("derive")) {
        let _ = a.parse_nested_meta(|m| {
            if let Some(last) = m.path.segments.last() {
                out.push(last.ident.to_string());
            }
            Ok(())
        });
    }
    out
}

fn is_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("cfg") && a.meta.require_list().is_ok_and(|l| l.tokens.to_string().trim() == "test"))
}

fn last_segment(t: &Type) -> Option<&syn::PathSegment> {
    match t {
        Type::Path(p) => p.path.segments.last(),
        _ => None,
    }
}

/// `MapTracker<PlayerSt>` → `("MapTracker", "PlayerSt")`.
fn tracker_of(t: &Type) -> Option<(String, String)> {
    let seg = last_segment(t)?;
    let PathArguments::AngleBracketed(args) = &seg.arguments else { return None };
    let GenericArgument::Type(inner) = args.args.first()? else { return None };
    Some((seg.ident.to_string(), last_segment(inner)?.ident.to_string()))
}

fn collect(items: &[Item], module: &[String], reachable: bool, dir: &Path, out: &mut Crate) {
    for item in items {
        match item {
            Item::Struct(s) if !is_cfg_test(&s.attrs) => {
                let derives = derives_of(&s.attrs);
                if derives.iter().any(|d| d == "AutoSync")
                    && let Fields::Named(named) = &s.fields
                {
                    let fields = named
                        .named
                        .iter()
                        .filter(|f| f.attrs.iter().any(|a| a.path().is_ident("sync")))
                        .filter_map(|f| {
                            let (tracker, inner) = tracker_of(&f.ty)?;
                            Some(SyncField { name: f.ident.as_ref()?.to_string(), tracker, inner })
                        })
                        .collect();
                    out.rooms.push((s.ident.to_string(), fields));
                }
                out.types.push(Ty { name: s.ident.to_string(), module: module.to_vec(), reachable, derives, is_enum: false });
            }
            Item::Enum(e) if !is_cfg_test(&e.attrs) => {
                out.types.push(Ty { name: e.ident.to_string(), module: module.to_vec(), reachable, derives: derives_of(&e.attrs), is_enum: true });
            }
            Item::Impl(i) if i.attrs.iter().any(|a| a.path().segments.last().is_some_and(|s| s.ident == "room" || s.ident == "game_room")) => {
                if let Some(seg) = last_segment(&i.self_ty) {
                    out.room_impls.push(seg.ident.to_string());
                }
            }
            Item::Mod(m) if !is_cfg_test(&m.attrs) => {
                let mut chain = module.to_vec();
                chain.push(m.ident.to_string());
                let public = reachable && matches!(m.vis, syn::Visibility::Public(_));
                // children of `a.rs` live in `a/`, children of `lib.rs` / `mod.rs` next to it
                let child_dir = dir.join(m.ident.to_string());
                match &m.content {
                    Some((_, inner)) => collect(inner, &chain, public, &child_dir, out),
                    None => {
                        let flat = dir.join(format!("{}.rs", m.ident));
                        let nested = dir.join(m.ident.to_string()).join("mod.rs");
                        if let Some((path, is_mod_rs)) = [(flat, false), (nested, true)].into_iter().find(|(p, _)| p.is_file()) {
                            read_file(&path, &chain, public, is_mod_rs, out);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn read_file(path: &Path, module: &[String], reachable: bool, is_mod_rs: bool, out: &mut Crate) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    out.mentions_for_entity |= text.contains("for_entity");
    let file = match syn::parse_file(&text) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("cyg: could not parse {} for schema discovery: {e}", path.display());
            return;
        }
    };
    // a plain `foo.rs` keeps its children in `foo/`; `lib.rs` / `mod.rs` keep them beside themselves
    let dir = path.parent().unwrap_or(Path::new("."));
    let dir: PathBuf = if is_mod_rs { dir.to_path_buf() } else { dir.join(path.file_stem().unwrap_or_default()) };
    collect(&file.items, module, reachable, &dir, out);
}

/// Discover the schemas of the crate in `crate_dir` (`src/lib.rs` and the modules it declares).
pub fn scan(crate_dir: &Path) -> Found {
    let mut c = Crate::default();
    let lib = crate_dir.join("src/lib.rs");
    if lib.is_file() {
        read_file(&lib, &[], true, true, &mut c);
    }
    resolve(&c)
}

/// Scan a single source text as a crate root (tests).
#[cfg(test)]
fn scan_str(text: &str) -> Found {
    let mut c = Crate::default();
    c.mentions_for_entity = text.contains("for_entity");
    let file = syn::parse_file(text).expect("valid rust");
    collect(&file.items, &[], true, Path::new("/nonexistent"), &mut c);
    resolve(&c)
}

fn resolve(c: &Crate) -> Found {
    let mut f = Found::default();
    let lookup = |name: &str| c.types.iter().find(|t| t.name == name);

    // the room: the `#[room] impl` type, else every AutoSync struct
    let rooms: Vec<&(String, Vec<SyncField>)> = {
        let named: Vec<_> = c.rooms.iter().filter(|(n, _)| c.room_impls.contains(n)).collect();
        if named.is_empty() { c.rooms.iter().collect() } else { named }
    };
    for (_, fields) in rooms {
        for sf in fields {
            let Some(t) = lookup(&sf.inner) else {
                f.notes.push(format!("`{}: {}<{}>`: `{}` is not defined in this crate, so it is left out of the typed client (set it in cyg.toml)", sf.name, sf.tracker, sf.inner, sf.inner));
                continue;
            };
            let entry = (sf.name.clone(), t.path());
            match sf.tracker.as_str() {
                "MapTracker" | "ArrayTracker" => f.entities.push(entry),
                "StateTracker" => f.singletons.push(entry),
                _ => {}
            }
        }
    }

    let enums_named = |derive: &str, name: &str| c.types.iter().find(|t| t.is_enum && t.derives(derive) && t.name == name);
    f.client = enums_named("CygMessage", "ClientMsg").map(Ty::path);
    f.server = enums_named("CygMessage", "ServerMsg").map(Ty::path);
    let inputs: Vec<&Ty> = c.types.iter().filter(|t| t.is_enum && t.derives("CygInput")).collect();
    f.input = inputs.iter().find(|t| t.name == "Cmd").or(inputs.first()).map(|t| t.path());
    let opts: Vec<&Ty> = c.types.iter().filter(|t| !t.is_enum && t.derives("CygOptions")).collect();
    f.options = opts.iter().find(|t| t.name == "Options").or(opts.first()).map(|t| t.path());

    if !f.entities.is_empty() && !f.singletons.is_empty() && !c.mentions_for_entity {
        let n = f.entities.len();
        for (i, (name, _)) in f.singletons.iter().enumerate() {
            f.notes.push(format!(
                "singleton `{name}` is entity id {n} * SPAN + {i} on the client (`SPAN` = 0x10000): create it with `StateTracker::for_entity({}, ..)`, not `StateTracker::default()` (id 0 is the first entity kind's block)",
                n * 0x1_0000 + i
            ));
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIB: &str = r#"
        use engine_sdk::{self as cyg, AutoSync, MapTracker, StateTracker, StateSync, CygMessage, CygInput, CygOptions};

        #[derive(Clone, Default, PartialEq, StateSync)]
        pub struct World { pub ticks: i32 }
        #[derive(Clone, Default, PartialEq, StateSync)]
        pub struct Player { pub x: f32 }

        #[derive(Debug, Clone, PartialEq, CygMessage)]
        pub enum ClientMsg { Honk }
        #[derive(Debug, Clone, PartialEq, engine_sdk::CygMessage)]
        pub enum ServerMsg { Feed { text: String } }
        #[derive(CygInput)]
        pub enum Cmd { Move { dx: i8 } }
        #[derive(Default, CygOptions)]
        pub struct Options { pub name: Option<String> }

        #[derive(Default, AutoSync)]
        pub struct MainRoom {
            #[sync]
            world: StateTracker<World>,
            #[sync]
            players: MapTracker<Player>,
            not_synced: MapTracker<Player>,
        }
        #[cyg::room]
        impl MainRoom {}
    "#;

    #[test]
    fn finds_state_messages_input_and_options() {
        let f = scan_str(LIB);
        assert_eq!(f.entities, [("players".to_string(), "Player".to_string())]);
        assert_eq!(f.singletons, [("world".to_string(), "World".to_string())]);
        assert_eq!(f.client.as_deref(), Some("ClientMsg"));
        assert_eq!(f.server.as_deref(), Some("ServerMsg"));
        assert_eq!(f.input.as_deref(), Some("Cmd"));
        assert_eq!(f.options.as_deref(), Some("Options"));
        assert!(f.notes.iter().any(|n| n.contains("for_entity(65536")), "{:?}", f.notes);
    }

    #[test]
    fn module_paths_and_private_modules() {
        let f = scan_str(
            r#"
            pub mod state { #[derive(StateSync)] pub struct A {} }
            mod hidden { #[derive(StateSync)] pub struct B {} #[derive(CygMessage)] pub enum ClientMsg { X } }
            pub use hidden::*;
            #[derive(AutoSync)]
            pub struct R { #[sync] a: MapTracker<A>, #[sync] b: MapTracker<B>, #[sync] c: ArrayTracker<Missing> }
            #[cfg(test)]
            mod tests { #[derive(StateSync)] pub struct T {} }
        "#,
        );
        // a pub module chain is spelled in full; a private one falls back to the bare name (re-exported at the root)
        assert_eq!(f.entities, [("a".to_string(), "state::A".to_string()), ("b".to_string(), "B".to_string())]);
        assert_eq!(f.client.as_deref(), Some("ClientMsg"));
        assert!(f.notes.iter().any(|n| n.contains("Missing")));
    }

    #[test]
    fn several_inputs_prefer_cmd_and_the_room_impl_picks_the_room() {
        let f = scan_str(
            r#"
            #[derive(CygInput)] pub enum Other {}
            #[derive(CygInput)] pub enum Cmd {}
            #[derive(StateSync)] pub struct S {}
            #[derive(AutoSync)] pub struct Old { #[sync] s: StateTracker<S> }
            #[derive(AutoSync)] pub struct Main { #[sync] m: MapTracker<S> }
            #[cyg::room] impl Main {}
        "#,
        );
        assert_eq!(f.input.as_deref(), Some("Cmd"));
        assert_eq!(f.entities.len(), 1);
        assert!(f.singletons.is_empty());
    }

    #[test]
    fn follows_mod_declarations_into_files() {
        let t = tempfile::tempdir().unwrap();
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w("src/lib.rs", "pub mod state;\npub mod room;\n");
        w("src/state.rs", "pub mod inner;\n#[derive(StateSync)] pub struct P {}");
        w("src/state/inner.rs", "#[derive(StateSync)] pub struct Q {}");
        w("src/room/mod.rs", "#[derive(AutoSync)] pub struct R { #[sync] p: MapTracker<P>, #[sync] q: MapTracker<Q> }\n#[derive(CygInput)] pub enum Cmd {}");
        let f = scan(t.path());
        assert_eq!(f.entities, [("p".to_string(), "state::P".to_string()), ("q".to_string(), "state::inner::Q".to_string())]);
        assert_eq!(f.input.as_deref(), Some("room::Cmd"));
    }
}

#[cfg(test)]
mod real_crate {
    use super::*;

    /// The biggest room we have: what its `cyg.toml` spells out by hand is what the sources say.
    #[test]
    fn trash_panda_is_found_in_its_sources() {
        let f = scan(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/trash-panda"));
        let paths = |v: &[(String, String)]| v.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
        assert_eq!(paths(&f.entities).len(), 9, "{f:?}");
        assert!(paths(&f.entities).iter().all(|t| t.starts_with("state::")), "{f:?}");
        assert_eq!(f.singletons.len(), 2, "{f:?}");
        assert_eq!(f.server.as_deref(), Some("room::msg::ServerMsg"));
        assert_eq!(f.client.as_deref(), Some("room::msg::ClientMsg"));
        assert_eq!(f.input.as_deref(), Some("sim::predict::Cmd"));
        assert_eq!(f.options.as_deref(), Some("room::TownOptions"));
    }
}
