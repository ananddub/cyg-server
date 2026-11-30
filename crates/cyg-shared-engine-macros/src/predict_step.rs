//! Codegen for `#[predict_step]` on `fn step(state: &mut State, input: &Input)`.

use proc_macro2::{TokenStream, TokenTree};
use quote::quote;
use venial::{Error, FnParam, Item};

/// `&T` -> `T`, or `&mut T` -> `T` when `expect_mut`; `None` for any other shape
/// (including `&mut T` where `&T` is required).
fn strip_ref_type(tokens: &[TokenTree], expect_mut: bool) -> Option<TokenStream> {
    let [TokenTree::Punct(amp), rest @ ..] = tokens else {
        return None;
    };
    if amp.as_char() != '&' {
        return None;
    }
    let is_mut = matches!(rest.first(), Some(TokenTree::Ident(id)) if id == "mut");
    if is_mut != expect_mut {
        return None;
    }
    let inner = if is_mut { &rest[1..] } else { rest };
    (!inner.is_empty()).then(|| quote! { #(#inner)* })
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

    if !matches!(func.params.len(), 2 | 3) {
        return Error::new_at_tokens(
            &func.name,
            "#[predict_step] function must take `(state: &mut State, input: &Input)` or `(state: &mut State, input: &Input, world: &World)`",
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

    if params.len() == 3 {
        let FnParam::Typed(p2) = params[2] else {
            return Error::new_at_tokens(&func.name, "expected `world: &World` parameter")
                .to_compile_error();
        };
        let Some(world_ty) = strip_ref_type(&p2.ty.tokens, false) else {
            return Error::new_at_tokens(&p2.ty, "third parameter must be `&World`")
                .to_compile_error();
        };
        return quote! {
            #item_tokens

            ::cyg_shared_engine::export_predict_step!(#state_ty, #input_ty, #world_ty, #fn_name);
        };
    }

    quote! {
        #item_tokens

        ::cyg_shared_engine::export_predict_step!(#state_ty, #input_ty, #fn_name);
    }
}
