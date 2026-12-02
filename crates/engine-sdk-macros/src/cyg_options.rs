//! `#[derive(CygOptions)]`: the TypeScript interface of a room's join options (`on_join` /
//! `on_auth` options struct), so the generated `connect<Room>Room(url, options)` is typed.

use cyg_macro_support::{ts_type, type_key};
use proc_macro2::TokenStream;
use quote::quote;
use venial::{Error, Fields, Item};

/// `Option<T>` -> `T`.
fn strip_option(key: &str) -> Option<&str> {
    let key = key.strip_prefix("::").unwrap_or(key);
    ["Option<", "std::option::Option<", "core::option::Option<"].iter().find_map(|p| key.strip_prefix(p))?.strip_suffix('>')
}

/// A `#[serde(...)]` attribute mentioning `default` (so the client may leave the field out).
fn serde_default(attrs: &[venial::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let path = a.path.iter().map(|t| t.to_string()).collect::<String>();
        path == "serde" && a.value.get_value_tokens().iter().any(|t| t.to_string() == "default")
    })
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let s = match item {
        Item::Struct(s) => s,
        other => return Error::new_at_tokens(other, "CygOptions only supports structs").to_compile_error(),
    };
    let Fields::Named(named) = &s.fields else {
        return Error::new_at_tokens(&s, "CygOptions needs named fields").to_compile_error();
    };
    let whole_default = serde_default(&s.attributes);
    let mut body = String::new();
    for (f, _) in named.fields.iter() {
        let ty = &f.ty;
        let key = type_key(&quote! { #ty });
        let (inner, opt) = match strip_option(&key) {
            Some(i) => (i.to_string(), true),
            None => (key.clone(), false),
        };
        let ts = ts_type(&inner.parse::<TokenStream>().unwrap_or_default());
        let optional = opt || whole_default || serde_default(&f.attributes);
        body.push_str(&format!(" {}{}: {};", f.name, if optional { "?" } else { "" }, ts));
    }
    let name = &s.name;
    let def = format!("export interface {name} {{{body} }}");
    quote! {
        impl engine_sdk::CygOptions for #name {
            fn ts_definition() -> &'static str {
                #def
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(src: TokenStream) -> String {
        let out = expand(src).to_string();
        out.split('"').nth(1).unwrap().to_string()
    }

    #[test]
    fn optional_and_defaulted_fields_are_optional() {
        let d = def(quote! {
            struct TownOptions { #[serde(default)] name: String, look: Option<u32>, team: u8 }
        });
        assert_eq!(d, "export interface TownOptions { name?: string; look?: number; team: number; }");
    }

    #[test]
    fn enums_are_rejected() {
        assert!(expand(quote! { enum E { A } }).to_string().contains("only supports structs"));
    }
}
