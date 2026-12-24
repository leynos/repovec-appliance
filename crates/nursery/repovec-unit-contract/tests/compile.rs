//! Pin the compiler diagnostics for the public unit-contract boundary.

#[rstest::rstest]
fn diagnostic_privacy() { trybuild::TestCases::new().compile_fail("tests/ui/*.rs"); }
