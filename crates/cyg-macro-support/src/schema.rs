//! Schema JSON, TypeScript and metadata JSON, built with `serde_json` (never hand-escaped).

use serde_json::{Value, json};

/// A JSON string literal, escaped.
pub fn json_str(s: &str) -> String {
    Value::String(s.to_owned()).to_string()
}

/// A JSON object with keys in the given order (serde_json's own map would sort them).
pub fn json_object(pairs: &[(&str, Value)]) -> String {
    let body: Vec<String> = pairs.iter().map(|(k, v)| format!("{}:{v}", json_str(k))).collect();
    format!("{{{}}}", body.join(","))
}

/// One enum variant: its name and `(field, tag)` pairs.
pub struct Variant {
    pub name: String,
    pub fields: Vec<(String, String)>,
}

/// `[["Variant",[["field","tag"],..]],..]`
pub fn variants_schema(variants: &[Variant]) -> String {
    let all: Vec<Value> = variants
        .iter()
        .map(|v| {
            let fields: Vec<Value> = v.fields.iter().map(|(n, t)| json!([n, t])).collect();
            json!([v.name, fields])
        })
        .collect();
    Value::Array(all).to_string()
}

/// `export type Name = { type: "A" } | { type: "B"; x: number; ..};`
/// `variants` carry `(field, typescript type)` pairs.
pub fn ts_union(enum_name: &str, variants: &[Variant]) -> String {
    let arms: Vec<String> = variants
        .iter()
        .map(|v| {
            let tag = json_str(&v.name);
            if v.fields.is_empty() {
                format!("{{ type: {tag} }}")
            } else {
                let fields: Vec<String> = v.fields.iter().map(|(n, t)| format!("{n}: {t}")).collect();
                format!("{{ type: {tag}; {} }}", fields.join("; "))
            }
        })
        .collect();
    format!("export type {enum_name} = {};", arms.join(" | "))
}
