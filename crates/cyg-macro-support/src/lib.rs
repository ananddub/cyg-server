//! Shared by `engine-sdk-macros` and `cyg-shared-engine-macros`.
//!
//! * [`WireTy`] classifies a field type once; its methods give the schema tag, the
//!   TypeScript type and the encode/decode tokens, so no macro keeps its own table.
//! * [`schema`] writes schema JSON, TypeScript and metadata JSON through `serde_json`, so
//!   names are escaped correctly and every output is valid JSON by construction.

use proc_macro2::{Ident, Span, TokenStream};
use quote::quote;

pub use cyg_wire::Scalar;

pub mod schema;

/// A type's tokens with whitespace removed (`Vec < u8 >` -> `Vec<u8>`).
pub fn type_key(ty: &TokenStream) -> String {
    ty.to_string().chars().filter(|c| !c.is_whitespace()).collect()
}

/// `Vec<T>` -> `T`, one level (`Vec<Vec<u8>>` -> `Vec<u8>`); accepts `std::`/`alloc::`
/// paths and a leading `::`.
fn strip_vec(key: &str) -> Option<&str> {
    let key = key.strip_prefix("::").unwrap_or(key);
    ["Vec<", "std::vec::Vec<", "alloc::vec::Vec<"]
        .iter()
        .find_map(|p| key.strip_prefix(p))?
        .strip_suffix('>')
}

/// `Vec<T>` -> `T` (not nested), for a type key.
fn vec_inner_key(key: &str) -> Option<&str> {
    let inner = strip_vec(key)?;
    (!inner.is_empty() && strip_vec(inner).is_none()).then_some(inner)
}

/// `T` of a field typed `Vec<T>` (no nesting), else `None`.
pub fn vec_element(ty: &TokenStream) -> Option<TokenStream> {
    vec_inner_key(&type_key(ty))?.parse().ok()
}

/// TypeScript for the basic types and `Vec<T>` of them; `"unknown"` for anything else.
pub fn ts_type(ty: &TokenStream) -> String {
    ts_type_key(&type_key(ty))
}

fn ts_type_key(key: &str) -> String {
    if let Some(inner) = vec_inner_key(key) {
        let elem = ts_type_key(inner);
        return if elem.contains(' ') { format!("({elem})[]") } else { format!("{elem}[]") };
    }
    match key {
        "usize" | "isize" => "number",
        "&str" => "string",
        _ => match WireTy::classify_key(key) {
            Some(WireTy::Num(s)) => s.ts(),
            Some(WireTy::Str) => "string",
            Some(WireTy::Vec2) => "{ x: number; y: number }",
            Some(WireTy::Vec3) => "{ x: number; y: number; z: number }",
            _ => "unknown",
        },
    }
    .to_owned()
}

/// Where generated code finds the runtime pieces it uses.
#[derive(Clone)]
pub struct Paths {
    /// Path of the `cyg_wire` re-export (`engine_sdk::wire`, `::cyg_shared_engine::wire`).
    pub wire: TokenStream,
    /// Path of `Vec2` / `Vec3` in the generated code's glam.
    pub vec2: TokenStream,
    pub vec3: TokenStream,
}

/// A field type the wire codec understands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireTy {
    Num(Scalar),
    Vec2,
    Vec3,
    /// `u8` length, then UTF-8.
    Str,
    /// `u16` count, then each element.
    Vec(Box<WireTy>),
}

impl WireTy {
    /// Classify a field type; `derive` names the macro in the error.
    pub fn classify(ty: &TokenStream, derive: &str) -> Result<WireTy, String> {
        let key = type_key(ty);
        if let Some(inner) = vec_inner_key(&key) {
            return Self::classify_key(inner)
                .map(|t| WireTy::Vec(Box::new(t)))
                .ok_or_else(|| unsupported(derive, inner));
        }
        Self::classify_key(&key).ok_or_else(|| unsupported(derive, &key))
    }

