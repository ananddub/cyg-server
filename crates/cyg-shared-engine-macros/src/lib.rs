//! Procedural macros for `cyg-shared-engine`: `#[derive(PredictState)]`,
//! `#[derive(PredictInput)]`, `#[derive(PredictWorld)]`; `predict_step` is the internal lowering
//! of the room's `#[predict]` marker (hidden from docs; write `#[predict]` inside `#[cyg::room]`).

mod predict_input;
mod predict_state;
mod predict_step;
mod predict_world;

use proc_macro::TokenStream;

/// Derive `cyg_shared_engine::PredictState` on a struct of scalar fields (`f32`, `f64`, integers,
/// `bool`; each rides one `f32` slot), in declaration order. `#[predict(angle)]` marks a facing in
/// radians. The module exports the names and angles (`cyg_fields`, `cyg_angles`), so
/// `room.predictWasm(entity, wasm)` needs no field list: the simulation's own state struct is the
/// predicted state, with nothing repeated in JS.
#[proc_macro_derive(PredictState, attributes(predict))]
pub fn derive_predict_state(input: TokenStream) -> TokenStream {
    predict_state::expand(input.into()).into()
}

/// Derive `cyg_shared_engine::PredictInput` on an `enum` (unit/struct/tuple variants,
/// `[variant_idx: u8][fields LE...]`) or `struct` matching `CygInput` wire encoding.
#[proc_macro_derive(PredictInput)]
pub fn derive_predict_input(input: TokenStream) -> TokenStream {
    predict_input::expand(input.into()).into()
}

/// Derive `cyg_shared_engine::PredictWorld`: a frozen, read-only snapshot a
/// 3-argument `#[predict]` step receives. Scalars, nested `PredictWorld` structs and
/// `#[predict_world(max = N)] Vec<T>` (`u16 count` + elements) are little-endian in
/// declaration order. `#[predict_world(empty_ok)]` on the struct lets an empty
/// snapshot decode to `Default`.
#[proc_macro_derive(PredictWorld, attributes(predict_world))]
pub fn derive_predict_world(input: TokenStream) -> TokenStream {
    predict_world::expand(input.into()).into()
}

