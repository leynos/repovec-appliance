//! Compile-time contracts for the application port boundaries.
//!
//! A caller may be produced only by admission. These fixtures prove that an
//! external crate cannot forge one with a struct literal or reach the
//! crate-private constructor.

#[test]
fn callers_cannot_be_forged_outside_admission() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/caller_struct_literal.rs");
    tests.compile_fail("tests/ui/caller_admitted_is_private.rs");
}
