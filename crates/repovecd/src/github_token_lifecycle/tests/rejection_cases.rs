//! Rejection-reporting and rejected-token invalidation cases.
//!
//! They cover matching generations, stale reports, and failed invalidation.

use std::time::Duration;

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
        &harness.clock,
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
        .mark(CredentialGeneration::from_u128(8), harness.clock.now())
        .expect("the witness registry should accept the mark");

    let decision = report_rejection(
        &harness.session,
        &harness.witnesses,
        CredentialGeneration::from_u128(8),
        &harness.clock,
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
            .expect("the witness registry should remain readable")
            .is_none(),
        "the rejection must clear the in-process witness"
    );
}

/// Queues one validation rejection and a successful refresh replacement.
fn queue_rejection_and_refresh(harness: &Harness) {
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

/// Runs a validation rejection with no client ID and checks the rotated record.
fn reject_without_client_id(
    harness: &Harness,
    witnesses: &WitnessRegistry,
) -> CredentialGeneration {
    let request = LifecycleRequest {
        client_id: None,
        scopes: vec!["repo".to_owned()],
    };
    let result = run_credential_lifecycle(
        &harness.runtime_with_witnesses(witnesses),
        &harness.session,
        &request,
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::ClientNotConfigured
            ))
        ),
        "a missing client identifier must be a typed configuration failure, got {result:?}"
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
            assert_eq!(
                metadata.lifetime.access,
                Some(Duration::ZERO),
                "the rejected access token must remain unusable"
            );
            assert_eq!(
                metadata.lifetime.refresh,
                Some(Duration::from_secs(600)),
                "the refresh deadline must be preserved"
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

/// Runs a client-enabled invocation and asserts it refreshes the preserved pair.
fn refresh_with_client_id(
    harness: &Harness,
    witnesses: &WitnessRegistry,
    stored_generation: CredentialGeneration,
) {
    let request = LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: vec!["repo".to_owned()],
    };
    let result = run_credential_lifecycle(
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
        ["validate", "refresh"],
        "the client-enabled retry must refresh without revalidating the rejected access token"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [
            CredentialStatus::Ready,
            CredentialStatus::Refreshing,
            CredentialStatus::Ready
        ],
        "the rotated record must be refreshed without releasing the rejected token"
    );
}

#[test]
fn a_rejected_token_without_a_client_id_cannot_be_released_by_another_witness() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    queue_rejection_and_refresh(&harness);
    let first_witnesses = WitnessRegistry::new();
    let second_witnesses = WitnessRegistry::new();
    second_witnesses
        .mark(CredentialGeneration::from_u128(7), harness.clock.now())
        .expect("the second witness registry should accept the mark");

    let stored_generation = reject_without_client_id(&harness, &first_witnesses);
    refresh_with_client_id(&harness, &second_witnesses, stored_generation);
}

#[test]
fn a_witness_for_the_rotated_generation_still_refreshes_the_rejected_token() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    queue_rejection_and_refresh(&harness);
    let first_witnesses = WitnessRegistry::new();
    let stored_generation = reject_without_client_id(&harness, &first_witnesses);
    let second_witnesses = WitnessRegistry::new();
    second_witnesses
        .mark(stored_generation, harness.clock.now())
        .expect("the second witness registry should accept the mark");

    refresh_with_client_id(&harness, &second_witnesses, stored_generation);
}

#[test]
fn a_rejected_token_without_a_client_id_refreshes_after_restart() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Rejected));
    let first_witnesses = WitnessRegistry::new();
    let stored_generation = reject_without_client_id(&harness, &first_witnesses);
    let stored = harness.session.state.borrow().clone();
    let restarted = Harness::new(stored, 120);
    restarted
        .generations
        .next
        .set(stored_generation.to_u128().saturating_add(1));
    restarted
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(issued_with_refresh(
            "gho_restarted",
        ))));

    let released = restarted
        .run()
        .expect("the restarted client-enabled invocation should refresh the preserved pair");

    assert_eq!(
        released.token.secret(),
        "gho_restarted",
        "the restarted invocation must release the refreshed token"
    );
    assert_ne!(
        released.generation, stored_generation,
        "the restarted replacement must carry a fresh generation"
    );
    assert_eq!(
        restarted.http.calls.borrow().as_slice(),
        ["refresh"],
        "a restarted invocation must refresh without revalidating the rejected access token"
    );
    assert_eq!(
        restarted.session.committed_statuses(),
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "the restarted record must refresh the preserved pair"
    );
}

#[test]
fn a_generation_failure_on_rejection_invalidation_retires_the_record() {
    let mut harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Rejected));
    harness.fail_generation();
    let request = LifecycleRequest {
        client_id: None,
        scopes: vec!["repo".to_owned()],
    };

    let result = run_credential_lifecycle(
        &harness.runtime(),
        &harness.session,
        &request,
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(
            &result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::Generation(_)
            ))
        ),
        "a generation failure must be reported as a configuration failure, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "a generation failure must retire the rejected record"
    );
    assert!(
        matches!(
            &*harness.session.state.borrow(),
            LoadedCredential::Versioned {
                status: CredentialStatus::NeedsDeviceFlow,
                ..
            }
        ),
        "the fallback retirement must leave the record unreleasable"
    );
}

#[test]
fn a_storage_failure_on_rejection_invalidation_releases_nothing() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Rejected));
    harness.session.fail_after(0);
    let request = LifecycleRequest {
        client_id: None,
        scopes: vec!["repo".to_owned()],
    };

    let result = run_credential_lifecycle(
        &harness.runtime(),
        &harness.session,
        &request,
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(&result, Err(LifecycleFailure::Storage(_))),
        "an unwritable store must surface as a storage failure, got {result:?}"
    );
    assert!(
        harness.session.committed_statuses().is_empty(),
        "a failed invalidation must commit nothing"
    );
    assert_eq!(
        harness.http.calls.borrow().as_slice(),
        ["validate"],
        "a failed invalidation must not send a refresh request"
    );
}
