//! Codegen for `#[derive(PredictState)]`.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use venial::{Error, Fields, Item};

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let s = match item {
        Item::Struct(s) => s,
        other => {
            return Error::new_at_tokens(other, "#[derive(PredictState)] only supports structs")
                .to_compile_error();
        }
    };
    let named = match &s.fields {
        Fields::Named(named) if !named.fields.is_empty() => named,
        _ => {
            return Error::new_at_span(
                Span::call_site(),
                "#[derive(PredictState)] requires a struct with at least one named `f32` field",
            )
            .to_compile_error();
        }
    };

    let name = &s.name;
    let mut field_names = Vec::with_capacity(named.fields.len());
    let mut field_strs = Vec::with_capacity(named.fields.len());
    let mut indices = Vec::with_capacity(named.fields.len());

    for (idx, (f, _)) in named.fields.iter().enumerate() {
        let ty_tokens = &f.ty;
        let compact: String = quote!(#ty_tokens)
            .to_string()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if compact != "f32" {
            return Error::new_at_tokens(
                &f.ty,
                "#[derive(PredictState)] fields must have type `f32`",
            )
            .to_compile_error();
        }
        field_names.push(&f.name);
        field_strs.push(f.name.to_string());
        indices.push(idx);
    }

    quote! {
        impl ::cyg_shared_engine::PredictState for #name {
            const FIELDS: &'static [&'static str] = &[ #(#field_strs),* ];

            fn load(vals: &[f32]) -> Self {
                Self {
                    #( #field_names: vals.get(#indices).copied().unwrap_or(0.0), )*
                }
            }

            fn store(&self, vals: &mut [f32]) {
                #(
                    if let Some(slot) = vals.get_mut(#indices) {
                        *slot = self.#field_names;
                    }
                )*
            }
        }
    }
}
