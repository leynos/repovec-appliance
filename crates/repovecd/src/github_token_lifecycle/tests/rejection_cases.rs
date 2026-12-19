//! Rejection-reporting and rejected-token invalidation cases.

use super::*;
use crate::github_token_lifecycle::ConfigurationError;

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

/// Queues the validation rejections and refresh for the rejection regression.
fn queue_rejection_then_refresh(harness: &Harness) {
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Rejected));
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Rejected));
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(issued_with_refresh(
            "gho_new",
        ))));
}

/// Runs a validation rejection with no client ID and returns the stored generation.
fn reject_without_client_id(
    harness: &Harness,
    witnesses: &WitnessRegistry,
) -> CredentialGeneration {
    let request = LifecycleRequest {
        client_id: None,
        scopes: vec!["repo".to_owned()],
    };
    let result = ensure_usable_token(
        &harness.runtime_with_witnesses(witnesses),
        &harness.session,
        &request,
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::Request { .. }
            ))
        ),
        "a missing client identifier must still be a configuration failure, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Ready],
        "the rejection must rotate the durable generation before returning"
    );
    match &*harness.session.state.borrow() {
        LoadedCredential::Versioned {
            metadata,
            credential,
            ..
        } => {
            assert!(
                credential.refresh_token.is_some(),
                "the refresh credential must survive the invalidation"
            );
            assert_ne!(
                metadata.generation.to_u128(),
                7,
                "the rejected generation must no longer be stored"
            );
            metadata.generation
        }
        other => panic!("the record must stay versioned, got {other:?}"),
    }
}

/// Runs a later client-enabled invocation and asserts it refreshes the pair.
fn refresh_with_client_id(
    harness: &Harness,
    witnesses: &WitnessRegistry,
    stored_generation: CredentialGeneration,
) {
    let request = LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: vec!["repo".to_owned()],
    };
    let result = ensure_usable_token(
        &harness.runtime_with_witnesses(witnesses),
        &harness.session,
        &request,
        &EnsureMode::NonInteractive,
    );

    let released = match result {
        Ok(released) => released,
        Err(error) => {
            panic!("the client-enabled retry must refresh the preserved pair: {error:?}")
        }
    };
    assert_eq!(
        released.token.secret(),
        "gho_new",
        "the client-enabled retry must release the refreshed token"
    );
    assert_ne!(
        released.generation, stored_generation,
        "the replacement must carry a fresh generation"
    );
    assert_eq!(
        harness.http.calls.borrow().as_slice(),
        ["validate", "validate", "refresh"],
        "the witness-holding process must validate the rotated generation before refreshing"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [
            CredentialStatus::Ready,
            CredentialStatus::Refreshing,
            CredentialStatus::Ready
        ],
        "the rotated record must be refreshed only after a new validation rejection"
    );
}

#[test]
fn a_rejected_token_without_a_client_id_cannot_be_released_by_another_witness() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    queue_rejection_then_refresh(&harness);
    let first_witnesses = WitnessRegistry::new();
    let second_witnesses = WitnessRegistry::new();
    second_witnesses.mark(CredentialGeneration::from_u128(7), harness.clock.now());

    let stored_generation = reject_without_client_id(&harness, &first_witnesses);
    refresh_with_client_id(&harness, &second_witnesses, stored_generation);
}
