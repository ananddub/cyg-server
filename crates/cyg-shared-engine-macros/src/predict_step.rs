//! Codegen for `#[predict_step]` on `fn step(state: &mut State, input: &Input)`.

use proc_macro2::TokenStream;
use quote::quote;
use venial::{Error, FnParam, Item};

fn strip_ref_type(tokens: &[proc_macro2::TokenTree], expect_mut: bool) -> Option<TokenStream> {
    let first = tokens.first()?;
    if !matches!(first, proc_macro2::TokenTree::Punct(p) if p.as_char() == '&') {
        return None;
    }
    let rest = &tokens[1..];
    if expect_mut {
        let mut_kw = rest.first()?;
        if !matches!(mut_kw, proc_macro2::TokenTree::Ident(id) if id.to_string() == "mut") {
            return None;
        }
        let inner = &rest[1..];
        if inner.is_empty() {
            return None;
        }
        Some(quote! { #(#inner)* })
    } else {
        if rest.is_empty() {
            return None;
        }
        Some(quote! { #(#rest)* })
    }
}

pub fn expand(item_tokens: TokenStream) -> TokenStream {
    let parsed = match venial::parse_item(item_tokens.clone()) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let func = match parsed {
        Item::Function(f) => f,
        other => {
            return Error::new_at_tokens(
                other,
                "#[predict_step] must be placed on `fn step(state: &mut State, input: &Input)`",
            )
            .to_compile_error();
        }
    };

    if func.params.len() != 2 {
        return Error::new_at_tokens(
            &func.name,
            "#[predict_step] function must take `(state: &mut State, input: &Input)`",
        )
        .to_compile_error();
    }

    let params: Vec<_> = func.params.iter().map(|(p, _)| p).collect();
    let FnParam::Typed(p0) = params[0] else {
        return Error::new_at_tokens(&func.name, "expected `state: &mut State` parameter")
            .to_compile_error();
    };
    let FnParam::Typed(p1) = params[1] else {
        return Error::new_at_tokens(&func.name, "expected `input: &Input` parameter")
            .to_compile_error();
    };

    let Some(state_ty) = strip_ref_type(&p0.ty.tokens, true) else {
        return Error::new_at_tokens(&p0.ty, "first parameter must be `&mut State`")
            .to_compile_error();
    };
    let Some(input_ty) = strip_ref_type(&p1.ty.tokens, false) else {
        return Error::new_at_tokens(&p1.ty, "second parameter must be `&Input`")
            .to_compile_error();
    };

    let fn_name = &func.name;

    quote! {
        #item_tokens

        ::cyg_shared_engine::export_predict_step!(#state_ty, #input_ty, #fn_name);
    }
}
