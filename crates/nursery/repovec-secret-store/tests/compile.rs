//! Check that callers cannot bypass the secret access and adapter boundaries.

#[test]
fn secret_interface_contracts() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}
