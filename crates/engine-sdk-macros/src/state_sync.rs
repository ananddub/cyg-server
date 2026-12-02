//! Codegen for `#[derive(StateSync)]` and `#[sync(unreliable)]` using `venial`.

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::quote;
use venial::{Attribute, Error, Fields, Item};

fn strip_generic_wrapper<'a>(s: &'a str, wrapper: &str) -> Option<&'a str> {
    let inner_start = s.find('<')?;
    if !s.ends_with('>') {
        return None;
    }
    let prefix = &s[..inner_start];
    let last_seg = prefix.rsplit("::").next().unwrap_or(prefix);
    if last_seg == wrapper {
        Some(&s[inner_start + 1..s.len() - 1])
    } else {
        None
    }
}

fn rust_state_ty_to_ts_str(compact: &str) -> String {
    match compact {
        "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "f32" | "f64" | "usize" | "isize" => {
            return "number".to_string();
        }
        // exact beyond 2^53, as `bigint`
        "i64" | "u64" => return "bigint".to_string(),
        "bool" => return "boolean".to_string(),
        "String" | "&str" => return "string".to_string(),
        "Vec2" | "glam::Vec2" => return "{ x: number; y: number }".to_string(),
        "Vec3" | "glam::Vec3" => return "{ x: number; y: number; z: number }".to_string(),
        _ => {}
    }
    if let Some(inner) = strip_generic_wrapper(compact, "Private")
        .or_else(|| strip_generic_wrapper(compact, "Nested"))
    {
        return rust_state_ty_to_ts_str(inner);
    }
    if let Some(inner) = strip_generic_wrapper(compact, "Option") {
        return format!("{} | undefined", rust_state_ty_to_ts_str(inner));
    }
    if let Some(inner) = strip_generic_wrapper(compact, "MapSchema") {
        let mut depth = 0usize;
        let mut split_at = inner.len();
        for (idx, ch) in inner.char_indices() {
            match ch {
                '<' | '(' | '[' => depth += 1,
                '>' | ')' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    split_at = idx;
                    break;
                }
                _ => {}
            }
        }
        let val_ty = &inner[..split_at];
        return format!("MapView<{}>", rust_state_ty_to_ts_str(val_ty));
    }
    if let Some(inner) = strip_generic_wrapper(compact, "ArraySchema")
        .or_else(|| strip_generic_wrapper(compact, "Vec"))
    {
        return format!("ArrayView<{}>", rust_state_ty_to_ts_str(inner));
    }
    if !compact.contains(['<', '>', '(', '[', '&']) {
        let ident = compact.rsplit("::").next().unwrap_or(compact);
        if !ident.is_empty() {
            return ident.to_string();
        }
    }
    "unknown".to_string()
}

fn rust_state_ty_to_ts(ty_tokens: &TokenStream) -> String {
    // A `Vec<T>` state field is an `ArrayView`, not the message wire's `T[]`.
    let basic = cyg_macro_support::ts_type(ty_tokens);
    if basic != "unknown" && cyg_macro_support::vec_element(ty_tokens).is_none() {
        return basic;
    }
    rust_state_ty_to_ts_str(&cyg_macro_support::type_key(ty_tokens))
}

struct FieldSyncOpts {
    reliable: bool,
    view_tag: Option<u8>,
}

struct StructSyncOpts {
    entity_secret: bool,
    /// Struct-level `default = "unreliable"`: the channel of fields with no explicit mark.
    default_reliable: bool,
}

fn parse_struct_opts(attrs: &[Attribute]) -> Result<StructSyncOpts, Error> {
    let mut opts = StructSyncOpts { entity_secret: false, default_reliable: true };
    for attr in attrs {
        if !attr.path.last().is_some_and(|p| p.to_string() == "sync") {
            continue;
        }
        let tokens = attr.value.get_value_tokens();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Punct(p) if p.as_char() == ',' => {
                    i += 1;
                }
                TokenTree::Ident(ident) if ident == "view_entity" => {
                    opts.entity_secret = true;
                    i += 1;
                }
                TokenTree::Ident(ident) if ident == "default" => {
                    let eq = matches!(tokens.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '=');
                    let val = match tokens.get(i + 2) {
                        Some(TokenTree::Literal(l)) => l.to_string(),
                        Some(TokenTree::Ident(l)) => l.to_string(),
                        _ => String::new(),
                    };
                    if !eq {
                        return Err(Error::new_at_tokens(
                            ident,
                            "expected `default = \"reliable\"` or `default = \"unreliable\"`",
                        ));
                    }
                    opts.default_reliable = match val.trim_matches('"') {
                        "reliable" => true,
                        "unreliable" => false,
                        _ => {
                            return Err(Error::new_at_tokens(
                                ident,
                                "`default` must be \"reliable\" or \"unreliable\"",
                            ));
                        }
                    };
                    i += 3;
                }
                other => {
                    return Err(Error::new_at_tokens(
                        other,
                        "unknown struct-level `#[sync(...)]` option; expected `view_entity` or `default = \"...\"`",
                    ));
                }
            }
        }
    }
    Ok(opts)
}

