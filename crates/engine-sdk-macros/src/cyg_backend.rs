//! Codegen for `#[derive(CygBackend)]` two-way backend events using `venial`.

use std::collections::HashSet;

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{format_ident, quote};
use venial::{AttributeValue, EnumVariant, Error, Fields, Item};

fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let chars: Vec<char> = name.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                let prev_lower = chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit();
                let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
                if prev_lower || next_lower {
                    out.push('_');
                }
            }
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn is_valid_event_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with("room.")
        && !name.starts_with("backend.")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

fn extract_event_attr(variant: &EnumVariant) -> Result<Option<String>, TokenStream> {
    let mut found: Option<String> = None;
    for attr in &variant.attributes {
        if !attr.path.last().is_some_and(|p| p.to_string() == "event") {
            continue;
        }
        if found.is_some() {
            return Err(
                Error::new_at_tokens(attr, "duplicate #[event(...)] attribute").to_compile_error(),
            );
        }
        let tokens: Vec<TokenTree> = match &attr.value {
            AttributeValue::Group(_, ts) => ts.clone().into_iter().collect(),
            _ => {
                return Err(
                    Error::new_at_tokens(attr, "expected #[event(\"name\")]").to_compile_error(),
                );
            }
        };
        if tokens.len() != 1 {
            return Err(
                Error::new_at_tokens(attr, "expected #[event(\"name\")]").to_compile_error(),
            );
        }
        let TokenTree::Literal(lit) = &tokens[0] else {
            return Err(
                Error::new_at_tokens(&tokens[0], "expected string literal").to_compile_error(),
            );
        };
        let s = lit.to_string();
        if !(s.starts_with('"') && s.ends_with('"') && s.len() >= 2) {
            return Err(
                Error::new_at_tokens(&tokens[0], "expected string literal").to_compile_error(),
            );
        }
        found = Some(s[1..s.len() - 1].to_owned());
    }
    Ok(found)
}

