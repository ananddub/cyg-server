//! Codegen for `#[derive(PredictInput)]` (enums with unit/struct/tuple variants, and structs).

use cyg_macro_support::{Paths, WireTy, type_key};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};
use venial::{Error, Fields, Item};

fn paths() -> Paths {
    Paths {
        wire: quote! { ::cyg_shared_engine::wire },
        vec2: quote! { ::cyg_shared_engine::glam::Vec2 },
        vec3: quote! { ::cyg_shared_engine::glam::Vec3 },
    }
}

/// Statements binding `ident` from the reader `__r`. (No `Vec<T>` fields: a command is a flat record.)
fn decode_field(ident: &Ident, ty_tokens: &TokenStream) -> Result<TokenStream, String> {
    let ty = WireTy::classify(ty_tokens, "PredictInput")?;
    if ty.is_vec() {
        return Err(format!(
            "PredictInput does not support field type `{}`",
            type_key(ty_tokens)
        ));
    }
    let r = Ident::new("__r", Span::call_site());
    Ok(ty.decode(ident, &r, &paths()))
}

/// Decode statements and the constructor-argument tokens for `fields`
/// (`{ a, b }`, `(__f0, __f1)` or nothing for a unit shape).
fn decode_fields(fields: &Fields) -> Result<(Vec<TokenStream>, TokenStream), Error> {
    match fields {
        Fields::Unit => Ok((Vec::new(), TokenStream::new())),
        Fields::Named(named) => {
            let mut decodes = Vec::with_capacity(named.fields.len());
            let mut names = Vec::with_capacity(named.fields.len());
            for (f, _) in named.fields.iter() {
                let ty = &f.ty;
                decodes.push(
                    decode_field(&f.name, &quote! { #ty })
                        .map_err(|msg| Error::new_at_tokens(&f.ty, msg))?,
                );
                names.push(&f.name);
            }
            Ok((decodes, quote! { { #(#names),* } }))
        }
        Fields::Tuple(tuple) => {
            let mut decodes = Vec::with_capacity(tuple.fields.len());
            let mut bindings = Vec::with_capacity(tuple.fields.len());
            for (i, (f, _)) in tuple.fields.iter().enumerate() {
                let ident = format_ident!("__f{i}");
                let ty = &f.ty;
                decodes.push(
                    decode_field(&ident, &quote! { #ty })
                        .map_err(|msg| Error::new_at_tokens(&f.ty, msg))?,
                );
                bindings.push(ident);
            }
            Ok((decodes, quote! { ( #(#bindings),* ) }))
        }
    }
}

/// Reader setup + field decoding over `bytes`; empty for unit shapes.
fn decode_block(decodes: &[TokenStream], bytes: TokenStream) -> TokenStream {
    if decodes.is_empty() {
        return TokenStream::new();
    }
    quote! {
        let mut __r = ::cyg_shared_engine::wire::Reader::new(#bytes);
        #(#decodes)*
    }
}

fn expand_enum(e: &venial::Enum) -> Result<TokenStream, Error> {
    if e.variants.len() > 256 {
        return Err(Error::new_at_tokens(&e.name, "PredictInput supports at most 256 variants"));
    }
    let name = &e.name;
    let mut arms = Vec::with_capacity(e.variants.len());
    for (idx, (v, _)) in e.variants.iter().enumerate() {
        let tag = idx as u8;
        let vname = &v.name;
        let (decodes, ctor) = decode_fields(&v.fields)?;
        let block = decode_block(&decodes, quote! { rest });
        arms.push(quote! { #tag => { #block Some(Self::#vname #ctor) } });
    }
    Ok(quote! {
        impl ::cyg_shared_engine::PredictInput for #name {
            fn decode(cmd: &[u8]) -> Option<Self> {
                let (&tag, rest) = cmd.split_first()?;
                let _ = rest;
                match tag {
                    #(#arms)*
                    _ => None,
                }
            }
        }
    })
}

fn expand_struct(s: &venial::Struct) -> Result<TokenStream, Error> {
    let name = &s.name;
    let (decodes, ctor) = decode_fields(&s.fields)?;
    let block = decode_block(&decodes, quote! { cmd });
    Ok(quote! {
        impl ::cyg_shared_engine::PredictInput for #name {
            fn decode(cmd: &[u8]) -> Option<Self> {
                if cmd.is_empty() {
                    return None;
                }
                #block
                Some(Self #ctor)
            }
        }
    })
}

pub fn expand(input: TokenStream) -> TokenStream {
    let result = match venial::parse_item(input) {
        Ok(Item::Enum(e)) => expand_enum(&e),
        Ok(Item::Struct(s)) => expand_struct(&s),
        Ok(other) => Err(Error::new_at_tokens(
            other,
            "#[derive(PredictInput)] only supports enums and structs",
        )),
        Err(e) => Err(e),
    };
    result.unwrap_or_else(|e| e.to_compile_error())
}
