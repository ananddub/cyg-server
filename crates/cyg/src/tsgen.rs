//! `cyg.gen.ts`: the typed client of a room, generated from its Rust schemas.
//!
//! The room crate's `StateSync` / `CygMessage` / `CygInput` types already emit TypeScript
//! definitions (`ts_definition()`, collected by [`crate::dts`]); this module parses those and renders
//! one dependency-free module holding everything a client needs to talk to the room:
//!
//! * the entity id blocks (`Kind`, `kindOf`, `eidOf`…), one interface and one wire→client field
//!   table per synced entity (`PlayerSt`, `PLAYERS_FIELDS`, `FIELDS`);
//! * the typed `ServerMsg` union, `ServerMsgOf<Tag>` and `room.onMessage(tag, handler)`;
//! * typed `room.input.<Variant>(…)` senders (`InputApi`) and `room.msg.<Variant>(…)` (`ClientMsgApi`);
//! * the decoded entities as the client sees them (`PlayerStEntity`, `EntityOf<K>`, `FieldOf<K>`,
//!   `GameState`) and the typed `StateHooks` (`onAdd` / `onChange` / `onRemove` / `listen`);
//! * the room's join options interface (`TownOptions`, from `#[derive(CygOptions)]`);
//! * `SCHEMA_HASH`: the hash of the schemas the file was generated from, checked against the server's on
//!   join (`Schema mismatch — run cyg build`);
//! * `connect<Room>Room(baseUrl, opts)`: init + join + schema wait in one call. The raw `cyg-web` room
//!   stays private to the wrapper (`rawRoom()` is the engine's escape hatch).
//!
//! Pure string work (no cargo, no IO) so it is unit-tested below.

use anyhow::{Context, Result, bail};

/// What to generate (from the `[cli] ts_*` keys of `cyg.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spec {
    /// Import specifier of cyg-web, relative to the generated file.
    pub web: String,
    /// Room name `joinOrCreate`d by default (`town` → `TownRoom`, `connectTownRoom`).
    pub room: Option<String>,
    pub server: Option<String>,
    pub client: Option<String>,
    pub input: Option<String>,
    /// The join options struct (`#[derive(CygOptions)]`), typed as `connect<Room>Room(url, { options })`.
    pub options: Option<String>,
    /// `(kind, rust type path)` in id-block order (block `n` holds ids `n * SPAN ..`).
    pub entities: Vec<(String, String)>,
    /// `(name, rust type path)`: one entity each, right after the last block (`round` → `ROUND_ID`).
    pub singletons: Vec<(String, String)>,
}

/// Every Rust type path the generator binary must call `ts_definition()` on.
pub fn type_paths(s: &Spec) -> Vec<String> {
    let mut v: Vec<String> = [&s.server, &s.client, &s.input, &s.options].into_iter().flatten().cloned().collect();
    v.extend(s.entities.iter().chain(&s.singletons).map(|(_, t)| t.clone()));
    v
}

/// The schema JSON the generator also prints: `(part, is_input, rust type path)` for the client message
/// (`msg`), server message (`server`) and input (`input`) enums, in hash order.
pub fn schema_paths(s: &Spec) -> Vec<(&'static str, bool, String)> {
    let mut v = Vec::new();
    if let Some(p) = &s.client {
        v.push(("msg", false, p.clone()));
    }
    if let Some(p) = &s.server {
        v.push(("server", false, p.clone()));
    }
    if let Some(p) = &s.input {
        v.push(("input", true, p.clone()));
    }
    v
}

/// Key of a schema JSON in [`Defs`].
pub fn schema_key(path: &str) -> String {
    format!("schema:{path}")
}

/// FNV-1a 64 as 16 hex digits: what `cyg-web`'s `room.schemaHashes` computes over the schema text the server sends.
pub fn fnv1a_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// A field `name: ts-type`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub optional: bool,
}

/// One arm of a `{ type: "Tag"; … }` union.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub tag: String,
    pub fields: Vec<Field>,
}

/// Split `s` at top-level `sep` (not inside brackets or string literals).
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut depth, mut start, mut in_str, mut esc) = (Vec::new(), 0i32, 0, false, false);
    let mut prev = ' ';
    for (i, c) in s.char_indices() {
        if in_str {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => in_str = false,
                _ => {}
            }
        } else {
            match c {
                '"' => in_str = true,
                '{' | '[' | '(' | '<' => depth += 1,
                '}' | ']' | ')' => depth -= 1,
                '>' if prev != '=' => depth -= 1,
                c if c == sep && depth == 0 => {
                    out.push(&s[start..i]);
                    start = i + c.len_utf8();
                }
                _ => {}
            }
        }
        prev = c;
    }
    out.push(&s[start..]);
    out
}

fn parse_field(s: &str) -> Option<Field> {
    let (name, ty) = s.trim().split_once(':')?;
    let name = name.trim();
    let (name, optional) = name.strip_suffix('?').map_or((name, false), |n| (n, true));
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(Field { name: name.into(), ty: ty.trim().into(), optional })
}

/// `export interface Name { a: number; b?: string; }` → `("Name", fields)`.
pub fn parse_interface(def: &str) -> Option<(String, Vec<Field>)> {
    let rest = def.trim().strip_prefix("export interface ")?;
    let (name, body) = rest.split_once('{')?;
    let body = body.rsplit_once('}')?.0;
    let fields = split_top(body, ';').into_iter().filter_map(parse_field).collect();
    Some((name.trim().into(), fields))
}

/// `export type Name = { type: "A"; x: number } | { type: "B" };` → `("Name", variants)`.
pub fn parse_union(def: &str) -> Option<(String, Vec<Variant>)> {
    let rest = def.trim().strip_prefix("export type ")?;
    let (name, body) = rest.split_once('=')?;
    let body = body.trim().trim_end_matches(';');
    let mut variants = Vec::new();
    for arm in split_top(body, '|') {
        let inner = arm.trim().strip_prefix('{')?.strip_suffix('}')?;
        let mut parts = split_top(inner, ';').into_iter();
        let tag = parts.next()?.trim().strip_prefix("type:")?.trim();
        let tag: String = serde_json::from_str(tag).ok()?;
        variants.push(Variant { tag, fields: parts.filter_map(parse_field).collect() });
    }
    Some((name.trim().into(), variants))
}

/// `yaw_rate` → `yawRate`.
pub fn camel(s: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// `town` → `Town`, `my_room` → `MyRoom`.
pub fn pascal(s: &str) -> String {
    let c = camel(s);
    let mut ch = c.chars();
    ch.next().map(|f| f.to_uppercase().chain(ch).collect()).unwrap_or_default()
}

fn upper(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_uppercase());
    }
    out
}

/// The definitions the generator binary printed, by Rust type path.
pub type Defs = Vec<(String, String)>;

fn def<'a>(defs: &'a Defs, path: &str) -> Result<&'a str> {
    defs.iter()
        .find(|(p, _)| p == path)
        .map(|(_, d)| d.as_str())
        .with_context(|| format!("no TypeScript definition was generated for `{path}`"))
}