fn parse_field_opts(attrs: &[Attribute], default_reliable: bool) -> Result<FieldSyncOpts, Error> {
    let mut opts = FieldSyncOpts {
        reliable: default_reliable,
        view_tag: None,
    };

    for attr in attrs {
        if !attr.path.last().is_some_and(|p| p.to_string() == "sync") {
            continue;
        }
        let tokens = attr.value.get_value_tokens();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Punct(p) if p.as_char() == ',' => {
                    i += 1;
                }
                TokenTree::Ident(ident) if ident == "unreliable" => {
                    opts.reliable = false;
                    i += 1;
                }
                TokenTree::Ident(ident) if ident == "reliable" => {
                    opts.reliable = true;
                    i += 1;
                }
                TokenTree::Ident(ident) if ident == "view" => {
                    if matches!(tokens.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '=')
                    {
                        let Some(TokenTree::Literal(lit)) = tokens.get(i + 2) else {
                            return Err(Error::new_at_tokens(
                                ident,
                                "expected integer tag `0..64` after `view =`",
                            ));
                        };
                        let tag: u8 = lit.to_string().parse().map_err(|_| {
                            Error::new_at_tokens(lit, "view tag must be an integer `0..64`")
                        })?;
                        if tag >= 64 {
                            return Err(Error::new_at_tokens(
                                lit,
                                "view tag must be in `0..64`",
                            ));
                        }
                        opts.view_tag = Some(tag);
                        i += 3;
                    } else {
                        opts.view_tag = Some(0);
                        i += 1;
                    }
                }
                other => {
                    return Err(Error::new_at_tokens(
                        other,
                        "unknown `#[sync(...)]` option; expected `reliable`, `unreliable` or `view`",
                    ));
                }
            }
        }
    }

    Ok(opts)
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let s = match item {
        Item::Struct(s) => s,
        other => {
            return Error::new_at_tokens(other, "StateSync only supports structs")
                .to_compile_error();
        }
    };
    let named = match &s.fields {
        Fields::Named(named) => named,
        _ => {
            return Error::new_at_span(
                Span::call_site(),
                "StateSync only supports structs with named fields",
            )
            .to_compile_error();
        }
    };

    let struct_opts = match parse_struct_opts(&s.attributes) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error(),
    };
    let entity_secret = struct_opts.entity_secret;

    let name = &s.name;
    let field_count = named.fields.len();

    let mut desc_entries = Vec::with_capacity(field_count);
    let mut reg_children = Vec::with_capacity(field_count);
    let mut meta_entries = Vec::with_capacity(field_count);
    let mut guards = Vec::with_capacity(field_count);
    let mut diff_arms = Vec::with_capacity(field_count);
    let mut snap_arms = Vec::with_capacity(field_count);
    let mut priv_diff_arms = Vec::with_capacity(field_count);
    let mut priv_snap_arms = Vec::with_capacity(field_count);
    let mut view_diff_arms = Vec::new();
    let mut view_snap_arms = Vec::new();
    let mut ts_fields = Vec::with_capacity(field_count);
    let mut view_getters = Vec::with_capacity(field_count);

    let view_getter_for = |field_name: &str, ty_tokens: &TokenStream| -> Option<String> {
        let compact = cyg_macro_support::type_key(ty_tokens);
        let inner = compact
            .strip_prefix("Private<")
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(compact.as_str());
        // `EntityView` exposes synced values as plain properties (`view.hp`), so the
        // wrapper reads them directly; there are no `getI32`-style methods on it.
        let (ty, default) = match inner {
            "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "f32" | "f64" => ("number", "0"),
            "i64" | "u64" => ("bigint", "0n"),
            "bool" => ("boolean", "false"),
            "String" => ("string", "\"\""),
            "Vec2" | "glam::Vec2" => ("{ x: number; y: number }", "{ x: 0, y: 0 }"),
            "Vec3" | "glam::Vec3" => ("{ x: number; y: number; z: number }", "{ x: 0, y: 0, z: 0 }"),
            _ => return None,
        };
        Some(format!(
            "  get {field_name}(): {ty} {{ return this.raw.{field_name} ?? {default}; }}"
        ))
    };

    for (idx, (f, _)) in named.fields.iter().enumerate() {
        let ident = &f.name;
        let ty = &f.ty;
        let opts = match parse_field_opts(&f.attributes, struct_opts.default_reliable) {
            Ok(opts) => opts,
            Err(e) => return e.to_compile_error(),
        };
        let reliable = opts.reliable;
        let name_str = ident.to_string();
        let ty_tokens = quote! { #ty };
        ts_fields.push(format!("{name_str}: {};", rust_state_ty_to_ts(&ty_tokens)));
        if let Some(getter) = view_getter_for(&name_str, &ty_tokens) {
            view_getters.push(getter);
        }

        let is_private = cyg_macro_support::type_key(&ty_tokens).starts_with("Private<")
            || cyg_macro_support::type_key(&ty_tokens).contains("::Private<");
        // The public/private split happens here, at expansion time; this guards aliases.
        guards.push(if is_private {
            quote! { const _: () = assert!(<#ty as engine_sdk::state::SyncField>::IS_PRIVATE, "`Private<T>` field type must be spelled `Private<..>` directly"); }
        } else {
            quote! { const _: () = assert!(!<#ty as engine_sdk::state::SyncField>::IS_PRIVATE, "`Private<T>` field type must be spelled `Private<..>` directly"); }
        });
        desc_entries.push(quote! { (#name_str, #reliable) });
        meta_entries.push(quote! {
            engine_sdk::state::FieldMeta { name: #name_str, kind: <#ty as engine_sdk::state::SyncField>::KIND, reliable: #reliable }
        });
        reg_children.push(quote! {
            <#ty as SyncField>::register_children();
        });

        if let Some(tag) = opts.view_tag {
            let bit = 1u64 << tag;
            // View-tagged fields are excluded from global broadcast and routed via StateView.
            diff_arms.push(quote! {
                if !SyncField::field_eq(&self.#ident, &prev.#ident) {
                    prev.#ident.clone_from(&self.#ident);
                }
            });
            view_diff_arms.push(quote! {
                if (tag_mask & #bit) != 0 && !SyncField::field_eq(&self.#ident, &prev.#ident) {
                    engine_sdk::state::emit_field(rel, unrel, #reliable, entity_id, ids[#idx], &self.#ident);
                }
            });
            view_snap_arms.push(quote! {
                if (tag_mask & #bit) != 0 {
                    engine_sdk::state::emit_field_snapshot(buf, entity_id, ids[#idx], &self.#ident);
                }
            });
        } else if is_private {
            priv_diff_arms.push(quote! {
                changed |= SyncField::sync_private(
                    &self.#ident,
                    entity_id,
                    ids[#idx],
                    #reliable,
                    force,
                    &mut prev.#ident,
                    scratch,
                    net,
                );
            });
            priv_snap_arms.push(quote! {
                SyncField::snapshot_private(&self.#ident, entity_id, ids[#idx], pid, buf);
            });
        } else {
            diff_arms.push(quote! {
                if !SyncField::field_eq(&self.#ident, &prev.#ident) {
                    engine_sdk::state::emit_field(rel, unrel, #reliable, entity_id, ids[#idx], &self.#ident);
                    prev.#ident.clone_from(&self.#ident);
                } else {
                    SyncField::diff_children(&self.#ident, &mut prev.#ident, rel, unrel);
                }
            });
            snap_arms.push(quote! {
                engine_sdk::state::emit_field_snapshot(buf, entity_id, ids[#idx], &self.#ident);
            });
        }
    }

    let view_methods = if view_diff_arms.is_empty() {
        quote! {}
    } else {
        quote! {
            #[inline]
            fn has_view_fields() -> bool {
                true
            }

            fn diff_view(
                &self,
                entity_id: i32,
                prev: &Self,
                tag_mask: u64,
                rel: &mut Vec<u8>,
                unrel: &mut Vec<u8>,
            ) {
                use engine_sdk::state::SyncField;
                let ids = Self::__cyg_field_ids();
                #(#view_diff_arms)*
            }

            #[cold]
            fn snapshot_view_into(
                &self,
                entity_id: i32,
                tag_mask: u64,
                buf: &mut Vec<u8>,
            ) {
                use engine_sdk::state::SyncField;
                let ids = Self::__cyg_field_ids();
                #(#view_snap_arms)*
            }
        }
    };

    let ts_def = format!("export interface {name} {{ {} }}", ts_fields.join(" "));
    let ts_view = format!(
        "export class {name}View {{\n  constructor(public readonly raw: CygEntityViewLike) {{}}\n  get id(): number {{ return this.raw.id; }}\n{}\n  listen<K extends keyof {name} & string>(field: K, cb: (value: {name}[K], previous: {name}[K] | undefined) => void, immediate = true): () => void {{ return this.raw.listen(field as string, cb as (value: any, previous: any) => void, immediate); }}\n}}",
        view_getters.join("\n")
    );

    quote! {
        #(#guards)*

        impl #name {
            /// Name, wire kind and channel of every synced field: the single source of
            /// `descriptor()`, id registration and the TypeScript definition.
            const __CYG_FIELDS: [engine_sdk::state::FieldMeta; #field_count] = [ #(#meta_entries),* ];
            const __CYG_DESC: [(&'static str, bool); #field_count] = [ #(#desc_entries),* ];

            #[inline]
            fn __cyg_field_ids() -> &'static [u8; #field_count] {
                static FIELD_IDS: engine_sdk::state::SdkOnce<[u8; #field_count]> =
                    engine_sdk::state::SdkOnce::new();
                FIELD_IDS.get_or_init(|| {
                    engine_sdk::state::register_meta(&Self::__CYG_FIELDS)
                })
            }
        }

        impl engine_sdk::StateSync for #name {
            const ENTITY_SECRET: bool = #entity_secret;

            fn descriptor() -> &'static [(&'static str, bool)] {
                &Self::__CYG_DESC
            }

            fn ts_definition() -> &'static str {
                #ts_def
            }

            fn ts_view_class() -> &'static str {
                #ts_view
            }

            #view_methods

            #[cold]
            fn register() {
                use engine_sdk::state::SyncField;
                let _ = Self::__cyg_field_ids();
                #(#reg_children)*
            }

            fn diff_and_sync(
                &self,
                entity_id: i32,
                prev: &mut Self,
                rel: &mut Vec<u8>,
                unrel: &mut Vec<u8>,
            ) {
                use engine_sdk::state::SyncField;
                let ids = Self::__cyg_field_ids();
                #(#diff_arms)*
            }

            fn flush_private(
                &self,
                entity_id: i32,
                force: bool,
                prev: &mut Self,
                scratch: &mut Vec<u8>,
                net: &engine_sdk::NetCtx,
            ) -> bool {
                use engine_sdk::state::SyncField;
                let ids = Self::__cyg_field_ids();
                let mut changed = false;
                #(#priv_diff_arms)*
                changed
            }

            #[cold]
            fn snapshot_into(&self, entity_id: i32, buf: &mut Vec<u8>) {
                use engine_sdk::state::SyncField;
                let ids = Self::__cyg_field_ids();
                #(#snap_arms)*
            }

            #[cold]
            fn snapshot_private_into(&self, entity_id: i32, pid: i32, buf: &mut Vec<u8>) {
                use engine_sdk::state::SyncField;
                let ids = Self::__cyg_field_ids();
                #(#priv_snap_arms)*
            }
        }

        impl engine_sdk::MapValue for #name {
            const KIND: u8 = engine_sdk::state::KIND_REF;
            const ALLOC_ENTRY_NODE: bool = true;

            #[inline]
            fn encode_map_value(&self, node_id: i32, out: &mut Vec<u8>) {
                out.extend_from_slice(&node_id.to_le_bytes());
            }

            #[inline]
            fn map_value_eq(&self, _other: &Self) -> bool {
                true
            }

            fn register_map_children() {
                <Self as engine_sdk::StateSync>::register();
            }

            fn encode_map_children_snapshot(&self, node_id: i32, out: &mut Vec<u8>) {
                <Self as engine_sdk::StateSync>::snapshot_into(self, node_id, out);
            }

            fn diff_map_children(
                &self,
                node_id: i32,
                prev: &mut Self,
                rel: &mut Vec<u8>,
                unrel: &mut Vec<u8>,
            ) {
                <Self as engine_sdk::StateSync>::diff_and_sync(self, node_id, prev, rel, unrel);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_mapping() {
        assert_eq!(rust_state_ty_to_ts_str("u32"), "number");
        assert_eq!(rust_state_ty_to_ts_str("u64"), "bigint");
        assert_eq!(rust_state_ty_to_ts_str("i64"), "bigint");
        assert_eq!(rust_state_ty_to_ts_str("Option<u64>"), "bigint | undefined");
        assert_eq!(rust_state_ty_to_ts_str("Option<String>"), "string | undefined");
        assert_eq!(rust_state_ty_to_ts_str("Private<f32>"), "number");
        assert_eq!(rust_state_ty_to_ts_str("Vec<bool>"), "ArrayView<boolean>");
        assert_eq!(rust_state_ty_to_ts_str("MapSchema<Vec2,u32>"), "MapView<{ x: number; y: number }>");
        assert_eq!(rust_state_ty_to_ts_str("a::Player"), "Player");
        assert_eq!(rust_state_ty_to_ts_str("&[u8]"), "unknown");
    }

    #[test]
    fn strip_wrapper() {
        assert_eq!(strip_generic_wrapper("std::vec::Vec<u8>", "Vec"), Some("u8"));
        assert_eq!(strip_generic_wrapper("Vec<u8", "Vec"), None);
        assert_eq!(strip_generic_wrapper("Option<u8>", "Vec"), None);
    }
}