fn is_option_ty(ty_tokens: &TokenStream) -> bool {
    let s: String = ty_tokens
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    s.starts_with("Option<")
        || s.starts_with("core::option::Option<")
        || s.starts_with("std::option::Option<")
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let e = match item {
        Item::Enum(e) => e,
        other => {
            return Error::new_at_tokens(other, "CygBackend only supports enums")
                .to_compile_error();
        }
    };

    if e.variants.len() > u8::MAX as usize {
        return Error::new_at_tokens(&e, "CygBackend supports at most 255 variants")
            .to_compile_error();
    }

    let name = &e.name;
    let mut seen_events = HashSet::with_capacity(e.variants.len());
    let mut event_names = Vec::with_capacity(e.variants.len());
    let mut encode_arms = Vec::with_capacity(e.variants.len());
    let mut decode_arms = Vec::with_capacity(e.variants.len());

    for (variant, _) in e.variants.iter() {
        let vname = &variant.name;
        let ev_name = match extract_event_attr(variant) {
            Ok(Some(custom)) => custom,
            Ok(None) => to_snake_case(&vname.to_string()),
            Err(err) => return err,
        };
        if !is_valid_event_name(&ev_name) {
            return Error::new_at_tokens(
                variant,
                format!(
                    "invalid backend event name `{ev_name}` (must match ^[A-Za-z0-9._:-]{{1,128}}$ and not start with `room.` or `backend.`)"
                ),
            )
            .to_compile_error();
        }
        if !seen_events.insert(ev_name.clone()) {
            return Error::new_at_tokens(
                variant,
                format!("duplicate backend event name `{ev_name}`"),
            )
            .to_compile_error();
        }
        event_names.push(ev_name.clone());

        match &variant.fields {
            Fields::Unit => {
                encode_arms.push(quote! {
                    Self::#vname => Ok((#ev_name, ::std::vec::Vec::from(*b"{}")))
                });
                decode_arms.push(quote! {
                    #ev_name => ::core::option::Option::Some(Self::#vname),
                });
            }
            Fields::Named(named) if named.fields.is_empty() => {
                encode_arms.push(quote! {
                    Self::#vname {} => Ok((#ev_name, ::std::vec::Vec::from(*b"{}")))
                });
                decode_arms.push(quote! {
                    #ev_name => ::core::option::Option::Some(Self::#vname {}),
                });
            }
            Fields::Named(named) => {
                let enc_struct = format_ident!("__CygBackendEnc_{}_{}", name, vname);
                let dec_struct = format_ident!("__CygBackendDec_{}_{}", name, vname);
                let mut field_idents = Vec::with_capacity(named.fields.len());
                let mut enc_fields = Vec::with_capacity(named.fields.len());
                let mut dec_fields = Vec::with_capacity(named.fields.len());
                let mut dec_assigns = Vec::with_capacity(named.fields.len());

                for (f, _) in named.fields.iter() {
                    let fid = &f.name;
                    let fty = &f.ty;
                    let fty_tokens = quote! { #fty };
                    field_idents.push(fid);
                    enc_fields.push(quote! { #fid: &'a #fty });
                    if is_option_ty(&fty_tokens) {
                        dec_fields.push(quote! {
                            #[serde(default)]
                            #fid: #fty
                        });
                    } else {
                        dec_fields.push(quote! { #fid: #fty });
                    }
                    dec_assigns.push(quote! { #fid: __d.#fid });
                }

                encode_arms.push(quote! {
                    Self::#vname { #(#field_idents),* } => {
                        #[allow(non_camel_case_types)]
                        #[derive(::engine_sdk::__serde::Serialize)]
                        #[serde(crate = "::engine_sdk::__serde")]
                        struct #enc_struct<'a> {
                            #(#enc_fields),*
                        }
                        let __bytes = ::engine_sdk::__json::to_vec(&#enc_struct { #(#field_idents),* })
                            .map_err(|_| ::engine_sdk::BackendCodecError)?;
                        Ok((#ev_name, __bytes))
                    }
                });
                decode_arms.push(quote! {
                    #ev_name => {
                        #[allow(non_camel_case_types)]
                        #[derive(::engine_sdk::__serde::Deserialize)]
                        #[serde(crate = "::engine_sdk::__serde")]
                        struct #dec_struct {
                            #(#dec_fields),*
                        }
                        ::engine_sdk::__json::from_slice::<#dec_struct>(data)
                            .ok()
                            .map(|__d| Self::#vname { #(#dec_assigns),* })
                    }
                });
            }
            Fields::Tuple(tuple) => {
                if tuple.fields.len() != 1 {
                    return Error::new_at_span(
                        Span::call_site(),
                        "CygBackend tuple variants with more than 1 field are not supported; use named fields",
                    )
                    .to_compile_error();
                }
                let (field, _) = &tuple.fields[0];
                let fty = &field.ty;
                encode_arms.push(quote! {
                    Self::#vname(__inner) => {
                        let __bytes = ::engine_sdk::__json::to_vec(__inner)
                            .map_err(|_| ::engine_sdk::BackendCodecError)?;
                        Ok((#ev_name, __bytes))
                    }
                });
                decode_arms.push(quote! {
                    #ev_name => {
                        ::engine_sdk::__json::from_slice::<#fty>(data)
                            .ok()
                            .map(Self::#vname)
                    }
                });
            }
        }
    }

    quote! {
        impl ::engine_sdk::CygBackend for #name {
            const EVENTS: &'static [&'static str] = &[#(#event_names),*];

            fn encode_backend(
                &self,
            ) -> ::core::result::Result<(&'static str, ::std::vec::Vec<u8>), ::engine_sdk::BackendCodecError> {
                match self {
                    #(#encode_arms),*
                }
            }

            fn decode_backend(event: &str, data: &[u8]) -> ::core::option::Option<Self> {
                match event {
                    #(#decode_arms)*
                    _ => ::core::option::Option::None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_handles_acronyms_and_digits() {
        assert_eq!(to_snake_case("CamelCase"), "camel_case");
        assert_eq!(to_snake_case("HTTPServer"), "http_server");
        assert_eq!(to_snake_case("Foo2Bar"), "foo2_bar");
        assert_eq!(to_snake_case("a"), "a");
        assert_eq!(to_snake_case(""), "");
    }

    #[test]
    fn event_name_validation() {
        assert!(is_valid_event_name("a.b:c-d_e"));
        assert!(is_valid_event_name(&"a".repeat(128)));
        assert!(!is_valid_event_name(""));
        assert!(!is_valid_event_name(&"a".repeat(129)));
        assert!(!is_valid_event_name("room.x"));
        assert!(!is_valid_event_name("backend.x"));
        assert!(!is_valid_event_name("bad name"));
    }

    #[test]
    fn option_detection() {
        let t = |s: &str| is_option_ty(&s.parse().unwrap());
        assert!(t("Option<u8>"));
        assert!(t("std::option::Option<u8>"));
        assert!(!t("Vec<u8>"));
    }
}