fn union_of(defs: &Defs, path: &str) -> Result<(String, String, Vec<Variant>)> {
    let d = def(defs, path)?;
    let (name, vs) = parse_union(d).with_context(|| format!("`{path}` is not an enum (`export type X = {{ type: … }} | …`): {d}"))?;
    Ok((name, d.trim().to_string(), vs))
}

fn interface_of(defs: &Defs, path: &str) -> Result<(String, Vec<Field>)> {
    let d = def(defs, path)?;
    parse_interface(d).with_context(|| format!("`{path}` is not a StateSync struct (`export interface X {{ … }}`): {d}"))
}

fn params(fields: &[Field]) -> String {
    fields.iter().map(|f| format!("{}{}: {}", f.name, if f.optional { "?" } else { "" }, f.ty)).collect::<Vec<_>>().join(", ")
}

fn field_table(fields: &[Field]) -> String {
    let rows: Vec<String> = fields
        .iter()
        .map(|f| {
            let conv = match f.ty.as_str() {
                "boolean" => ", \"b\"",
                "string" => ", \"s\"",
                _ => "",
            };
            let client = camel(&f.name);
            // a plain name (client == wire, no conversion) is just the string
            if client == f.name && conv.is_empty() { format!("{client:?}") } else { format!("[{client:?}, {:?}{conv}]", f.name) }
        })
        .collect();
    format!("[\n  {},\n]", rows.join(",\n  "))
}

/// Render `cyg.gen.ts`.
pub fn render(spec: &Spec, defs: &Defs) -> Result<String> {
    let mut o = String::from(
        "// Auto-generated by `cyg build` / `cyg dev` from the room's Rust schemas (StateSync, CygMessage, CygInput).\n// Do not edit by hand: change the Rust types and rebuild.\n/* eslint-disable */\n",
    );
    o.push_str(&format!("import init, {{ Client, type Room }} from {:?};\n\nexport type {{ Room }};\n", spec.web));
    o.push_str(
        "/** `\"auto\"`: WebRTC with a WebSocket fallback; `\"webrtc\"`: WebRTC only; `\"ws\"`: WebSocket only. */\nexport type Transport = \"auto\" | \"webrtc\" | \"ws\";\n\nlet ready: Promise<unknown> | null = null;\n/** Load the cyg-web wasm once. In a browser no argument is needed (it fetches its own file); Node passes the bytes. */\nexport function initCygWeb(wasm?: BufferSource | WebAssembly.Module): Promise<unknown> {\n  return (ready ??= init(wasm ? { module_or_path: wasm } : undefined));\n}\n",
    );

    if !spec.entities.is_empty() || !spec.singletons.is_empty() {
        render_entities(spec, defs, &mut o)?;
    }

    let mut server_tags = false;
    let mut client_tags = None;
    let mut input_first = None;
    let mut input_move = None;
    if let Some(p) = &spec.server {
        let (name, text, vs) = union_of(defs, p)?;
        o.push_str(&format!("\n/** Everything the server tells a client (`{p}`). */\n{text}\n"));
        o.push_str(&format!(
            "export type ServerMsgTag = {name}[\"type\"];\nexport type ServerMsgOf<T extends ServerMsgTag> = Extract<{name}, {{ type: T }}>;\nexport const SERVER_MSG_TAGS = [{}] as const;\n",
            vs.iter().map(|v| format!("{:?}", v.tag)).collect::<Vec<_>>().join(", ")
        ));
        if name != "ServerMsg" {
            o.push_str(&format!("export type ServerMsg = {name};\n"));
        }
        server_tags = true;
    }
    if let Some(p) = &spec.client {
        let (_, text, vs) = union_of(defs, p)?;
        o.push_str(&format!("\n/** What a client tells the server besides input (`{p}`). */\n{text}\n"));
        o.push_str("export interface ClientMsgApi {\n");
        for v in &vs {
            let args = if v.fields.is_empty() { String::new() } else { format!("m: {{ {} }}", params(&v.fields)) };
            o.push_str(&format!("  {}({args}): void;\n", v.tag));
        }
        o.push_str("}\n");
        client_tags = vs.first().map(|v| v.tag.clone());
    }
    if let Some(p) = &spec.input {
        let (_, text, vs) = union_of(defs, p)?;
        o.push_str(&format!("\n/** Typed input commands (`{p}`): `room.input.<Variant>(…)` builds the command's bytes (send them with `room.sendInput(room.input.<Variant>(…))`, or hand them to a prediction's `command(...)`). */\n{text}\n"));
        o.push_str("export interface InputApi {\n");
        for v in &vs {
            o.push_str(&format!("  {}({}): Uint8Array;\n", v.tag, params(&v.fields)));
        }
        o.push_str("}\n");
        input_first = vs.first().map(|v| v.tag.clone());
        if let Some(m) = vs.iter().find(|v| v.tag == "Move") {
            if m.fields.len() != 2 {
                bail!("`{p}::Move` must take exactly two fields (dx, dy) for `room.move(dx, dy)`, found {}", m.fields.len());
            }
            input_move = Some(());
        }
    }

    let mut options_ty = None;
    let mut options_required = false;
    if let Some(p) = &spec.options {
        let d = def(defs, p)?;
        let (name, fields) = parse_interface(d).with_context(|| format!("`{p}` is not a `#[derive(CygOptions)]` struct (`export interface X {{ … }}`): {d}"))?;
        o.push_str(&format!("\n/** Join options (`{p}`): `connect…Room(url, {{ options }})`. */\n{}\n", d.trim()));
        options_required = fields.iter().any(|f| !f.optional);
        options_ty = Some(name);
    }
    let hashes = render_hashes(spec, defs, &mut o)?;
    render_room(
        &RoomParts { server: server_tags, state: !spec.entities.is_empty() || !spec.singletons.is_empty(), client_first: client_tags.as_deref(), input_first: input_first.as_deref(), input_move: input_move.is_some(), predict_kind: if spec.input.is_some() { spec.entities.first().map(|(k, _)| k.as_str()) } else { None }, client: spec.client.is_some(), input: spec.input.is_some(), options: options_ty.as_deref(), options_required, hashes },
        spec,
        &mut o,
    );
    Ok(o)
}