/// **Internal.** The lowering target of the room's `#[predict]` marker: `#[cyg::room]` forwards the
/// `#[predict]` method to this attribute, which exports `cyg_vals_buf`, `cyg_cmd_buf` and
/// `cyg_predict_step` for `room.predictWasm(...)` (`events = path::to::fn` also exports
/// `cyg_predict_events_{ptr,len}`). Users write `#[predict]` inside `#[cyg::room]`, never this.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn predict_step(attr: TokenStream, item: TokenStream) -> TokenStream {
    predict_step::expand(attr.into(), item.into()).into()
}

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;

    fn out(f: fn(TokenStream) -> TokenStream, t: TokenStream) -> String {
        f(t).to_string()
    }
    fn err(f: fn(TokenStream) -> TokenStream, t: TokenStream) -> String {
        let s = out(f, t);
        assert!(s.contains("compile_error"), "expected error, got: {s}");
        s
    }

    #[test]
    fn state_emits_fields_in_order() {
        let s = out(crate::predict_state::expand, quote! { struct S { b: f32, a: f32 } });
        assert!(s.contains("[\"b\" , \"a\"]"), "{s}");
        assert!(s.contains("PredictState for S"));
    }

    #[test]
    fn state_rejects_bad_shapes() {
        let f = crate::predict_state::expand;
        assert!(err(f, quote! { enum E { A } }).contains("only supports structs"));
        assert!(err(f, quote! { struct S; }).contains("at least one"));
        assert!(err(f, quote! { struct S {} }).contains("at least one"));
        assert!(err(f, quote! { struct S(f32); }).contains("at least one"));
        assert!(err(f, quote! { struct S { x: Vec<f32> } }).contains("scalars"));
        assert!(err(f, quote! { struct S { x: String } }).contains("scalars"));
        assert!(err(f, quote! { struct S { #[predict(spin)] x: f32 } }).contains("angle"));
    }

    #[test]
    fn state_takes_scalars_and_angles() {
        let s = out(
            crate::predict_state::expand,
            quote! { struct S { #[predict(angle)] yaw: f64, hp: i32, up: bool } },
        );
        assert!(!s.contains("compile_error"), "{s}");
        assert!(s.contains("ANGLES"), "{s}");
        assert!(s.contains("[\"yaw\"]"), "{s}");
    }

    #[test]
    fn input_enum_tags_follow_declaration_order() {
        let s = out(
            crate::predict_input::expand,
            quote! { enum I { A, B { x: f32 }, C(u8, i16) } },
        );
        assert!(s.contains("0u8 =>") && s.contains("1u8 =>") && s.contains("2u8 =>"), "{s}");
        assert!(s.contains("Self :: C (__f0 , __f1)"), "{s}");
        assert!(s.contains("Self :: B { x }"), "{s}");
    }

    #[test]
    fn input_struct_shapes() {
        let f = crate::predict_input::expand;
        for t in [
            quote! { struct I; },
            quote! { struct I { x: f32, y: u8 } },
            quote! { struct I(f32, bool); },
        ] {
            let s = out(f, t);
            assert!(!s.contains("compile_error"), "{s}");
            assert!(s.contains("cmd . is_empty ()"));
        }
    }

    #[test]
    fn input_rejects_bad_input() {
        let f = crate::predict_input::expand;
        assert!(err(f, quote! { union U { a: u8 } }).contains("only supports enums and structs"));
        assert!(err(f, quote! { struct I { v: Vec<u8> } }).contains("does not support"));
        assert!(err(f, quote! { enum I { A { v: Vec<u8> } } }).contains("does not support"));
        assert!(err(f, quote! { struct I { s: Foo } }).contains("PredictInput"));
        let variants: Vec<_> = (0..257).map(|i| quote::format_ident!("V{i}")).collect();
        assert!(err(f, quote! { enum I { #(#variants),* } }).contains("at most 256"));
        let variants: Vec<_> = (0..256).map(|i| quote::format_ident!("V{i}")).collect();
        assert!(!out(f, quote! { enum I { #(#variants),* } }).contains("compile_error"));
    }

    #[test]
    fn world_schema_is_escaped_json_and_empty_ok_flag() {
        let f = crate::predict_world::expand;
        let s = out(f, quote! { #[predict_world(empty_ok)] struct W { a: f32, #[predict_world(max = 1_0)] v: Vec<u8> } });
        assert!(s.contains("EMPTY_OK : bool = true"), "{s}");
        assert!(s.contains("\"max\\\":10"), "{s}");
        let s = out(f, quote! { struct W { a: f32 } });
        assert!(s.contains("EMPTY_OK : bool = false"));
    }

    #[test]
    fn world_rejects_bad_input() {
        let f = crate::predict_world::expand;
        assert!(err(f, quote! { enum W { A } }).contains("only supports structs"));
        assert!(err(f, quote! { struct W; }).contains("at least one"));
        assert!(err(f, quote! { struct W { v: Vec<u8> } }).contains("max = N"));
        assert!(err(f, quote! { struct W { #[predict_world(max = 0)] v: Vec<u8> } }).contains("1..=65535"));
        assert!(err(f, quote! { struct W { #[predict_world(max = 65536)] v: Vec<u8> } }).contains("1..=65535"));
        assert!(!out(f, quote! { struct W { #[predict_world(max = 65535)] v: Vec<u8> } }).contains("compile_error"));
        // unrelated attributes are ignored, so Vec still needs max
        assert!(err(f, quote! { struct W { #[other(max = 3)] v: Vec<u8> } }).contains("max = N"));
    }

    #[test]
    fn step_arity_and_ref_checks() {
        let f = |t| crate::predict_step::expand(TokenStream::new(), t);
        let ok2 = out(f, quote! { fn step(s: &mut S, i: &I) {} });
        assert!(ok2.contains("export_predict_step ! (S , I , step)"), "{ok2}");
        let ok3 = out(f, quote! { fn step(s: &mut S, i: &I, w: &W) {} });
        assert!(ok3.contains("export_predict_step ! (S , I , W , step)"), "{ok3}");
        assert!(err(f, quote! { struct X; }).contains("must be placed on"));
        assert!(err(f, quote! { fn step(s: &mut S) {} }).contains("must take"));
        assert!(err(f, quote! { fn step(a: &mut S, b: &I, c: &W, d: &W) {} }).contains("must take"));
        assert!(err(f, quote! { fn step(s: &S, i: &I) {} }).contains("`&mut State`"));
        assert!(err(f, quote! { fn step(s: S, i: &I) {} }).contains("`&mut State`"));
        assert!(err(f, quote! { fn step(s: &mut S, i: &mut I) {} }).contains("`&Input`"));
        assert!(err(f, quote! { fn step(s: &mut S, i: I) {} }).contains("`&Input`"));
        assert!(err(f, quote! { fn step(s: &mut S, i: &I, w: &mut W) {} }).contains("`&World`"));
        assert!(err(f, quote! { fn step(s: &mut S, i: &I, w: W) {} }).contains("`&World`"));
        assert!(err(f, quote! { fn step(&self, i: &I) {} }).contains("expected"));
    }
}
