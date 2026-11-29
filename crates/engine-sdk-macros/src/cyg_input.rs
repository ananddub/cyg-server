//! Codegen for `#[derive(CygInput)]` client -> server typed commands using `venial`.

use proc_macro2::TokenStream;
use quote::quote;
use venial::{Error, Fields, Item};

use crate::cyg_message::rust_ty_to_ts;

pub(crate) fn wire_type_tag(ty_tokens: &TokenStream) -> Result<&'static str, String> {
    let s: String = ty_tokens
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Ok(match s.as_str() {
        "i8" => "i8",
        "u8" => "u8",
        "bool" => "bool",
        "i16" => "i16",
        "u16" => "u16",
        "i32" => "i32",
        "u32" => "u32",
        "i64" => "i64",
        "u64" => "u64",
        "f32" => "f32",
        "f64" => "f64",
        "Vec2" | "glam::Vec2" => "vec2",
        "Vec3" | "glam::Vec3" => "vec3",
        "String" => "string",
        other => return Err(format!("CygInput does not support field type `{other}`")),
    })
}

pub(crate) fn wire_encode_expr(ident: &proc_macro2::Ident, ty_tokens: &TokenStream) -> Result<TokenStream, String> {
    let s: String = ty_tokens
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Ok(match s.as_str() {
        "i8" => quote! { __out.push(*#ident as u8); },
        "u8" => quote! { __out.push(*#ident); },
        "bool" => quote! { __out.push(u8::from(*#ident)); },
        "i16" | "u16" | "i32" | "u32" | "i64" | "u64" | "f32" | "f64" => {
            quote! { __out.extend_from_slice(&#ident.to_le_bytes()); }
        }
        "Vec2" | "glam::Vec2" => {
            quote! {
                __out.extend_from_slice(&#ident.x.to_le_bytes());
                __out.extend_from_slice(&#ident.y.to_le_bytes());
            }
        }
        "Vec3" | "glam::Vec3" => {
            quote! {
                __out.extend_from_slice(&#ident.x.to_le_bytes());
                __out.extend_from_slice(&#ident.y.to_le_bytes());
                __out.extend_from_slice(&#ident.z.to_le_bytes());
            }
        }
        "String" => {
            quote! {
                let mut __n = #ident.len().min(u8::MAX as usize);
                while !#ident.is_char_boundary(__n) {
                    __n -= 1;
                }
                __out.push(__n as u8);
                __out.extend_from_slice(&#ident.as_bytes()[..__n]);
            }
        }
        other => return Err(format!("CygInput does not support field type `{other}`")),
    })
}

pub(crate) fn wire_decode_expr(ident: &proc_macro2::Ident, ty_tokens: &TokenStream) -> Result<TokenStream, String> {
    let s: String = ty_tokens
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Ok(match s.as_str() {
        "i8" => quote! {
            let #ident = *__cur.first()? as i8;
            __cur = &__cur[1..];
        },
        "u8" => quote! {
            let #ident = *__cur.first()?;
            __cur = &__cur[1..];
        },
        "bool" => quote! {
            let #ident = *__cur.first()? != 0;
            __cur = &__cur[1..];
        },
        "i16" => quote! {
            let #ident = i16::from_le_bytes(__cur.get(..2)?.try_into().ok()?);
            __cur = &__cur[2..];
        },
        "u16" => quote! {
            let #ident = u16::from_le_bytes(__cur.get(..2)?.try_into().ok()?);
            __cur = &__cur[2..];
        },
        "i32" => quote! {
            let #ident = i32::from_le_bytes(__cur.get(..4)?.try_into().ok()?);
            __cur = &__cur[4..];
        },
        "u32" => quote! {
            let #ident = u32::from_le_bytes(__cur.get(..4)?.try_into().ok()?);
            __cur = &__cur[4..];
        },
        "i64" => quote! {
            let #ident = i64::from_le_bytes(__cur.get(..8)?.try_into().ok()?);
            __cur = &__cur[8..];
        },
        "u64" => quote! {
            let #ident = u64::from_le_bytes(__cur.get(..8)?.try_into().ok()?);
            __cur = &__cur[8..];
        },
        "f32" => quote! {
            let #ident = f32::from_le_bytes(__cur.get(..4)?.try_into().ok()?);
            let #ident = if #ident.is_finite() { #ident } else { 0.0 };
            __cur = &__cur[4..];
        },
        "f64" => quote! {
            let #ident = f64::from_le_bytes(__cur.get(..8)?.try_into().ok()?);
            let #ident = if #ident.is_finite() { #ident } else { 0.0 };
            __cur = &__cur[8..];
        },
        "Vec2" | "glam::Vec2" => quote! {
            let __x = f32::from_le_bytes(__cur.get(..4)?.try_into().ok()?);
            let __y = f32::from_le_bytes(__cur.get(4..8)?.try_into().ok()?);
            let #ident = engine_sdk::Vec2::new(
                if __x.is_finite() { __x } else { 0.0 },
                if __y.is_finite() { __y } else { 0.0 },
            );
            __cur = &__cur[8..];
        },
        "Vec3" | "glam::Vec3" => quote! {
            let __x = f32::from_le_bytes(__cur.get(..4)?.try_into().ok()?);
            let __y = f32::from_le_bytes(__cur.get(4..8)?.try_into().ok()?);
            let __z = f32::from_le_bytes(__cur.get(8..12)?.try_into().ok()?);
            let #ident = engine_sdk::Vec3::new(
                if __x.is_finite() { __x } else { 0.0 },
                if __y.is_finite() { __y } else { 0.0 },
                if __z.is_finite() { __z } else { 0.0 },
            );
            __cur = &__cur[12..];
        },
        "String" => quote! {
            let __len = *__cur.first()? as usize;
            __cur = &__cur[1..];
            let #ident = std::str::from_utf8(__cur.get(..__len)?).ok()?.to_owned();
            __cur = &__cur[__len..];
        },
        other => return Err(format!("CygInput does not support field type `{other}`")),
    })
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let e = match item {
        Item::Enum(e) => e,
        other => {
            return Error::new_at_tokens(other, "CygInput only supports enums").to_compile_error();
        }
    };

    if e.variants.len() > u8::MAX as usize {
        return Error::new_at_tokens(&e, "CygInput supports at most 255 variants").to_compile_error();
    }

    let name = &e.name;
    let enum_name_str = name.to_string();
    let mut encode_arms = Vec::with_capacity(e.variants.len());
    let mut decode_arms = Vec::with_capacity(e.variants.len());
    let mut ts_variants = Vec::with_capacity(e.variants.len());
    let mut schema_variants = Vec::with_capacity(e.variants.len());

    for (idx, (variant, _)) in e.variants.iter().enumerate() {
        let idx_u8 = idx as u8;
        let vname = &variant.name;
        let vname_str = vname.to_string();

        match &variant.fields {
            Fields::Unit => {
                encode_arms.push(quote! {
                    Self::#vname => { __out.push(#idx_u8); }
                });
                decode_arms.push(quote! {
                    #idx_u8 => Some(Self::#vname),
                });
                ts_variants.push(format!("{{ type: \"{vname_str}\" }}"));
                schema_variants.push(format!("[\"{vname_str}\",[]]"));
            }
            Fields::Named(named) => {
                let mut field_idents = Vec::with_capacity(named.fields.len());
                let mut enc_stmts = Vec::with_capacity(named.fields.len());
                let mut dec_stmts = Vec::with_capacity(named.fields.len());
                let mut ts_fields = Vec::with_capacity(named.fields.len());
                let mut schema_fields = Vec::with_capacity(named.fields.len());

                for (f, _) in named.fields.iter() {
                    let fid = &f.name;
                    let fty = &f.ty;
                    let fty_tokens = quote! { #fty };
                    let tag = match wire_type_tag(&fty_tokens) {
                        Ok(t) => t,
                        Err(msg) => return Error::new_at_tokens(f, msg).to_compile_error(),
                    };
                    match wire_encode_expr(fid, &fty_tokens) {
                        Ok(stmt) => enc_stmts.push(stmt),
                        Err(msg) => return Error::new_at_tokens(f, msg).to_compile_error(),
                    }
                    match wire_decode_expr(fid, &fty_tokens) {
                        Ok(stmt) => dec_stmts.push(stmt),
                        Err(msg) => return Error::new_at_tokens(f, msg).to_compile_error(),
                    }
                    ts_fields.push(format!("{fid}: {}", rust_ty_to_ts(&fty_tokens)));
                    schema_fields.push(format!("[\"{fid}\",\"{tag}\"]"));
                    field_idents.push(fid);
                }

                ts_variants.push(format!("{{ type: \"{vname_str}\"; {} }}", ts_fields.join("; ")));
                schema_variants.push(format!("[\"{vname_str}\",[{}]]", schema_fields.join(",")));
                encode_arms.push(quote! {
                    Self::#vname { #(#field_idents),* } => {
                        __out.push(#idx_u8);
                        #(#enc_stmts)*
                    }
                });
                decode_arms.push(quote! {
                    #idx_u8 => {
                        #(#dec_stmts)*
                        Some(Self::#vname { #(#field_idents),* })
                    }
                });
            }
            Fields::Tuple(_) => {
                return Error::new_at_tokens(
                    variant,
                    "CygInput only supports unit and named-field variants",
                )
                .to_compile_error();
            }
        }
    }

    let ts_def = format!("export type {enum_name_str} = {};", ts_variants.join(" | "));
    let schema_json = format!("[{}]", schema_variants.join(","));

    quote! {
        impl engine_sdk::CygInput for #name {
            fn encode_input(&self) -> Vec<u8> {
                let mut __out = Vec::with_capacity(16);
                match self {
                    #(#encode_arms)*
                }
                __out
            }

            fn decode_input(bytes: &[u8]) -> Option<Self> {
                let (&__tag, mut __cur) = bytes.split_first()?;
                match __tag {
                    #(#decode_arms)*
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