/// `SCHEMA_HASHES` / `SCHEMA_HASH` from the schema JSON of the client / server / input enums. Returns the parts.
fn render_hashes(spec: &Spec, defs: &Defs, o: &mut String) -> Result<Vec<&'static str>> {
    let mut hashes: Vec<(&'static str, String)> = Vec::new();
    let mut server_schema: Option<&str> = None;
    for (part, _, path) in schema_paths(spec) {
        let json = def(defs, &schema_key(&path))?;
        if part == "server" {
            server_schema = Some(json);
        }
        hashes.push((part, fnv1a_hex(json)));
    }
    if hashes.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(json) = server_schema {
        o.push_str(&format!(
            "\n/** The server-message schema this file was generated from. `cyg-web` reads the 64-bit fields (`bigint`) of a JSON event with it: a JS number would round them above 2^53. */\nexport const SERVER_SCHEMA = {};\n",
            serde_json::to_string(json)?
        ));
    }
    let all = fnv1a_hex(&hashes.iter().map(|(p, h)| format!("{p}={h}")).collect::<Vec<_>>().join("|"));
    let union = hashes.iter().map(|(p, _)| format!("{p:?}")).collect::<Vec<_>>().join(" | ");
    let rows = hashes.iter().map(|(p, h)| format!("{p}: {h:?}")).collect::<Vec<_>>().join(", ");
    o.push_str(&format!(
        "\n// ---- schema handshake: the schemas this file was generated from ----\n/** Schema parts hashed (`cyg-web` hashes the schema JSON the server sends on join the same way). */\nexport type SchemaPart = {union};\nexport const SCHEMA_HASHES: Readonly<Record<SchemaPart, string>> = {{ {rows} }};\n/** One hash of all of them. */\nexport const SCHEMA_HASH = {all:?};\n/** Thrown on join when the server's schemas are not the ones this file was generated from. */\nexport class SchemaMismatchError extends Error {{\n  readonly part: SchemaPart | \"runtime\";\n  readonly expected: string;\n  readonly actual: string;\n  constructor(part: SchemaPart | \"runtime\", expected: string, actual: string) {{\n    super(`Schema mismatch — run cyg build (the server's ${{part}} schema is ${{actual}}, this client was generated from ${{expected}}; SCHEMA_HASH ${{SCHEMA_HASH}})`);\n    this.name = \"SchemaMismatchError\";\n    this.part = part;\n    this.expected = expected;\n    this.actual = actual;\n  }}\n}}\n"
    ));
    Ok(hashes.into_iter().map(|(p, _)| p).collect())
}

fn render_entities(spec: &Spec, defs: &Defs, o: &mut String) -> Result<()> {
    let kinds: Vec<&str> = spec.entities.iter().map(|(k, _)| k.as_str()).collect();
    let quoted = |v: &[&str]| if v.is_empty() { "never".to_string() } else { v.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().join(" | ") };
    let singles: Vec<&str> = spec.singletons.iter().map(|(k, _)| k.as_str()).collect();
    let n = kinds.len();
    o.push_str(&format!(
        "\n// ---- entities: one block of `SPAN` ids per kind, then the singletons ----\n/** A block of ids per kind of entity (`SPAN` each). */\nexport const SPAN = 0x1_0000;\nexport type Kind = {};\n/** Block number → kind. */\nexport const KIND_OF_BLOCK: Kind[] = [{}];\n",
        quoted(&kinds),
        kinds.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().join(", "),
    ));
    if !singles.is_empty() {
        o.push_str(&format!("export type Singleton = {};\n", quoted(&singles)));
    }
    for (i, s) in singles.iter().enumerate() {
        o.push_str(&format!("export const {}_ID = {n} * SPAN + {i};\n", upper(s)));
    }
    let single_arms: String = singles.iter().map(|s| format!("  if (eid === {}_ID) return {s:?};\n", upper(s))).collect();
    let ret = if singles.is_empty() { "Kind" } else { "Kind | Singleton" };
    o.push_str(&format!(
        "export const kindOf = (eid: number): {ret} | null => {{\n  if (eid < 0) return null;\n{single_arms}  return KIND_OF_BLOCK[Math.floor(eid / SPAN)] ?? null;\n}};\n/** The index inside the kind's block (the map key is its string). */\nexport const indexOf = (eid: number) => eid % SPAN;\nexport const eidOf = (kind: Kind, index: number) => KIND_OF_BLOCK.indexOf(kind) * SPAN + index;\n\n/** A plain `\"name\"` (client name == wire name, a number) or `[client name, wire name, conv?]`: `conv` is `\"b\"` for a boolean and `\"s\"` for a string. */\nexport type Field = string | readonly [client: string, wire: string, conv?: \"b\" | \"s\"];\n",
    ));
    let mut tables = Vec::new();
    let mut renamed: Vec<(String, String)> = Vec::new();
    let mut entity_types: Vec<(String, String)> = Vec::new();
    for (kind, path) in spec.entities.iter().chain(&spec.singletons) {
        let (name, fields) = interface_of(defs, path)?;
        let body: Vec<String> = fields.iter().map(|f| format!("  {}{}: {};", f.name, if f.optional { "?" } else { "" }, f.ty)).collect();
        o.push_str(&format!("\n/** `{path}`: wire field names. */\nexport interface {name} {{\n{}\n}}\n", body.join("\n")));
        for f in &fields {
            let c = camel(&f.name);
            if c != f.name && !renamed.iter().any(|(k, _)| *k == c) {
                renamed.push((c, f.name.clone()));
            }
        }
        let same = fields.iter().all(|f| camel(&f.name) == f.name);
        let cbody: Vec<String> = fields.iter().map(|f| format!("  {}{}: {};", camel(&f.name), if f.optional { "?" } else { "" }, f.ty)).collect();
        if same {
            o.push_str(&format!("/** `{kind}` as the client decodes it (every wire name is already camelCase). */\nexport type {name}Entity = {name};\n"));
        } else {
            o.push_str(&format!("/** `{kind}` as the client decodes it: camelCase names, the wire types. */\nexport interface {name}Entity {{\n{}\n}}\n", cbody.join("\n")));
        }
        entity_types.push((kind.clone(), format!("{name}Entity")));
        let konst = format!("{}_FIELDS", upper(kind));
        o.push_str(&format!("export const {konst}: Field[] = {};\n", field_table(&fields)));
        tables.push((kind.clone(), konst));
    }
    let rows = |it: &[(String, String)]| it.iter().map(|(k, c)| format!("  {k}: {c},")).collect::<Vec<_>>().join("\n");
    o.push_str(&format!("\nexport const FIELDS: Record<Kind, Field[]> = {{\n{}\n}};\n", rows(&tables[..n])));
    let names: Vec<String> = renamed.iter().map(|(c, w)| format!("{c}: {w:?}")).collect();
    o.push_str(&format!("/** Client field name → wire name, where they differ (`room.sample(eid, wireName[field], t)`). */\nexport const WIRE_NAME: Record<string, string> = {{ {} }};\n", names.join(", ")));
    if !singles.is_empty() {
        o.push_str(&format!("export const SINGLETON_FIELDS: Record<Singleton, Field[]> = {{\n{}\n}};\n", rows(&tables[n..])));
    }

    // the typed state: `EntityOf<K>`, `FieldOf<K>`, `GameState`, `StateHooks`
    let all_keys = if singles.is_empty() { "Kind" } else { "Kind | Singleton" };
    let types: Vec<String> = entity_types.iter().map(|(k, t)| format!("  {k}: {t};")).collect();
    let single_part = if singles.is_empty() { String::new() } else { " & { [K in Singleton]: E[K] }".to_string() };
    o.push_str(&format!(
        "\n// ---- the typed state ----\n/** Every entity kind and singleton → the object the client decodes it into. */\nexport interface EntityTypes {{\n{}\n}}\n/** The decoded entity of `K`. */\nexport type EntityOf<K extends {all_keys}> = EntityTypes[K];\n/** The field names of `K` (client names: `yawRate`, not `yaw_rate`). */\nexport type FieldOf<K extends {all_keys}> = Extract<keyof EntityTypes[K], string>;\n/** The names of `E`'s numeric fields (what a sampled / smoothed read can ask for). */\nexport type NumKeys<E> = {{ [F in Extract<keyof E, string>]: E[F] extends number ? F : never }}[Extract<keyof E, string>];\n/** What the client holds per kind (`E` swaps in the game's own entity types): a map per kind{}. */\nexport type GameState<E extends {{ [K in {all_keys}]: unknown }} = EntityTypes> = {{ [K in Kind]: Map<string, E[K]> }}{single_part};\n/** Typed state callbacks: `onAdd` (also for what is already there), `onChange` (after a patch changed it), `onRemove`, `listen` (one field). */\nexport interface StateHooks<E extends {{ [K in {all_keys}]: unknown }} = EntityTypes> {{\n  onAdd<K extends Kind>(kind: K, fn: (entity: E[K], key: string) => void): void;\n  onChange<K extends Kind>(kind: K, fn: (entity: E[K], key: string) => void): void;\n  onRemove<K extends Kind>(kind: K, fn: (entity: E[K], key: string) => void): void;\n  /** Call `fn(value, previous)` whenever `entity.field` changes, and once right away with the current value when the server already sent the entity; returns the unsubscriber. */\n  listen<T extends object, F extends Extract<keyof T, string>>(entity: T, field: F, fn: (value: T[F], previous: T[F]) => void): () => void;\n}}\n",
        types.join("\n"),
        if singles.is_empty() { "" } else { ", plus the singletons" },
    ));
    let table: Vec<String> = singles.iter().map(|s| format!("{s}: [{}_ID, {}_FIELDS]", upper(s), upper(s))).collect();
    o.push_str(&format!("{STATE_HELPERS_HEAD}const SINGLETON_TABLE: Record<string, readonly [id: number, fields: Field[]]> = {{ {} }};\n{STATE_HELPERS}", table.join(", ")));
    Ok(())
}

