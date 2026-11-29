//! Codegen for `#[derive(PredictInput)]` (enums with unit/struct/tuple variants, and structs).

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use venial::{Error, Fields, Item};

fn decode_field(ident: &proc_macro2::Ident, ty_tokens: &TokenStream) -> Result<TokenStream, String> {
    let s: String = ty_tokens
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Ok(match s.as_str() {
        "i8" => quote! {
            let #ident = *cur.first()? as i8;
            cur = &cur[1..];
        },
        "u8" => quote! {
            let #ident = *cur.first()?;
            cur = &cur[1..];
        },
        "bool" => quote! {
            let #ident = *cur.first()? != 0;
            cur = &cur[1..];
        },
        "i16" => quote! {
            let #ident = i16::from_le_bytes(cur.get(..2)?.try_into().ok()?);
            cur = &cur[2..];
        },
        "u16" => quote! {
            let #ident = u16::from_le_bytes(cur.get(..2)?.try_into().ok()?);
            cur = &cur[2..];
        },
        "i32" => quote! {
            let #ident = i32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
            cur = &cur[4..];
        },
        "u32" => quote! {
            let #ident = u32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
            cur = &cur[4..];
        },
        "i64" => quote! {
            let #ident = i64::from_le_bytes(cur.get(..8)?.try_into().ok()?);
            cur = &cur[8..];
        },
        "u64" => quote! {
            let #ident = u64::from_le_bytes(cur.get(..8)?.try_into().ok()?);
            cur = &cur[8..];
        },
        "f32" => quote! {
            let #ident = f32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
            let #ident = if #ident.is_finite() { #ident } else { 0.0 };
            cur = &cur[4..];
        },
        "f64" => quote! {
            let #ident = f64::from_le_bytes(cur.get(..8)?.try_into().ok()?);
            let #ident = if #ident.is_finite() { #ident } else { 0.0 };
            cur = &cur[8..];
        },
        "Vec2" | "glam::Vec2" => quote! {
            let __x = f32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
            let __y = f32::from_le_bytes(cur.get(4..8)?.try_into().ok()?);
            let #ident = ::cyg_shared_engine::glam::Vec2::new(
                if __x.is_finite() { __x } else { 0.0 },
                if __y.is_finite() { __y } else { 0.0 },
            );
            cur = &cur[8..];
        },
        "Vec3" | "glam::Vec3" => quote! {
            let __x = f32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
            let __y = f32::from_le_bytes(cur.get(4..8)?.try_into().ok()?);
            let __z = f32::from_le_bytes(cur.get(8..12)?.try_into().ok()?);
            let #ident = ::cyg_shared_engine::glam::Vec3::new(
                if __x.is_finite() { __x } else { 0.0 },
                if __y.is_finite() { __y } else { 0.0 },
                if __z.is_finite() { __z } else { 0.0 },
            );
            cur = &cur[12..];
        },
        "String" => quote! {
            let __len = *cur.first()? as usize;
            cur = &cur[1..];
            let #ident = ::core::str::from_utf8(cur.get(..__len)?).ok()?.to_owned();
            cur = &cur[__len..];
        },
        other => return Err(format!("PredictInput does not support field type `{other}`")),
    })
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };

    match item {
        Item::Enum(e) => {
            if e.variants.len() > 256 {
                return Error::new_at_tokens(&e.name, "PredictInput supports at most 256 variants")
                    .to_compile_error();
            }
            let name = &e.name;
            let mut arms = Vec::with_capacity(e.variants.len());

            for (idx, (v, _)) in e.variants.iter().enumerate() {
                let tag = idx as u8;
                let vname = &v.name;
                match &v.fields {
                    Fields::Unit => {
                        arms.push(quote! {
                            #tag => Some(Self::#vname),
                        });
                    }
                    Fields::Named(named) => {
                        let mut decodes = Vec::with_capacity(named.fields.len());
                        let mut fnames = Vec::with_capacity(named.fields.len());
                        for (f, _) in named.fields.iter() {
                            let ty = &f.ty;
                            match decode_field(&f.name, &quote! { #ty }) {
                                Ok(d) => decodes.push(d),
                                Err(msg) => return Error::new_at_tokens(&f.ty, msg).to_compile_error(),
                            }
                            fnames.push(&f.name);
                        }
                        arms.push(quote! {
                            #tag => {
                                let mut cur = rest;
                                #(#decodes)*
                                let _ = cur;
                                Some(Self::#vname { #(#fnames),* })
                            }
                        });
                    }
                    Fields::Tuple(tuple) => {
                        let mut decodes = Vec::with_capacity(tuple.fields.len());
                        let mut bindings = Vec::with_capacity(tuple.fields.len());
                        for (fidx, (f, _)) in tuple.fields.iter().enumerate() {
                            let ident = format_ident!("__f{fidx}");
                            let ty = &f.ty;
                            match decode_field(&ident, &quote! { #ty }) {
                                Ok(d) => decodes.push(d),
                                Err(msg) => return Error::new_at_tokens(&f.ty, msg).to_compile_error(),
                            }
                            bindings.push(ident);
                        }
                        arms.push(quote! {
                            #tag => {
                                let mut cur = rest;
                                #(#decodes)*
                                let _ = cur;
                                Some(Self::#vname( #(#bindings),* ))
                            }
                        });
                    }
                }
            }

            quote! {
                impl ::cyg_shared_engine::PredictInput for #name {
                    fn decode(cmd: &[u8]) -> Option<Self> {
                        let (&tag, rest) = cmd.split_first()?;
                        match tag {
                            #(#arms)*
                            _ => None,
                        }
                    }
                }
            }
        }
        Item::Struct(s) => {
            let name = &s.name;
            let body = match &s.fields {
                Fields::Unit => quote! {
                    if cmd.is_empty() {
                        return None;
                    }
                    Some(Self)
                },
                Fields::Named(named) => {
                    let mut decodes = Vec::with_capacity(named.fields.len());
                    let mut fnames = Vec::with_capacity(named.fields.len());
                    for (f, _) in named.fields.iter() {
                        let ty = &f.ty;
                        match decode_field(&f.name, &quote! { #ty }) {
                            Ok(d) => decodes.push(d),
                            Err(msg) => return Error::new_at_tokens(&f.ty, msg).to_compile_error(),
                        }
                        fnames.push(&f.name);
                    }
                    quote! {
                        if cmd.is_empty() {
                            return None;
                        }
                        let mut cur = cmd;
                        #(#decodes)*
                        let _ = cur;
                        Some(Self { #(#fnames),* })
                    }
                }
                Fields::Tuple(tuple) => {
                    let mut decodes = Vec::with_capacity(tuple.fields.len());
                    let mut bindings = Vec::with_capacity(tuple.fields.len());
                    for (fidx, (f, _)) in tuple.fields.iter().enumerate() {
                        let ident = format_ident!("__f{fidx}");
                        let ty = &f.ty;
                        match decode_field(&ident, &quote! { #ty }) {
                            Ok(d) => decodes.push(d),
                            Err(msg) => return Error::new_at_tokens(&f.ty, msg).to_compile_error(),
                        }
                        bindings.push(ident);
                    }
                    quote! {
                        if cmd.is_empty() {
                            return None;
                        }
                        let mut cur = cmd;
                        #(#decodes)*
                        let _ = cur;
                        Some(Self( #(#bindings),* ))
                    }
                }
            };
            quote! {
                impl ::cyg_shared_engine::PredictInput for #name {
                    fn decode(cmd: &[u8]) -> Option<Self> {
                        #body
                    }
                }
            }
        }
        other => Error::new_at_tokens(
            other,
            "#[derive(PredictInput)] only supports enums and structs",
        )
        .to_compile_error(),
    }
}

#[allow(dead_code)]
fn _span_unused() -> Span {
    Span::call_site()
}
