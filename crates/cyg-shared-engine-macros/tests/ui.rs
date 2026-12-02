//! INTERNAL codegen tests. These exercise the derives and the internal `predict_step` attribute
//! (the lowering target of the room's `#[predict]` marker) directly, so the sources here name
//! `predict_step` on purpose. How a *user* writes a step (`#[predict]` inside `#[cyg::room]`) is
//! covered in `crates/engine-sdk/tests/predict_marker*.rs` and `predict_ui.rs`.

#[test]
fn macro_compile_fail_ui() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}

#[test]
fn macro_compile_pass() {
    trybuild::TestCases::new().pass("tests/pass/*.rs");
}
