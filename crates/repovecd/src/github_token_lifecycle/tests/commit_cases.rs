//! Post-commit freshness, cancellation, and retirement-event ordering cases.
//!
//! These cases drive the real operation through session and HTTP wrappers that
//! advance clocks, raise cancellation at a durable commit or HTTP response, or
//! fail a retirement commit. They verify that a credential expiring during
//! storage is never released, cancellation cannot emit success, and a failed
//! retirement emits no reauthentication event.

use repovec_core::github_oauth::AccessToken;

use super::{commit_support::*, *};
use crate::{github_token_lifecycle::IssuedUserToken, tracing_test::capture_info_logs};

/// Asserts a post-commit publication failure left a durable Ready record
/// without a witness or success events.
fn assert_post_commit_expiry(
    result: &Result<IssuedUserToken, Failure>,
    harness: &Harness,
    logs: &str,
) {
    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Policy(
                repovec_core::github_oauth::lifecycle::LifecycleError::UnusableReplacement
            ))
        ),
        "a replacement expiring during the Ready commit must fail publication, got {result:?}"
    );
    assert!(
        matches!(
            &*harness.session.state.borrow(),
            LoadedCredential::Versioned {
                status: CredentialStatus::Ready,
                ..
            }
        ),
        "the complete Ready record must be durably committed before the post-check"
    );
    assert!(
        harness
            .witnesses
            .witnessed_at(CredentialGeneration::from_u128(1_000))
            .expect("the witness registry should remain readable")
            .is_none(),
        "a post-commit publication failure must not mark a witness"
    );
    assert!(
        !has_event(logs, "token_stored") && !has_event(logs, "refresh_succeeded"),
        "a post-commit publication failure must not emit success events: {logs}"
    );
}

#[test]
fn a_refresh_replacement_that_expires_during_commit_is_not_released() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    queue_refresh(&harness);
    let hook = CommitHook {
        inner: &harness.session,
        clock: Some(&harness.clock),
        wall: None,
        cancel: None,
        trigger: CredentialStatus::Ready,
        advance: Duration::from_secs(60),
    };

    let (result, logs) = capture_info_logs(|| {
        run_credential_lifecycle(
            &harness.runtime(),
            &hook,
            &request(),
            &EnsureMode::NonInteractive,
        )
    })
    .expect("capturing logs should succeed");

    assert_post_commit_expiry(&result, &harness, &logs);
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "the refresh path must commit the intent before the complete Ready record"
    );
}

#[test]
fn a_device_replacement_that_expires_during_commit_is_not_released() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let hook = CommitHook {
        inner: &harness.session,
        clock: Some(&harness.clock),
        wall: None,
        cancel: None,
        trigger: CredentialStatus::Ready,
        advance: Duration::from_secs(60),
    };

    let (result, logs) = capture_info_logs(|| run_interactive(&harness, &hook))
        .expect("capturing logs should succeed");

    assert_post_commit_expiry(&result, &harness, &logs);
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow, CredentialStatus::Ready],
        "the device path must retire before committing the complete Ready record"
    );
}

#[test]
fn cancellation_during_refresh_intent_commit_leaves_refreshing_and_sends_no_request() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let cancel = CancelFlag::new();
    queue_refresh(&harness);
    let hook = CommitHook {
        inner: &harness.session,
        clock: None,
        wall: None,
        cancel: Some(&cancel),
        trigger: CredentialStatus::Refreshing,
        advance: Duration::ZERO,
    };
    let runtime = runtime_with(&harness, &harness.http, &harness.device, &cancel);

    let result = run_credential_lifecycle(&runtime, &hook, &request(), &EnsureMode::NonInteractive);

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation raised during the intent commit must return Cancelled, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing],
        "the durable intent commit must remain after cancellation"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "cancellation after the intent commit must send no refresh request"
    );
}

#[test]
fn cancellation_during_refresh_http_request_prevents_replacement() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let cancel = CancelFlag::new();
    queue_refresh(&harness);
    let http = CancelOnRefresh {
        inner: &harness.http,
        cancel: &cancel,
    };
    let runtime = runtime_with(&harness, &http, &harness.device, &cancel);

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation raised during the refresh request must return Cancelled, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing],
        "the intent must remain durable and no replacement may be committed"
    );
    assert_eq!(
        harness.http.calls.borrow().as_slice(),
        ["refresh"],
        "the cancelled refresh request must be the only HTTP call"
    );
}

