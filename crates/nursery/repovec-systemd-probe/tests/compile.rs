//! Pin the compiler diagnostics for the public systemd-probe boundary.

#[rstest::rstest]
fn probe_port_contracts() { trybuild::TestCases::new().compile_fail("tests/ui/*.rs"); }