/// Module-level helpers of the decoded state (what `room.state` is built from).
const STATE_HELPERS_HEAD: &str = "\n// ---- decoding: the wire entities into `room.state` ----\n";
const STATE_HELPERS: &str = r##"type StateCb = (value: any, key: string) => void;
type Watch = (value: any, previous: any) => void;
/** A wire value as the client's (`b`: boolean). */
const convertField = (v: unknown, conv: string | undefined): unknown => (conv === "b" ? !!v : v);
/** An entity with every field at its zero value (`false`, `""`, `0`). */
function blankEntity(fields: Field[]): Record<string, any> {
  const o: Record<string, any> = {};
  for (const f of fields) {
    const [name, , conv] = typeof f === "string" ? [f, f, undefined] : f;
    o[name] = conv === "b" ? false : conv === "s" ? "" : 0;
  }
  return o;
}
function newGameState(): GameState {
  const st: Record<string, unknown> = {};
  for (const k of Object.keys(FIELDS)) st[k] = new Map();
  for (const [name, [, fields]] of Object.entries(SINGLETON_TABLE)) st[name] = blankEntity(fields);
  return st as unknown as GameState;
}
function pushCb<T>(table: Map<string, T[]>, key: string, fn: T) {
  let l = table.get(key);
  if (!l) table.set(key, (l = []));
  l.push(fn);
}
"##;

/// What `render_room` needs to know about the rest of the file.
struct RoomParts<'a> {
    server: bool,
    /// The file has entities / singletons: the room decodes `state`.
    state: bool,
    client_first: Option<&'a str>,
    input_first: Option<&'a str>,
    /// The input enum has a `Move(dx, dy)` variant: `room.move(dx, dy)` sends it.
    input_move: bool,
    /// Entity kind of the local player (the first `ts_entities` kind) when `room.predict` is generated.
    predict_kind: Option<&'a str>,
    client: bool,
    input: bool,
    /// Name of the join options interface.
    options: Option<&'a str>,
    options_required: bool,
    /// Schema parts hashed (`SCHEMA_HASHES`).
    hashes: Vec<&'static str>,
}

