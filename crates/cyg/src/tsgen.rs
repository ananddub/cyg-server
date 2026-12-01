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
//! * `connect<Room>Room(baseUrl, opts)`: init + join + schema wait in one call.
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
    /// `(kind, rust type path)` in id-block order (block `n` holds ids `n * SPAN ..`).
    pub entities: Vec<(String, String)>,
    /// `(name, rust type path)`: one entity each, right after the last block (`round` → `ROUND_ID`).
    pub singletons: Vec<(String, String)>,
}

/// Every Rust type path the generator binary must call `ts_definition()` on.
pub fn type_paths(s: &Spec) -> Vec<String> {
    let mut v: Vec<String> = [&s.server, &s.client, &s.input].into_iter().flatten().cloned().collect();
    v.extend(s.entities.iter().chain(&s.singletons).map(|(_, t)| t.clone()));
    v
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
            format!("[{:?}, {:?}{conv}]", camel(&f.name), f.name)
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
        o.push_str(&format!("\n/** Typed input commands (`{p}`): `room.input.<Variant>(…)` returns the command's bytes. */\n{text}\n"));
        o.push_str("export interface InputApi {\n");
        for v in &vs {
            o.push_str(&format!("  {}({}): Uint8Array;\n", v.tag, params(&v.fields)));
        }
        o.push_str("}\n");
        input_first = vs.first().map(|v| v.tag.clone());
    }

    render_room(spec, server_tags, client_tags.as_deref(), input_first.as_deref(), spec.client.is_some(), spec.input.is_some(), &mut o);
    Ok(o)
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
        "export const kindOf = (eid: number): {ret} | null => {{\n  if (eid < 0) return null;\n{single_arms}  return KIND_OF_BLOCK[Math.floor(eid / SPAN)] ?? null;\n}};\n/** The index inside the kind's block (the map key is its string). */\nexport const indexOf = (eid: number) => eid % SPAN;\nexport const eidOf = (kind: Kind, index: number) => KIND_OF_BLOCK.indexOf(kind) * SPAN + index;\n\n/** `[client name, wire name, conv?]`: `conv` is `\"b\"` for a boolean and `\"s\"` for a string (numbers: none). */\nexport type Field = readonly [client: string, wire: string, conv?: \"b\" | \"s\"];\n",
    ));
    let mut tables = Vec::new();
    let mut renamed: Vec<(String, String)> = Vec::new();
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
    Ok(())
}

fn render_room(spec: &Spec, server: bool, client_first: Option<&str>, input_first: Option<&str>, client: bool, input: bool, o: &mut String) {
    let class = spec.room.as_deref().map_or("CygRoom".to_string(), |r| format!("{}Room", pascal(r)));
    let default_room = spec.room.as_deref().unwrap_or("");
    let mut ready = String::from("this.raw.sessionId !== undefined");
    if let Some(v) = input_first {
        ready.push_str(&format!(" && !!this.raw.input?.{v}"));
    }
    if let Some(v) = client_first {
        ready.push_str(&format!(" && !!this.raw.msg?.{v}"));
    }
    o.push_str(&format!("\n// ---- the room ----\n/** A joined `{default_room}` room with the schemas of its Rust types: typed input, messages and server messages. */\nexport class {class} {{\n  readonly raw: Room;\n"));
    if server {
        o.push_str("  private readonly handlers = new Map<string, Array<(m: any) => void>>();\n");
    }
    o.push_str("  constructor(raw: Room) {\n    this.raw = raw;\n");
    if server {
        o.push_str("    // `onEnum` decodes against the room's server-message schema (sent on join): `{ type, ...fields }`\n    raw.onEnum((m: ServerMsg) => { for (const fn of this.handlers.get(m.type) ?? []) fn(m); });\n");
    }
    o.push_str("  }\n");
    if input {
        o.push_str("  /** Typed input senders (available once `ready()` resolved). */\n  get input(): InputApi { return this.raw.input; }\n");
    }
    if client {
        o.push_str("  /** Typed client messages (available once `ready()` resolved). */\n  get msg(): ClientMsgApi { return this.raw.msg; }\n");
    }
    if server {
        o.push_str("  /** Handle a server message by its tag; the handler gets exactly that variant. */\n  onMessage<T extends ServerMsgTag>(tag: T, cb: (m: ServerMsgOf<T>) => void): void {\n    let l = this.handlers.get(tag);\n    if (!l) this.handlers.set(tag, (l = []));\n    l.push(cb);\n  }\n");
    }
    o.push_str(&format!(
        "  /** Resolves once the room's typed schemas arrived (and `also()`, e.g. our own player in the state). */\n  async ready(timeoutMs = 8000, also: () => boolean = () => true): Promise<void> {{\n    const deadline = Date.now() + timeoutMs;\n    while (!({ready}) || !also()) {{\n      if (Date.now() > deadline) throw new Error(\"the room never sent its schemas\");\n      await new Promise((r) => setTimeout(r, 15));\n    }}\n  }}\n\n  /** Join (or create) the room: loads cyg-web, connects, and waits for the schemas. */\n  static async connect(baseUrl: string, opts: {{ options?: unknown; room?: string; transport?: Transport; iceServers?: string[] }} = {{}}): Promise<{class}> {{\n    const room = await {class}.join(baseUrl, opts);\n    await room.ready();\n    return room;\n  }}\n\n  /** Like `connect`, without waiting for the schemas. */\n  static async join(baseUrl: string, opts: {{ options?: unknown; room?: string; transport?: Transport; iceServers?: string[] }} = {{}}): Promise<{class}> {{\n    await initCygWeb();\n    const client = new Client(baseUrl);\n    // WebRTC data channels when the browser has them and the server answers, else the game WebSocket.\n    client.setTransport(opts.transport ?? \"auto\");\n    if (opts.iceServers?.length) client.setIceServers(opts.iceServers);\n    return new {class}(await client.joinOrCreate(opts.room ?? {default_room:?}, JSON.stringify(opts.options ?? {{}})));\n  }}\n}}\n\n/** `{class}.connect`. */\nexport const connect{class} = {class}.connect;\n"
    ));
}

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

    fn spec() -> Spec {
        Spec {
            web: "./web/cyg_web.js".into(),
            room: Some("town".into()),
            server: Some("g::ServerMsg".into()),
            client: Some("g::ClientMsg".into()),
            input: Some("g::Cmd".into()),
            entities: vec![("players".into(), "g::PlayerSt".into())],
            singletons: vec![("round".into(), "g::RoundSt".into())],
        }
    }

    fn defs() -> Defs {
        [("g::ServerMsg", SERVER), ("g::ClientMsg", CLIENT), ("g::Cmd", INPUT), ("g::PlayerSt", PLAYER), ("g::RoundSt", ROUND)]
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
        assert!(t.contains("!!this.raw.input?.Frame && !!this.raw.msg?.Honk"));
        assert!(t.contains("onMessage<T extends ServerMsgTag>"));
        assert!(t.contains("export const connectTownRoom = TownRoom.connect;"));
        assert!(t.contains("opts.room ?? \"town\""));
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