    /// `Vec<..>` is never produced here; see [`Self::classify`].
    fn classify_key(key: &str) -> Option<WireTy> {
        let key = key.strip_prefix("::").unwrap_or(key);
        if let Some(s) = Scalar::from_name(key) {
            return Some(WireTy::Num(s));
        }
        match key {
            "Vec2" | "glam::Vec2" => Some(WireTy::Vec2),
            "Vec3" | "glam::Vec3" => Some(WireTy::Vec3),
            "String" | "std::string::String" | "alloc::string::String" => Some(WireTy::Str),
            _ => None,
        }
    }

    /// Does this type contain a `Vec<..>`?
    pub fn is_vec(&self) -> bool {
        matches!(self, WireTy::Vec(_))
    }

    /// The tag in schema JSON (`"i32"`, `"vec2"`, `"string"`, `"vec:u8"`).
    pub fn tag(&self) -> String {
        match self {
            WireTy::Num(s) => s.name().to_owned(),
            WireTy::Vec2 => "vec2".to_owned(),
            WireTy::Vec3 => "vec3".to_owned(),
            WireTy::Str => "string".to_owned(),
            WireTy::Vec(inner) => format!("vec:{}", inner.tag()),
        }
    }

    /// Statements appending `ident` (a reference) to `__out: Vec<u8>`.
    pub fn encode(&self, ident: &Ident, p: &Paths) -> TokenStream {
        let wire = &p.wire;
        match self {
            WireTy::Num(Scalar::Bool) => quote! { #wire::WriteExt::put_bool(&mut __out, *#ident); },
            WireTy::Num(_) => quote! { #wire::WriteExt::put_num(&mut __out, *#ident); },
            WireTy::Vec2 => quote! { #wire::WriteExt::put_vec2(&mut __out, #ident.x, #ident.y); },
            WireTy::Vec3 => {
                quote! { #wire::WriteExt::put_vec3(&mut __out, #ident.x, #ident.y, #ident.z); }
            }
            WireTy::Str => quote! { #wire::WriteExt::put_str_u8(&mut __out, #ident.as_str()); },
            WireTy::Vec(inner) => {
                let elem = Ident::new("__elem", Span::call_site());
                let body = inner.encode(&elem, p);
                quote! {
                    let __count = #wire::WriteExt::put_count_u16(&mut __out, #ident.len());
                    for #elem in #ident.iter().take(__count) {
                        #body
                    }
                }
            }
        }
    }

    /// Statements binding `ident` from the `#wire::Reader` named `r`, `?`-returning on bad input.
    /// Floats are made finite.
    pub fn decode(&self, ident: &Ident, r: &Ident, p: &Paths) -> TokenStream {
        match self {
            WireTy::Num(Scalar::Bool) => quote! { let #ident = #r.bool()?; },
            WireTy::Num(Scalar::F32) => quote! { let #ident = #r.f32_finite()?; },
            WireTy::Num(Scalar::F64) => quote! { let #ident = #r.f64_finite()?; },
            WireTy::Num(s) => {
                let ty = Ident::new(s.name(), Span::call_site());
                quote! { let #ident = #r.num::<#ty>()?; }
            }
            WireTy::Vec2 => {
                let v = &p.vec2;
                quote! { let #ident = { let [__x, __y] = #r.vec2()?; #v::new(__x, __y) }; }
            }
            WireTy::Vec3 => {
                let v = &p.vec3;
                quote! { let #ident = { let [__x, __y, __z] = #r.vec3()?; #v::new(__x, __y, __z) }; }
            }
            WireTy::Str => quote! { let #ident = #r.str_u8()?.to_owned(); },
            WireTy::Vec(inner) => {
                let elem = Ident::new("__elem", Span::call_site());
                let body = inner.decode(&elem, r, p);
                quote! {
                    let __count = #r.u16()? as usize;
                    let mut #ident = Vec::with_capacity(__count.min(256));
                    for _ in 0..__count {
                        #body
                        #ident.push(#elem);
                    }
                }
            }
        }
    }
}

fn unsupported(derive: &str, key: &str) -> String {
    format!("{derive} does not support field type `{key}`")
}

#[cfg(test)]
mod tests;