fn render_room(r: &RoomParts, spec: &Spec, o: &mut String) {
    let class = spec.room.as_deref().map_or("CygRoom".to_string(), |r| format!("{}Room", pascal(r)));
    let default_room = spec.room.as_deref().unwrap_or("");
    let mut ready = String::from("raw.sessionId !== undefined");
    if let Some(v) = r.input_first {
        ready.push_str(&format!(" && !!raw.input?.{v}"));
    }
    if let Some(v) = r.client_first {
        ready.push_str(&format!(" && !!raw.msg?.{v}"));
    }
    let start_predict = if r.predict_kind.is_some() {
        "    if (opts.predict) {\n      try {\n        await room.startPredict();\n      } catch (e) {\n        room.leave();\n        throw e;\n      }\n    }\n"
    } else {
        ""
    };
    let (opt_ty, opt_mark, opts_default) = match (r.options, r.options_required) {
        (Some(n), true) => (n.to_string(), "", ""),
        (Some(n), false) => (n.to_string(), "?", " = {}"),
        (None, _) => ("unknown".to_string(), "?", " = {}"),
    };
    let predict_opt = if r.predict_kind.is_some() { "; predict?: boolean" } else { "" };
    let join_opts = format!("{{ options{opt_mark}: {opt_ty}; room?: string; transport?: Transport; iceServers?: string[]; checkSchema?: boolean{predict_opt} }}");
    if r.predict_kind.is_some() {
        o.push_str("\n/** The predicted local player (`room.predict`): the same Rust step the server runs, in the browser. */\nexport interface RoomPredict {\n  /** The raw `cyg-web` prediction (`view()`, `fields`, …). */\n  readonly raw: Awaited<ReturnType<Room[\"predictWasm\"]>>;\n  /** Send command bytes (from `room.input.<Variant>(…)`) to the server and step the local prediction with them. */\n  command(bytes: Uint8Array, world?: unknown): number | undefined;\n  /** One `Move(dx, dy)` frame: sent to the server and stepped locally, the builder runs once. Throws when the input enum has no `Move`. */\n  move(dx: number, dy: number): void;\n}\n");
    }
    o.push_str(&format!(
        "\n// ---- the room ----\n/** The wrapped `cyg-web` room, for the engine's own netcode layer (interpolation, prediction, state decoding). Game code uses the typed `{class}` instead. @internal */\nexport function rawRoom(room: {class}): Room {{\n  return RAWS.get(room)!;\n}}\nconst RAWS = new WeakMap<object, Room>();\n\n/** A joined `{default_room}` room with the schemas of its Rust types: typed input, messages and server messages. The raw `cyg-web` room stays inside (see `rawRoom`). */\nexport class {class} {{\n  readonly #raw: Room;\n  #check = true;\n"
    ));
    if r.server {
        o.push_str("  private readonly handlers = new Map<string, Array<(m: any) => void>>();\n");
    }
    o.push_str("  constructor(raw: Room) {\n    this.#raw = raw;\n    RAWS.set(this, raw);\n");
    if r.server {
        o.push_str("    // `onEnum` decodes against the room's server-message schema (sent on join): `{ type, ...fields }`\n    raw.onEnum((m: ServerMsg) => { for (const fn of this.handlers.get(m.type) ?? []) fn(m); });\n    // `ctx.emit` / `ctx.broadcast` send the event as named JSON (`{ type, ...fields }`); the same typed handlers get it\n    raw.onAnyEvent((m: ServerMsg) => { for (const fn of this.handlers.get(m.type) ?? []) fn(m); });\n    raw.setEventSchema(SERVER_SCHEMA);\n");
    }
    o.push_str("  }\n  /** This player's session id. */\n  get sessionId(): string { return this.#raw.sessionId; }\n");
    if r.input {
        o.push_str("  /** Typed input senders (available once `ready()` resolved). */\n  get input(): InputApi { return this.#raw.input; }\n  /** Send a command built by `room.input.<Variant>(…)` to the server (`reliable` defaults to false). A predicted game hands the bytes to its prediction's `command(...)` instead, which sends them too. */\n  sendInput(command: Uint8Array, reliable = false): void { this.#raw.sendInput(command, reliable); }\n");
        if r.input_move {
            o.push_str("  /** Send one input frame: `room.sendInput(room.input.Move(dx, dy))`. */\n  move(dx: number, dy: number): void { this.sendInput(this.#raw.input.Move(dx, dy)); }\n");
        } else {
            o.push_str("  /** `room.move(dx, dy)` needs a `Move` variant in the input enum; this room has none, so calling it throws. */\n  move(_dx: number, _dy: number): void { throw new Error(\"room.move(dx, dy) needs a `Move` variant in the room's input enum (`ts_input`); use room.sendInput(room.input.<Variant>(...)) instead\"); }\n");
        }
    }
    if let Some(kind) = r.predict_kind {
        let mv = if r.input_move {
            "move: (dx, dy) => { pred.command(raw.input.Move(dx, dy), undefined); },"
        } else {
            "move: () => { throw new Error(\"room.predict.move(dx, dy) needs a `Move` variant in the room's input enum (`ts_input`); use room.predict.command(room.input.<Variant>(...)) instead\"); },"
        };
        o.push_str(&format!("  #pred?: RoomPredict;\n  /** The predicted local player: only after `{{ predict: true }}` (or `startPredict()`). `room.predict.move(dx, dy)` sends one Move frame and steps the local prediction. */\n  get predict(): RoomPredict {{\n    if (!this.#pred) throw new Error(\"prediction is off: join with {{ predict: true }} (or await room.startPredict())\");\n    return this.#pred;\n  }}\n  /** Load the prediction module the server announced when it seated us (`predict_wasm_url` in cyg.toml) and predict our own `{kind}` entity with it. `connect(url, {{ predict: true }})` calls this. */\n  async startPredict(): Promise<RoomPredict> {{\n    if (this.#pred) return this.#pred;\n    const raw = this.#raw;\n    const me = eidOf({kind:?}, Number(raw.sessionId));\n    await this.ready(8000, () => raw.state.entity(me) !== undefined);\n    const url = raw.predictWasmUrl;\n    if (!url) throw new Error(\"the server announced no prediction wasm: set `predict_wasm_url` in cyg.toml (e.g. \\\"/game.predict.wasm\\\")\");\n    const pred = await raw.predictWasm(me, url);\n    this.#pred = {{ raw: pred, command: (bytes, world) => pred.command(bytes, world), {mv} }};\n    return this.#pred;\n  }}\n"));
    }
    if r.client {
        o.push_str("  /** Typed client messages (available once `ready()` resolved). */\n  get msg(): ClientMsgApi { return this.#raw.msg; }\n");
    }
    if r.state {
        o.push_str(STATE_MEMBERS);
    }
    if r.server {
        o.push_str("  /** Handle a server message by its tag; the handler gets exactly that variant. */\n  onMessage<T extends ServerMsgTag>(tag: T, cb: (m: ServerMsgOf<T>) => void): void {\n    let l = this.handlers.get(tag);\n    if (!l) this.handlers.set(tag, (l = []));\n    l.push(cb);\n  }\n");
    }
    o.push_str("  /** Leave the room (`consented`: the seat is freed at once). */\n  leave(consented = true): void { this.#raw.leave(consented); }\n");
    if r.hashes.is_empty() {
        o.push_str("  /** No schema handshake: nothing in the spec has a schema. */\n  checkSchema(): void {}\n");
    } else {
        o.push_str(
            "  /** Throws a `SchemaMismatchError` when a schema the server announced is not the one `cyg.gen.ts` was generated from. Parts not yet received are skipped. (`checkSchema: false` in the join options turns it off, e.g. against a dev build with extra messages.) */\n  checkSchema(): void {\n    if (!this.#check) return;\n    const got = this.#raw.schemaHashes as Partial<Record<SchemaPart, string>> | undefined;\n    if (!got) throw new SchemaMismatchError(\"runtime\", SCHEMA_HASH, \"unknown (the cyg-web build predates the schema handshake)\");\n    for (const part of Object.keys(SCHEMA_HASHES) as SchemaPart[]) {\n      const actual = got[part];\n      if (actual !== undefined && actual !== SCHEMA_HASHES[part]) throw new SchemaMismatchError(part, SCHEMA_HASHES[part], actual);\n    }\n  }\n",
        );
    }
    o.push_str(&format!(
        "  /** Resolves once the room's typed schemas arrived (and `also()`, e.g. our own player in the state). Rejects with a `SchemaMismatchError` when a stale `cyg.gen.ts` meets a newer server. */\n  async ready(timeoutMs = 8000, also: () => boolean = () => true): Promise<void> {{\n    const raw = this.#raw;\n    const deadline = Date.now() + timeoutMs;\n    while (!({ready}) || !also()) {{\n      this.checkSchema();\n      if (Date.now() > deadline) throw new Error(\"the room never sent its schemas\");\n      await new Promise((r) => setTimeout(r, 15));\n    }}\n    this.checkSchema();\n  }}\n\n  /** Join (or create) the room: loads cyg-web, connects, and waits for the schemas. */\n  static async connect(baseUrl: string, opts: {join_opts}{opts_default}): Promise<{class}> {{\n    const room = await {class}.join(baseUrl, opts);\n    try {{\n      await room.ready();\n    }} catch (e) {{\n      room.leave(); // do not keep a seat this client cannot use\n      throw e;\n    }}\n{start_predict}    return room;\n  }}\n\n  /** Like `connect`, without waiting for the schemas. */\n  static async join(baseUrl: string, opts: {join_opts}{opts_default}): Promise<{class}> {{\n    await initCygWeb();\n    const client = new Client(baseUrl);\n    // WebRTC data channels when the browser has them and the server answers, else the game WebSocket.\n    client.setTransport(opts.transport ?? \"auto\");\n    if (opts.iceServers?.length) client.setIceServers(opts.iceServers);\n    const room = new {class}(await client.joinOrCreate(opts.room ?? {default_room:?}, JSON.stringify(opts.options ?? {{}})));\n    room.#check = opts.checkSchema ?? true;\n    return room;\n  }}\n}}\n\n/** `{class}.connect`. */\nexport const connect{class} = {class}.connect;\n"
    ));
}

