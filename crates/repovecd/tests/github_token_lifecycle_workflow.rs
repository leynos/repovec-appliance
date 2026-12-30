//! Process-level local-server workflow test for the token lifecycle.
//!
//! The test drives the shared `token-lifecycle-test` workflow driver against a
//! scripted loopback server, with the real lifecycle operation, HTTP adapters,
//! and encrypted store. It covers interactive login, expiry and refresh,
//! restart validation, and reauthentication after a rejected refresh.

#[path = "../examples/token_lifecycle_test/workflow.rs"]
mod workflow;

/// Runs the complete local-server lifecycle workflow.
#[test]
fn login_expiry_refresh_restart_and_reauthentication_workflow()
-> Result<(), Box<dyn std::error::Error>> {
    workflow::run_workflow(&workflow::ExampleEncryptor)
}
