//! Rejection-reporting step definitions for the GitHub token lifecycle feature.
//!
//! These steps assert how matching and stale rejection reports change the
//! stored status, generation, witness, and redacted event log.

use repovec_core::github_oauth::lifecycle::CredentialStatus;
use rstest_bdd_macros::then;

use super::{World, assert_category};

#[then("the stored credential remains ready at generation 8")]
fn stays_ready_at_eight(world: &World) {
    assert_eq!(
        world.final_status,
        Some(CredentialStatus::Ready),
        "a stale rejection must not retire the current credential"
    );
    assert_eq!(
        world.final_generation,
        Some(8),
        "the current generation must be unchanged"
    );
}

#[then("a stale rejection event is emitted")]
fn stale_rejection(world: &World) {
    assert_category(
        world,
        "superseded",
        "the report must be classified as superseded",
    );
    assert!(
        world.event_log.contains("token_rejection_stale"),
        "stale event missing: {}",
        world.event_log
    );
}

#[then("the stored credential is retired")]
fn retired(world: &World) {
    assert_eq!(
        world.final_status,
        Some(CredentialStatus::NeedsDeviceFlow),
        "a matching rejection must retire the credential"
    );
}

#[then("the in-process witness is cleared")]
fn witness_cleared(world: &World) {
    assert!(
        !world.witness_present,
        "the rejection must clear the in-process witness"
    );
}
