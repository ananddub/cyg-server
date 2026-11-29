//! Codegen for `#[derive(CygMessage)]` server -> client typed events using `venial`.

use proc_macro2::TokenStream;
use quote::quote;
use venial::{Error, Fields, Item};

use crate::cyg_input::{wire_decode_expr, wire_encode_expr, wire_type_tag};

pub(crate) fn rust_ty_to_ts(ty_tokens: &TokenStream) -> &'static str {
    let s: String = ty_tokens
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    match s.as_str() {
        "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" | "f32" | "f64" | "usize"
        | "isize" => "number",
        "bool" => "boolean",
        "String" | "&str" => "string",
        "Vec2" | "glam::Vec2" => "{ x: number; y: number }",
        "Vec3" | "glam::Vec3" => "{ x: number; y: number; z: number }",
        _ => "unknown",
    }
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let e = match item {
        Item::Enum(e) => e,
        other => {
            return Error::new_at_tokens(other, "CygMessage only supports enums").to_compile_error();
        }
    };

    let name = &e.name;
    let enum_name_str = name.to_string();

    let mut variant_names = Vec::with_capacity(e.variants.len());
    let mut event_name_arms = Vec::with_capacity(e.variants.len());
    let mut encode_arms = Vec::with_capacity(e.variants.len());
    let mut bin_encode_arms = Vec::with_capacity(e.variants.len());
    let mut bin_decode_arms = Vec::with_capacity(e.variants.len());
    let mut schema_variants = Vec::with_capacity(e.variants.len());
    let mut ts_variants = Vec::with_capacity(e.variants.len());

    if e.variants.len() > u8::MAX as usize {
        return Error::new_at_tokens(&e, "CygMessage supports at most 255 variants").to_compile_error();
    }

    for (idx, (variant, _)) in e.variants.iter().enumerate() {
        let idx_u8 = idx as u8;
        let vname = &variant.name;
        let vname_str = vname.to_string();
        variant_names.push(vname_str.clone());

        match &variant.fields {
            Fields::Unit => {
                event_name_arms.push(quote! { Self::#vname => #vname_str });
                encode_arms.push(quote! { Self::#vname => b"{}".to_vec() });
                bin_encode_arms.push(quote! { Self::#vname => { __out.push(#idx_u8); } });
                bin_decode_arms.push(quote! { #idx_u8 => Some(Self::#vname), });
                schema_variants.push(format!("[\"{vname_str}\",[]]"));
                ts_variants.push(format!("{{ type: \"{vname_str}\" }}"));
            }
            Fields::Named(named) => {
                let mut field_idents = Vec::with_capacity(named.fields.len());
                let mut field_defs = Vec::with_capacity(named.fields.len());
                let mut bin_enc = Vec::with_capacity(named.fields.len());
                let mut bin_dec = Vec::with_capacity(named.fields.len());
                let mut schema_fields = Vec::with_capacity(named.fields.len());
                let mut ts_fields = Vec::with_capacity(named.fields.len());

                for (f, _) in named.fields.iter() {
                    let fid = &f.name;
                    let fty = &f.ty;
                    let fty_tokens = quote! { #fty };
                    let ts_ty = rust_ty_to_ts(&fty_tokens);
                    let tag = match wire_type_tag(&fty_tokens) {
                        Ok(t) => t,
                        Err(msg) => return Error::new_at_tokens(f, msg).to_compile_error(),
                    };
                    match wire_encode_expr(fid, &fty_tokens) {
                        Ok(stmt) => bin_enc.push(stmt),
                        Err(msg) => return Error::new_at_tokens(f, msg).to_compile_error(),
                    }
                    match wire_decode_expr(fid, &fty_tokens) {
                        Ok(stmt) => bin_dec.push(stmt),
                        Err(msg) => return Error::new_at_tokens(f, msg).to_compile_error(),
                    }
                    ts_fields.push(format!("{fid}: {ts_ty}"));
                    schema_fields.push(format!("[\"{fid}\",\"{tag}\"]"));
                    field_idents.push(fid);
                    field_defs.push(quote! { #fid: &'a #fty });
                }

                ts_variants.push(format!("{{ type: \"{vname_str}\"; {} }}", ts_fields.join("; ")));
                schema_variants.push(format!("[\"{vname_str}\",[{}]]", schema_fields.join(",")));
                event_name_arms.push(quote! { Self::#vname { .. } => #vname_str });
                bin_encode_arms.push(quote! {
                    Self::#vname { #(#field_idents),* } => {
                        __out.push(#idx_u8);
                        #(#bin_enc)*
                    }
                });
                bin_decode_arms.push(quote! {
                    #idx_u8 => {
                        #(#bin_dec)*
                        Some(Self::#vname { #(#field_idents),* })
                    }
                });
                encode_arms.push(quote! {
                    Self::#vname { #(#field_idents),* } => {
                        #[derive(engine_sdk::serde::Serialize)]
                        #[serde(crate = "engine_sdk::serde")]
                        struct __Payload<'a> {
                            #(#field_defs),*
                        }
                        engine_sdk::serde_json::to_vec(&__Payload { #(#field_idents),* })
                            .unwrap_or_else(|_| b"{}".to_vec())
                    }
                });
            }
            Fields::Tuple(_) => {
                return Error::new_at_tokens(
                    variant,
                    "CygMessage only supports unit and named-field variants",
                )
                .to_compile_error();
            }
        }
    }

    let ts_def = format!("export type {enum_name_str} = {};", ts_variants.join(" | "));
    let schema_json = format!("[{}]", schema_variants.join(","));

    quote! {
        impl engine_sdk::CygMessage for #name {
            fn register() {
                engine_sdk::messages::register_messages(
                    #enum_name_str,
                    &[ #(#variant_names),* ],
                );
            }

            fn event_name(&self) -> &'static str {
                match self {
                    #(#event_name_arms),*
                }
            }

            fn encode_event_json(&self) -> Vec<u8> {
                match self {
                    #(#encode_arms),*
                }
            }

            fn encode_bin(&self) -> Vec<u8> {
                let mut __out = Vec::with_capacity(16);
                match self {
                    #(#bin_encode_arms)*
                }
                __out
            }

            fn decode_bin(bytes: &[u8]) -> Option<Self> {
                let (&__tag, mut __cur) = bytes.split_first()?;
                match __tag {
                    #(#bin_decode_arms)*
                    _ => None,
                }
            }

            fn schema_json() -> &'static str {
                #schema_json
            }

            fn ts_definition() -> &'static str {
                #ts_def
            }
        }
    }
}
