//! Codegen for `#[derive(PredictState)]`.
//!
//! Fields are scalars (`f32`, `f64`, integers, `bool`), each carried as one `f32` slot through
//! `cyg_shared_engine::PredictScalar`; `#[predict(angle)]` marks a facing in radians.

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::quote;
use venial::{Error, Fields, Item};

const SCALARS: &[&str] =
    &["f32", "f64", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "bool"];

/// `#[predict(angle)]` on a field.
fn is_angle(attrs: &[venial::Attribute]) -> Result<bool, Error> {
    let mut angle = false;
    for attr in attrs {
        if !attr.path.last().is_some_and(|p| p.to_string() == "predict") {
            continue;
        }
        for t in attr.value.get_value_tokens() {
            match t {
                TokenTree::Ident(i) if i == "angle" => angle = true,
                TokenTree::Punct(p) if p.as_char() == ',' => {}
                other => {
                    return Err(Error::new_at_tokens(
                        other,
                        "unknown `#[predict(...)]` option; expected `angle`",
                    ));
                }
            }
        }
    }
    Ok(angle)
}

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
                "#[derive(PredictState)] requires a struct with at least one named scalar field",
            )
            .to_compile_error();
        }
    };

    let name = &s.name;
    let mut field_names = Vec::with_capacity(named.fields.len());
    let mut field_strs = Vec::with_capacity(named.fields.len());
    let mut indices = Vec::with_capacity(named.fields.len());
    let mut tys = Vec::with_capacity(named.fields.len());
    let mut angles: Vec<String> = Vec::new();

    for (idx, (f, _)) in named.fields.iter().enumerate() {
        let ty_tokens = &f.ty;
        let compact = cyg_macro_support::type_key(&quote!(#ty_tokens));
        if !SCALARS.contains(&compact.as_str()) {
            return Error::new_at_tokens(
                &f.ty,
                "#[derive(PredictState)] fields must be scalars: `f32`, `f64`, an integer or `bool`",
            )
            .to_compile_error();
        }
        match is_angle(&f.attributes) {
            Ok(true) => angles.push(f.name.to_string()),
            Ok(false) => {}
            Err(e) => return e.to_compile_error(),
        }
        tys.push(&f.ty);
        field_names.push(&f.name);
        field_strs.push(f.name.to_string());
        indices.push(idx);
    }

    let count = field_names.len();
    quote! {
        impl ::cyg_shared_engine::PredictState for #name {
            const FIELDS: &'static [&'static str] = &[ #(#field_strs),* ];

            const ANGLES: &'static [&'static str] = &[ #(#angles),* ];

            fn load(vals: &[f32]) -> Self {
                const N: usize = #count;
                #[inline(always)]
                fn build(vals: &[f32; N]) -> #name {
                    #name {
                        #( #field_names: <#tys as ::cyg_shared_engine::PredictScalar>::from_slot(vals[#indices]), )*
                    }
                }
                // One length check; a short slice is zero-padded.
                if let Some(arr) = vals.first_chunk::<N>() {
                    build(arr)
                } else {
                    let mut buf = [0.0f32; N];
                    buf[..vals.len()].copy_from_slice(vals);
                    build(&buf)
                }
            }

            fn store(&self, vals: &mut [f32]) {
                const N: usize = #count;
                #[inline(always)]
                fn fill(s: &#name, vals: &mut [f32; N]) {
                    #( vals[#indices] = ::cyg_shared_engine::PredictScalar::to_slot(s.#field_names); )*
                }
                if let Some(arr) = vals.first_chunk_mut::<N>() {
                    fill(self, arr);
                } else {
                    // Slots past the end of a short slice are skipped.
                    let mut buf = [0.0f32; N];
                    fill(self, &mut buf);
                    let n = vals.len();
                    vals.copy_from_slice(&buf[..n]);
                }
            }
        }
    }
}