/// The decoded state inside the generated room class: `room.state`, `onAdd` / `onChange` / `onRemove` / `listen`.
/// The wire is read lazily (the first `state` / hook call subscribes), so a game that decodes the raw room
/// itself (`rawRoom`) pays nothing for it.
const STATE_MEMBERS: &str = r##"
  // ---- the typed state, decoded from the wire on first use ----
  readonly #st: GameState = newGameState();
  readonly #live = new Map<number, { obj: Record<string, any>; view: any; kind: Kind; key: string }>();
  readonly #adds = new Map<string, StateCb[]>();
  readonly #changes = new Map<string, StateCb[]>();
  readonly #removes = new Map<string, StateCb[]>();
  readonly #watch = new WeakMap<object, Map<string, Watch[]>>();
  readonly #filled = new WeakSet<object>();
  #queued: any[] = [];
  #hooked = false;

  /** What the server synced, decoded and kept live: a `Map` per kind (key = the entity's index inside its id block) and one object per singleton. Updated in place on every state patch. */
  get state(): GameState {
    this.#hook();
    return this.#st;
  }
  /** Call `fn(entity, key)` for every entity of `kind` already here, and for each one added later. */
  onAdd<K extends Kind>(kind: K, fn: (entity: EntityTypes[K], key: string) => void): void {
    this.#hook();
    pushCb(this.#adds, kind, fn);
    for (const [k, v] of [...((this.#st as any)[kind] as Map<string, EntityTypes[K]>)]) fn(v, k);
  }
  /** Call `fn(entity, key)` after a state patch changed an entity of `kind`. */
  onChange<K extends Kind>(kind: K, fn: (entity: EntityTypes[K], key: string) => void): void {
    this.#hook();
    pushCb(this.#changes, kind, fn);
  }
  /** Call `fn(entity, key)` when an entity of `kind` is removed (the last value it had). */
  onRemove<K extends Kind>(kind: K, fn: (entity: EntityTypes[K], key: string) => void): void {
    this.#hook();
    pushCb(this.#removes, kind, fn);
  }
  /** Call `fn(value, previous)` whenever `entity.field` changes; returns the unsubscriber. When the server already sent this entity, `fn(current, current)` also fires once right away, so a late joiner starts from the state, not from the next change. */
  listen<T extends object, F extends Extract<keyof T, string>>(entity: T, field: F, fn: (value: T[F], previous: T[F]) => void): () => void {
    this.#hook();
    let m = this.#watch.get(entity);
    if (!m) this.#watch.set(entity, (m = new Map()));
    let l = m.get(field);
    if (!l) m.set(field, (l = []));
    const list = l;
    list.push(fn as Watch);
    if (this.#filled.has(entity)) fn(entity[field], entity[field]);
    return () => {
      const i = list.indexOf(fn as Watch);
      if (i >= 0) list.splice(i, 1);
    };
  }

  #hook(): void {
    if (this.#hooked) return;
    this.#hooked = true;
    const raw = this.#raw;
    raw.state.onAdd((view: any, id: number) => this.#added(id, view), true);
    raw.state.onRemove((_v: any, id: number) => this.#removed(id));
    raw.onStateChange(() => this.#patch());
  }
  #added(id: number, view: any): void {
    const kind = kindOf(id);
    if (!kind) return;
    const one = SINGLETON_TABLE[kind];
    if (one) {
      this.#fill((this.#st as any)[kind], view, one[1]);
      return;
    }
    const k = kind as Kind;
    const key = String(indexOf(id));
    const obj = blankEntity(FIELDS[k]);
    this.#fill(obj, view, FIELDS[k]);
    this.#live.set(id, { obj, view, kind: k, key });
    ((this.#st as any)[k] as Map<string, unknown>).set(key, obj);
    for (const fn of this.#adds.get(k) ?? []) fn(obj, key);
  }
  #removed(id: number): void {
    const e = this.#live.get(id);
    if (!e) return;
    this.#live.delete(id);
    ((this.#st as any)[e.kind] as Map<string, unknown>).delete(e.key);
    for (const fn of this.#removes.get(e.kind) ?? []) fn(e.obj, e.key);
  }
  /** Read `fields` of `view` into `obj`; returns whether any changed. Listener calls are queued for the end of the patch. */
  #fill(obj: Record<string, any>, view: any, fields: Field[]): boolean {
    const watch = this.#watch.get(obj);
    let changed = false;
    for (const f of fields) {
      const [name, wire, conv] = typeof f === "string" ? [f, f, undefined] : f;
      const raw = view.get(wire);
      if (raw === undefined) continue;
      this.#filled.add(obj);
      const v = convertField(raw, conv);
      const prev = obj[name];
      if (v === prev) continue;
      obj[name] = v;
      changed = true;
      const fns = watch?.get(name);
      if (fns?.length) this.#queued.push([...fns], v, prev);
    }
    return changed;
  }
  /** One state patch: refresh every live entity and singleton, then call the `onChange` / `listen` callbacks. */
  #patch(): void {
    for (const e of this.#live.values()) {
      if (!this.#fill(e.obj, e.view, FIELDS[e.kind])) continue;
      const fns = this.#changes.get(e.kind);
      if (fns?.length) this.#queued.push([...fns], e.obj, e.key);
    }
    for (const [name, [id, fields]] of Object.entries(SINGLETON_TABLE)) {
      const view = this.#raw.state.entity(id);
      if (view) this.#fill((this.#st as any)[name], view, fields);
    }
    const q = this.#queued;
    this.#queued = [];
    for (let i = 0; i < q.length; i += 3) for (const fn of q[i] as Array<(a: any, b: any) => void>) fn(q[i + 1], q[i + 2]);
  }
"##;

/// Parse `kind=rust::Path` entries.
pub fn parse_pairs(items: &[String], what: &str) -> Result<Vec<(String, String)>> {
    items
        .iter()
        .map(|s| match s.split_once('=') {
            Some((k, t)) if !k.trim().is_empty() && !t.trim().is_empty() => Ok((k.trim().to_string(), t.trim().to_string())),
            _ => bail!("`{what}` entries look like \"players=my_room::state::PlayerSt\", got {s:?}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = r#"export type ServerMsg = { type: "Feed"; text: string; icon: string } | { type: "Standings"; ids: number[] } | { type: "Honk" };"#;
    const CLIENT: &str = r#"export type ClientMsg = { type: "Honk" } | { type: "Spectate"; target: number };"#;
    const INPUT: &str = r#"export type Cmd = { type: "Frame"; mx: number; aim: number; pos: { x: number; y: number } };"#;
    const PLAYER: &str = "export interface PlayerSt { x: number; yaw_rate: number; grounded: boolean; name: string; }";
    const ROUND: &str = "export interface RoundSt { phase: number; go_at: number; }";
    const OPTS: &str = "export interface Opts { name?: string; look?: number; }";
    const CLIENT_JSON: &str = r#"[["Honk",[]],["Spectate",[["target","i32"]]]]"#;
    const SERVER_JSON: &str = r#"[["Feed",[["text","str"]]]]"#;
    const INPUT_JSON: &str = r#"[["Frame",[["mx","i8"]]]]"#;

    fn spec() -> Spec {
        Spec {
            web: "./web/cyg_web.js".into(),
            room: Some("town".into()),
            server: Some("g::ServerMsg".into()),
            client: Some("g::ClientMsg".into()),
            input: Some("g::Cmd".into()),
            options: Some("g::Opts".into()),
            entities: vec![("players".into(), "g::PlayerSt".into())],
            singletons: vec![("round".into(), "g::RoundSt".into())],
        }
    }

    fn defs() -> Defs {
        [
            ("g::ServerMsg", SERVER), ("g::ClientMsg", CLIENT), ("g::Cmd", INPUT), ("g::PlayerSt", PLAYER), ("g::RoundSt", ROUND), ("g::Opts", OPTS),
            ("schema:g::ClientMsg", CLIENT_JSON), ("schema:g::ServerMsg", SERVER_JSON), ("schema:g::Cmd", INPUT_JSON),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn parses_unions_with_nested_types() {
        let (n, vs) = parse_union(INPUT).unwrap();
        assert_eq!(n, "Cmd");
        assert_eq!(vs[0].tag, "Frame");
        assert_eq!(vs[0].fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["mx", "aim", "pos"]);
        assert_eq!(vs[0].fields[2].ty, "{ x: number; y: number }");
        let (_, vs) = parse_union(SERVER).unwrap();
        assert_eq!(vs.iter().map(|v| v.tag.as_str()).collect::<Vec<_>>(), ["Feed", "Standings", "Honk"]);
        assert_eq!(vs[1].fields[0].ty, "number[]");
        assert!(vs[2].fields.is_empty());
    }

    #[test]
    fn parses_interfaces() {
        let (n, f) = parse_interface(PLAYER).unwrap();
        assert_eq!((n.as_str(), f.len()), ("PlayerSt", 4));
        assert_eq!(f[2], Field { name: "grounded".into(), ty: "boolean".into(), optional: false });
        assert!(parse_interface("export type X = { type: \"A\" };").is_none());
    }

    #[test]
    fn case_helpers() {
        assert_eq!(camel("yaw_rate"), "yawRate");
        assert_eq!(camel("zx0"), "zx0");
        assert_eq!(pascal("town"), "Town");
        assert_eq!(pascal("my_room"), "MyRoom");
        assert_eq!(upper("players"), "PLAYERS");
    }

    #[test]
    fn renders_blocks_tables_messages_and_the_room() {
        let t = render(&spec(), &defs()).unwrap();
        assert!(t.contains("import init, { Client, type Room } from \"./web/cyg_web.js\";"), "{t}");
        assert!(t.contains("export type Kind = \"players\";"));
        assert!(t.contains("export const ROUND_ID = 1 * SPAN + 0;"));
        assert!(t.contains("if (eid === ROUND_ID) return \"round\";"));
        assert!(t.contains("[\"yawRate\", \"yaw_rate\"]"));
        assert!(t.contains("  \"x\",\n") && !t.contains("[\"x\", \"x\"]"), "{t}");
        assert!(t.contains("export type RoundStEntity") == false);
        assert!(t.contains("[\"grounded\", \"grounded\", \"b\"]"));
        assert!(t.contains("[\"name\", \"name\", \"s\"]"));
        assert!(t.contains("WIRE_NAME: Record<string, string> = { yawRate: \"yaw_rate\", goAt: \"go_at\" };"), "{t}");
        assert!(t.contains("export const SINGLETON_FIELDS: Record<Singleton, Field[]> = {\n  round: ROUND_FIELDS,"));
        assert!(t.contains("export const SERVER_MSG_TAGS = [\"Feed\", \"Standings\", \"Honk\"] as const;"));
        assert!(t.contains("export type ServerMsgOf<T extends ServerMsgTag>"));
        assert!(t.contains("  Spectate(m: { target: number }): void;"));
        assert!(t.contains("  Honk(): void;"));
        assert!(t.contains("  Frame(mx: number, aim: number, pos: { x: number; y: number }): Uint8Array;"));
        assert!(t.contains("export class TownRoom {"));
        assert!(t.contains("!!raw.input?.Frame && !!raw.msg?.Honk"));
        assert!(t.contains("sendInput(command: Uint8Array, reliable = false): void { this.#raw.sendInput(command, reliable); }"), "room.sendInput sends what room.input.X builds");
        assert!(t.contains("move(_dx: number, _dy: number): void { throw new Error("), "no Move variant: room.move fails loudly, never a silent no-op");
        assert!(t.contains("export interface RoomPredict {"), "{t}");
        assert!(t.contains("predict?: boolean }"), "join option");
        assert!(t.contains("if (opts.predict) {\n      try {\n        await room.startPredict();"), "predict: true wires it on connect");
        assert!(t.contains("raw.predictWasmUrl"), "the wasm url comes from the join response");
        assert!(t.contains("eidOf(\"players\", Number(raw.sessionId))"), "our own entity");
        assert!(t.contains("move: () => { throw new Error(\"room.predict.move(dx, dy) needs a `Move` variant"), "no Move: predict.move fails loudly");
        assert!(t.contains("if (this.#filled.has(entity)) fn(entity[field], entity[field]);"), "listen reports the current value on subscribe");
        assert!(t.contains("onMessage<T extends ServerMsgTag>"));
        assert!(t.contains("raw.onAnyEvent((m: ServerMsg)"), "ctx.emit / ctx.broadcast JSON events reach the typed handlers");
        assert!(t.contains("export const connectTownRoom = TownRoom.connect;"));
        assert!(t.contains("opts.room ?? \"town\""));
    }

    fn set(d: &mut Defs, k: &str, v: &str) {
        d.retain(|(a, _)| a != k);
        d.push((k.into(), v.into()));
    }

    #[test]
    fn room_move_sends_one_move_input_frame() {
        let mut d = defs();
        set(&mut d, "g::Cmd", r#"export type Cmd = { type: "Move"; dx: number; dy: number };"#);
        set(&mut d, "schema:g::Cmd", r#"[["Move",[["dx","i8"],["dy","i8"]]]]"#);
        let t = render(&spec(), &d).unwrap();
        assert!(t.contains("move(dx: number, dy: number): void { this.sendInput(this.#raw.input.Move(dx, dy)); }"), "{t}");
        assert_eq!(t.matches("this.#raw.input.Move(").count(), 1, "one builder call per move");
        assert!(!t.contains("move(_dx"));
        assert!(t.contains("move: (dx, dy) => { pred.command(raw.input.Move(dx, dy), undefined); },"), "predict.move: send and step in one call");
        assert_eq!(t.matches("raw.input.Move(").count(), 2, "one builder call each in room.move and room.predict.move");
        // a Move with the wrong arity is a generation error
        set(&mut d, "g::Cmd", r#"export type Cmd = { type: "Move"; dx: number };"#);
        assert!(render(&spec(), &d).is_err());
    }

    #[test]
    fn renders_the_typed_state() {
        let t = render(&spec(), &defs()).unwrap();
        assert!(t.contains("export interface PlayerStEntity {\n  x: number;\n  yawRate: number;"), "{t}");
        assert!(t.contains("export interface EntityTypes {\n  players: PlayerStEntity;\n  round: RoundStEntity;\n}"), "{t}");
        assert!(t.contains("export type EntityOf<K extends Kind | Singleton> = EntityTypes[K];"));
        assert!(t.contains("export type FieldOf<K extends Kind | Singleton> = Extract<keyof EntityTypes[K], string>;"));
        assert!(t.contains("{ [K in Kind]: Map<string, E[K]> } & { [K in Singleton]: E[K] };"), "{t}");
        assert!(t.contains("onAdd<K extends Kind>(kind: K, fn: (entity: E[K], key: string) => void): void;"));
        assert!(t.contains("onChange<K extends Kind>") && t.contains("onRemove<K extends Kind>") && t.contains("listen<T extends object"));
    }

    #[test]
    fn the_room_class_holds_the_decoded_state() {
        let t = render(&spec(), &defs()).unwrap();
        assert!(t.contains("const SINGLETON_TABLE: Record<string, readonly [id: number, fields: Field[]]> = { round: [ROUND_ID, ROUND_FIELDS] };"), "{t}");
        for needle in [
            "  get state(): GameState {",
            "  onAdd<K extends Kind>(kind: K, fn: (entity: EntityTypes[K], key: string) => void): void {",
            "  onChange<K extends Kind>(",
            "  onRemove<K extends Kind>(",
            "  listen<T extends object, F extends Extract<keyof T, string>>(entity: T, field: F",
            "raw.state.onAdd((view: any, id: number) => this.#added(id, view), true);",
            "raw.onStateChange(() => this.#patch());",
        ] {
            assert!(t.contains(needle), "{needle}");
        }
        // the members are inside the class, before `leave`
        let (class, state, leave) = (t.find("export class TownRoom {").unwrap(), t.find("get state(): GameState").unwrap(), t.find("leave(consented").unwrap());
        assert!(class < state && state < leave);
        // no entities, no state members
        let s = Spec { web: "cyg-web".into(), ..Spec::default() };
        assert!(!render(&s, &vec![]).unwrap().contains("get state()"));
        // singletons only: still a state
        let s = Spec { singletons: spec().singletons, ..s };
        let t = render(&s, &defs()).unwrap();
        assert!(t.contains("get state(): GameState") && t.contains("SINGLETON_TABLE"));
    }

    #[test]
    fn renders_typed_join_options() {
        let t = render(&spec(), &defs()).unwrap();
        assert!(t.contains("export interface Opts { name?: string; look?: number; }"));
        assert!(t.contains("opts: { options?: Opts; room?: string;"), "{t}");
        assert!(!t.contains("options?: unknown"));
        // a required field makes the options required
        let mut d = defs();
        d.iter_mut().find(|(p, _)| p == "g::Opts").unwrap().1 = "export interface Opts { name: string; }".into();
        let t = render(&spec(), &d).unwrap();
        assert!(t.contains("opts: { options: Opts; room?: string;"), "{t}");
        assert!(!t.contains("options: Opts; room?: string; transport?: Transport; iceServers?: string[] } = {}"));
        // none: unknown, as before
        let mut s = spec();
        s.options = None;
        assert!(render(&s, &defs()).unwrap().contains("options?: unknown"));
    }

    #[test]
    fn emits_the_schema_hashes_and_checks_them_on_join() {
        let t = render(&spec(), &defs()).unwrap();
        let h = |j: &str| fnv1a_hex(j);
        assert!(t.contains(&format!("SCHEMA_HASHES: Readonly<Record<SchemaPart, string>> = {{ msg: {:?}, server: {:?}, input: {:?} }};", h(CLIENT_JSON), h(SERVER_JSON), h(INPUT_JSON))), "{t}");
        assert!(t.contains("export type SchemaPart = \"msg\" | \"server\" | \"input\";"));
        assert!(t.contains("export const SCHEMA_HASH = \""));
        assert!(t.contains("Schema mismatch — run cyg build"));
        assert!(t.contains("throw new SchemaMismatchError(part, SCHEMA_HASHES[part], actual);"));
        // the server schema is handed to cyg-web, which reads `i64` / `u64` event fields as exact bigints
        assert!(t.contains("export const SERVER_SCHEMA = "), "{t}");
        assert!(t.contains("raw.setEventSchema(SERVER_SCHEMA);"), "{t}");
        assert!(t.contains("this.checkSchema();\n      if (Date.now() > deadline)"), "stale clients fail before the schema timeout");
        // another schema → another hash
        let mut d = defs();
        d.iter_mut().find(|(p, _)| p == "schema:g::Cmd").unwrap().1 = r#"[["Frame",[["mx","i16"]]]]"#.into();
        assert_ne!(render(&spec(), &d).unwrap(), t);
    }

    #[test]
    fn fnv_matches_cyg_web() {
        // the reference vectors of FNV-1a 64 (cyg-web hashes the schema text the server sends with the same function)
        assert_eq!(fnv1a_hex(""), "cbf29ce484222325");
        assert_eq!(fnv1a_hex("a"), "af63dc4c8601ec8c");
    }

    #[test]
    fn the_raw_room_is_private_to_the_wrapper() {
        let t = render(&spec(), &defs()).unwrap();
        assert!(t.contains("readonly #raw: Room;") && t.contains("export function rawRoom(room: TownRoom): Room"));
        assert!(!t.contains("readonly raw: Room") && t.contains("RAWS.set(this, raw);"));
        assert!(t.contains("get sessionId(): string") && t.contains("leave(consented = true)"));
    }

    #[test]
    fn minimal_spec_still_renders() {
        let s = Spec { web: "cyg-web".into(), ..Spec::default() };
        let t = render(&s, &vec![]).unwrap();
        assert!(t.contains("export class CygRoom {") && !t.contains("ServerMsgTag") && !t.contains("SPAN"));
    }

    #[test]
    fn a_missing_or_wrong_type_is_a_clear_error() {
        let mut s = spec();
        s.server = Some("g::Nope".into());
        let e = render(&s, &defs()).unwrap_err().to_string();
        assert!(e.contains("g::Nope"), "{e}");
        s.server = Some("g::PlayerSt".into());
        assert!(render(&s, &defs()).unwrap_err().to_string().contains("not an enum"));
    }

    #[test]
    fn pairs_need_a_name_and_a_path() {
        assert_eq!(parse_pairs(&["a=b::C".into()], "x").unwrap(), [("a".to_string(), "b::C".to_string())]);
        assert!(parse_pairs(&["nope".into()], "x").is_err());
    }
}
