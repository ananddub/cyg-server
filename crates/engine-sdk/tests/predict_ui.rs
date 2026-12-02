//! Compile-fail diagnostics for misusing `#[predict]` inside a `#[cyg::room]`: the user-facing
//! counterpart of the internal `cyg-shared-engine-macros/tests/ui`. Errors name `#[predict]`.

#[test]
fn predict_marker_misuse() {
    trybuild::TestCases::new().compile_fail("tests/predict_ui/*.rs");
}
