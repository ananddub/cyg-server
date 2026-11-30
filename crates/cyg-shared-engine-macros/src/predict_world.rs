//! Codegen for `#[derive(PredictWorld)]`.
//!
//! Fields are read in declaration order, little-endian. A `Vec<T>` field needs
//! `#[predict_world(max = N)]` and is `u16 count` then `count` elements.

use proc_macro2::{Span, TokenStream, TokenTree};
use cyg_macro_support::{schema::json_str, vec_element};
use quote::quote;
use venial::{Attribute, AttributeValue, Error, Fields, Item};

/// The tokens inside `#[predict_world(...)]`, if that is what `attr` is.
fn world_args(attr: &Attribute) -> Option<&[TokenTree]> {
    let is_ours = matches!(attr.path.as_slice(), [TokenTree::Ident(id)] if id == "predict_world");
    match (&attr.value, is_ours) {
        (AttributeValue::Group(_, tokens), true) => Some(tokens),
        _ => None,
    }
}

fn has_flag(attrs: &[Attribute], flag: &str) -> bool {
    attrs
        .iter()
        .filter_map(world_args)
        .any(|t| t.iter().any(|tt| matches!(tt, TokenTree::Ident(id) if id == flag)))
}

fn max_of(attrs: &[Attribute]) -> Option<usize> {
    for tokens in attrs.iter().filter_map(world_args) {
        let mut it = tokens.iter();
        while let Some(tt) = it.next() {
            if matches!(tt, TokenTree::Ident(id) if id == "max")
                && matches!(it.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=')
                && let Some(TokenTree::Literal(lit)) = it.next()
            {
                return lit.to_string().replace('_', "").parse().ok();
            }
        }
    }
    None
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let s = match item {
        Item::Struct(s) => s,
        other => {
            return Error::new_at_tokens(other, "#[derive(PredictWorld)] only supports structs")
                .to_compile_error();
        }
    };
    let named = match &s.fields {
        Fields::Named(named) if !named.fields.is_empty() => named,
        _ => {
            return Error::new_at_span(
                Span::call_site(),
                "#[derive(PredictWorld)] requires a struct with at least one named field",
            )
            .to_compile_error();
        }
    };

    let name = &s.name;
    let empty_ok = has_flag(&s.attributes, "empty_ok");
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    let mut schemas = Vec::new();
    for (i, (f, _)) in named.fields.iter().enumerate() {
        let fname = &f.name;
        let fty = &f.ty;
        let label = fname.to_string();
        let sep = if i == 0 { "" } else { "," };
        if let Some(inner) = vec_element(&quote! { #fty }) {
            let Some(max) = max_of(&f.attributes) else {
                return Error::new_at_tokens(
                    &f.ty,
                    "a `Vec<T>` world field needs `#[predict_world(max = N)]`",
                )
                .to_compile_error();
            };
            if max == 0 || max > u16::MAX as usize {
                return Error::new_at_tokens(&f.ty, "`max` must be 1..=65535").to_compile_error();
            }
            reads.push(quote! {
                #fname: ::cyg_shared_engine::wasm_step::read_vec::<#inner>(r, #max)?,
            });
            writes.push(quote! {
                ::cyg_shared_engine::wasm_step::write_vec::<#inner>(out, &self.#fname, #max);
            });
            let label_json = json_str(&label);
            let head = format!("{sep}{{\"name\":{label_json},\"type\":{{\"vec\":");
            let tail = format!(",\"max\":{max}}}}}");
            schemas.push(quote! {
                out.push_str(#head);
                <#inner as ::cyg_shared_engine::wasm_step::WorldValue>::schema(out);
                out.push_str(#tail);
            });
        } else {
            let ty = &f.ty;
            reads.push(quote! {
                #fname: <#ty as ::cyg_shared_engine::wasm_step::WorldValue>::read(r)?,
            });
            writes.push(quote! {
                <#ty as ::cyg_shared_engine::wasm_step::WorldValue>::write(&self.#fname, out);
            });
            let head = format!("{sep}{{\"name\":{},\"type\":", json_str(&label));
            schemas.push(quote! {
                out.push_str(#head);
                <#ty as ::cyg_shared_engine::wasm_step::WorldValue>::schema(out);
                out.push('}');
            });
        }
    }

    quote! {
        impl ::cyg_shared_engine::wasm_step::WorldValue for #name {
            fn read(r: &mut ::cyg_shared_engine::wasm_step::WorldReader<'_>) -> Option<Self> {
                Some(Self { #(#reads)* })
            }

            fn write(&self, out: &mut Vec<u8>) {
                #(#writes)*
            }

            fn schema(out: &mut String) {
                out.push_str("{\"fields\":[");
                #(#schemas)*
                out.push_str("]}");
            }
        }

        impl ::cyg_shared_engine::wasm_step::PredictWorld for #name {
            const EMPTY_OK: bool = #empty_ok;
        }
    }
}
