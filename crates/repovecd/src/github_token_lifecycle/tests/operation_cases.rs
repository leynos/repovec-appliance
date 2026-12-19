//! Operation order-of-checks and recovery cases.

use super::*;

#[test]
fn a_witnessed_unexpired_credential_is_released_without_a_request() {
    let record = ready(issued_with_refresh("gho_secret"), metadata(7, 100, true));
    let harness = Harness::new(record, 120);
    harness
        .witnesses
        .mark(CredentialGeneration::from_u128(7), harness.clock.now());

    let released = harness
        .run()
        .expect("a witnessed credential should be released");

    assert_eq!(
        released.token.secret(),
        "gho_secret",
        "the stored token should be released"
    );
    assert_eq!(
        released.generation.to_u128(),
        7,
        "the released generation should be the stored one"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "no request may be sent for a witnessed credential"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a release must not change the durable record"
    );
}

#[test]
fn an_unwitnessed_credential_is_validated_once_before_release() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_secret"), metadata(7, 100, true)),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Accepted));

    let released = harness
        .run()
        .expect("an accepted credential should be released");

    assert_eq!(
        released.token.secret(),
        "gho_secret",
        "the validated credential should release the stored token"
    );
    assert_eq!(
        harness.http.calls.borrow().as_slice(),
        ["validate"],
        "the credential should be validated exactly once"
    );
}

#[test]
fn an_expired_credential_with_refresh_commits_intent_then_publishes() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(issued_with_refresh(
            "gho_new",
        ))));

    let released = harness
        .run()
        .expect("a refresh should produce a replacement");

    assert_eq!(
        released.token.secret(),
        "gho_new",
        "the refresh should release the replacement token"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "the intent must be committed before the replacement"
    );
    assert_eq!(
        harness.http.calls.borrow().as_slice(),
        ["refresh"],
        "a known-expired credential must not be validated"
    );
}

#[test]
fn a_transient_validation_failure_is_retryable_and_changes_nothing() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_secret"), metadata(7, 100, true)),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Err(HttpError::Uncertain));

    let result = harness.run();

    assert!(
        matches!(result, Err(LifecycleFailure::Retryable)),
        "a transient failure must be retryable, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a transient failure must not change the record"
    );
}

#[test]
fn an_uncertain_refresh_retires_the_pair() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Err(HttpError::Uncertain));

    let result = harness.run();

    assert!(
        matches!(result, Err(LifecycleFailure::ReauthenticationRequired)),
        "an uncertain refresh must require a login, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [
            CredentialStatus::Refreshing,
            CredentialStatus::NeedsDeviceFlow
        ],
        "the uncertain pair must be retired"
    );
}

#[test]
fn a_failed_replacement_commit_releases_nothing() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    harness.session.fail_after(1);
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(issued_with_refresh(
            "gho_new",
        ))));

    let result = harness.run();

    assert!(
        matches!(result, Err(LifecycleFailure::Storage(FakeStoreError))),
        "a failed replacement commit must be a storage error, got {result:?}"
    );
    assert!(
        matches!(
            harness.session.state.borrow().clone(),
            LoadedCredential::Versioned {
                status: CredentialStatus::Refreshing,
                ..
            }
        ),
        "the durable record must remain an unfinished refresh"
    );
}

#[test]
fn an_expired_credential_without_refresh_prompts_once_and_stores() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let prompted = Cell::new(false);
    let present = |_prompt: &DeviceLoginPrompt| prompted.set(true);

    let released = harness
        .run_mode(&EnsureMode::Interactive(&present))
        .expect("an approved device flow should produce a credential");

    assert!(
        prompted.get(),
        "the prompt must be presented before polling"
    );
    assert_eq!(
        released.token.secret(),
        "gho_new",
        "the approved device flow should release the new token"
    );
    assert_eq!(
        harness.device.requests.get(),
        1,
        "exactly one device authorization should run"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow, CredentialStatus::Ready],
        "the record must be retired before the flow and ready after it"
    );
}

#[test]
fn a_non_interactive_expired_credential_reports_reauthentication() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);

    let result = harness.run();

    assert!(
        matches!(result, Err(LifecycleFailure::ReauthenticationRequired)),
        "a non-interactive invocation must not prompt, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "the stored credential must be retired"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "no device authorization may start without prompting"
    );
}

#[test]
fn a_rejection_with_refresh_refreshes_the_pair() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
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

    let released = harness
        .run()
        .expect("a rejected pair with refresh should refresh");

    assert_eq!(
        released.token.secret(),
        "gho_new",
        "the refresh after rejection should release the replacement token"
    );
    assert_eq!(
        harness.http.calls.borrow().as_slice(),
        ["validate", "refresh"],
        "a rejection must be validated once, then refreshed"
    );
}
