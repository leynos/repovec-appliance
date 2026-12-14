//! Rejection-reporting cases.

use super::*;

#[test]
fn a_stale_rejection_leaves_the_store_unchanged() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_current"), metadata(8, 100, true)),
        120,
    );

    let decision = report_rejection(
        &harness.session,
        &harness.witnesses,
        CredentialGeneration::from_u128(7),
    )
    .expect("the stale report should be recorded as superseded");

    assert_eq!(
        decision,
        repovec_core::github_oauth::lifecycle::RejectionDecision::Superseded,
        "a rejection of another generation must be superseded"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a stale rejection must not change the record"
    );
}

#[test]
fn a_matching_rejection_retires_the_credential() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_current"), metadata(8, 100, true)),
        120,
    );
    harness
        .witnesses
        .mark(CredentialGeneration::from_u128(8), harness.clock.now());

    let decision = report_rejection(
        &harness.session,
        &harness.witnesses,
        CredentialGeneration::from_u128(8),
    )
    .expect("the matching report should retire the record");

    assert_eq!(
        decision,
        repovec_core::github_oauth::lifecycle::RejectionDecision::Retire,
        "a rejection of the ready generation must retire it"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "the record must be retired"
    );
    assert!(
        harness
            .witnesses
            .witnessed_at(CredentialGeneration::from_u128(8))
            .is_none(),
        "the rejection must clear the in-process witness"
    );
}
