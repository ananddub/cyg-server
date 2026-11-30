#[test]
fn macro_compile_fail_ui() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}

#[test]
fn macro_compile_pass() {
    let t = trybuild::TestCases::new();
    t.pass("tests/pass/*.rs");
}