#[test]
fn cancellation_during_validation_response_prevents_release_and_witness() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    let cancel = CancelFlag::new();
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Accepted));
    let http = CancelOnValidate {
        inner: &harness.http,
        cancel: &cancel,
    };
    let runtime = runtime_with(&harness, &http, &harness.device, &cancel);

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation raised during validation must return Cancelled, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a cancelled validation must not commit anything"
    );
    assert!(
        harness
            .witnesses
            .witnessed_at(CredentialGeneration::from_u128(7))
            .expect("the witness registry should remain readable")
            .is_none(),
        "a cancelled validation must not record a witness"
    );
}

/// Runs a commit that raises cancellation on Ready and asserts the durable
/// Ready record remains without a witness.
fn assert_cancel_during_ready_commit(
    harness: &Harness,
    session: &CommitHook<'_>,
    cancel: &CancelFlag,
    interactive: bool,
) {
    let runtime = runtime_with(harness, &harness.http, &harness.device, cancel);
    let result = if interactive {
        let present = |_prompt: &DeviceLoginPrompt| {};
        run_credential_lifecycle(
            &runtime,
            session,
            &request(),
            &EnsureMode::Interactive(&present),
        )
    } else {
        run_credential_lifecycle(&runtime, session, &request(), &EnsureMode::NonInteractive)
    };

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation raised during the Ready commit must return Cancelled, got {result:?}"
    );
    assert!(
        matches!(
            &*harness.session.state.borrow(),
            LoadedCredential::Versioned {
                status: CredentialStatus::Ready,
                ..
            }
        ),
        "the durable Ready commit must remain complete after cancellation"
    );
    assert!(
        harness
            .witnesses
            .witnessed_at(CredentialGeneration::from_u128(1_000))
            .expect("the witness registry should remain readable")
            .is_none(),
        "cancellation after the Ready commit must not mark a witness"
    );
}

#[test]
fn cancellation_during_refresh_replacement_commit_leaves_durable_ready_without_witness() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let cancel = CancelFlag::new();
    queue_refresh(&harness);
    let hook = CommitHook {
        inner: &harness.session,
        clock: None,
        wall: None,
        cancel: Some(&cancel),
        trigger: CredentialStatus::Ready,
        advance: Duration::ZERO,
    };

    assert_cancel_during_ready_commit(&harness, &hook, &cancel, false);
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "the refresh path must leave its durable Ready commit in place"
    );
}

#[test]
fn cancellation_during_device_replacement_commit_leaves_durable_ready_without_witness() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let cancel = CancelFlag::new();
    let hook = CommitHook {
        inner: &harness.session,
        clock: None,
        wall: None,
        cancel: Some(&cancel),
        trigger: CredentialStatus::Ready,
        advance: Duration::ZERO,
    };

    assert_cancel_during_ready_commit(&harness, &hook, &cancel, true);
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow, CredentialStatus::Ready],
        "the device path must leave its durable Ready commit in place"
    );
}

#[test]
fn a_failed_retirement_commit_emits_no_reauthentication_event() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    harness.session.fail_after(0);

    let (result, logs) = capture_info_logs(|| run_interactive(&harness, &harness.session))
        .expect("capturing logs should succeed");

    assert!(
        matches!(result, Err(LifecycleFailure::Storage(FakeStoreError))),
        "a failed retirement must surface as storage failure, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a failed retirement must not commit anything"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "a failed retirement must not start a device request"
    );
    assert!(
        !has_event(&logs, "reauthentication_required"),
        "a failed retirement must not emit reauthentication_required: {logs}"
    );
}

#[test]
fn a_failed_legacy_migration_emits_no_storage_event() {
    let harness = Harness::new(
        LoadedCredential::Legacy(AccessToken::new("gho_legacy", ["repo"])),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Ok(ValidationOutcome::Accepted));
    harness.session.fail_after(0);

    let (result, logs) =
        capture_info_logs(|| harness.run()).expect("capturing logs should succeed");

    assert!(
        matches!(result, Err(LifecycleFailure::Storage(FakeStoreError))),
        "a failed migration commit must surface as storage failure, got {result:?}"
    );
    assert!(
        !has_event(&logs, "token_stored"),
        "a failed legacy migration must not emit token_stored: {logs}"
    );
}
