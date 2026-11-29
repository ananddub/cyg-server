//! Procedural macros for `cyg-shared-engine`: `#[derive(PredictState)]`,
//! `#[derive(PredictInput)]`, and `#[predict_step]`.

mod predict_input;
mod predict_state;
mod predict_step;

use proc_macro::TokenStream;

/// Derive `cyg_shared_engine::PredictState` on a struct with `f32` fields,
/// preserving field declaration order for JS `room.predictWasm(..., fields, ...)`.
#[proc_macro_derive(PredictState)]
pub fn derive_predict_state(input: TokenStream) -> TokenStream {
    predict_state::expand(input.into()).into()
}

/// Derive `cyg_shared_engine::PredictInput` on an `enum` (unit/struct/tuple variants,
/// `[variant_idx: u8][fields LE...]`) or `struct` matching `CygInput` wire encoding.
#[proc_macro_derive(PredictInput)]
pub fn derive_predict_input(input: TokenStream) -> TokenStream {
    predict_input::expand(input.into()).into()
}

/// Attribute macro placed on `fn step(state: &mut State, input: &Input)` to export
/// `cyg_vals_buf`, `cyg_cmd_buf`, and `cyg_predict_step` for `room.predictWasm(...)`.
#[proc_macro_attribute]
pub fn predict_step(_attr: TokenStream, item: TokenStream) -> TokenStream {
    predict_step::expand(item.into()).into()
}
