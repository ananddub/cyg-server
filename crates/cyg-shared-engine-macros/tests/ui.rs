#[test]
fn macro_compile_fail_ui() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}

#[test]
fn macro_compile_pass() {
    trybuild::TestCases::new().pass("tests/pass/*.rs");
}
