//! Classification and recovery routing cases driven through core decisions.
//!
//! These cases exercise the adapter's classification of durably unreleasable
//! records and the preconditions of the refresh exchange.

use rstest::rstest;

use super::*;
use crate::{github_token_lifecycle::ConfigurationError, tracing_test::capture_info_logs};

#[test]
fn a_missing_client_id_is_configuration_failure_and_keeps_the_refresh_pair() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );

    let result = harness.run_request(&EnsureMode::NonInteractive, None);

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::ClientNotConfigured
            ))
        ),
        "a missing OAuth client identifier must be a typed configuration failure, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a missing client identifier must not destroy the refreshable record"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "no refresh request may be sent without a client identifier"
    );
}

#[test]
fn an_expired_unrefreshable_interactive_missing_client_reports_configuration() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let present = |_prompt: &DeviceLoginPrompt| {};

    let result = harness.run_request(&EnsureMode::Interactive(&present), None);

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::ClientNotConfigured
            ))
        ),
        "interactive device recovery without a client must report configuration, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "configuration-required must leave the stored record intact"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "no device authorization may start without a client identifier"
    );
}

#[test]
fn an_expired_unrefreshable_non_interactive_missing_client_retires() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);

    let result = harness.run_request(&EnsureMode::NonInteractive, None);

    assert!(
        matches!(result, Err(LifecycleFailure::ReauthenticationRequired)),
        "non-interactive unrefreshable recovery needs no client and must require login, got \
         {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "the unreleasable record must be retired"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "non-interactive recovery must not start device authorization"
    );
}

#[test]
fn a_configuration_error_on_refresh_restores_the_ready_record() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Err(HttpError::Configuration { reason: "test" }));

    let result = harness.run();

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::Request { .. }
            ))
        ),
        "a configuration failure must be reported as configuration, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "a configuration failure must restore Ready so the pair stays refreshable"
    );
    match &*harness.session.state.borrow() {
        LoadedCredential::Versioned {
            status, credential, ..
        } => {
            assert_eq!(
                *status,
                CredentialStatus::Ready,
                "the restored record must be ready again"
            );
            assert!(
                credential.refresh_token.is_some(),
                "the restored record must keep its refresh credential"
            );
        }
        other => panic!("the record must stay versioned, got {other:?}"),
    }
}

/// An adapter failure a preparation test injects before the refresh exchange.
#[derive(Clone, Copy, Debug)]
enum PreparationFailure {
    /// The wall clock fails to produce a representable instant.
    WallClock,
    /// The generation source fails to produce a generation.
    Generation,
}

impl PreparationFailure {
    /// Makes the harness fail at this preparation step.
    fn apply(self, harness: &mut Harness) {
        match self {
            Self::WallClock => harness.fail_wall(),
            Self::Generation => harness.fail_generation(),
        }
    }

    /// Returns whether `failure` is the configuration error this case expects.
    fn is_expected(self, failure: &Failure) -> bool {
        match self {
            Self::WallClock => matches!(
                failure,
                LifecycleFailure::Configuration(ConfigurationError::Clock(_))
            ),
            Self::Generation => matches!(
                failure,
                LifecycleFailure::Configuration(ConfigurationError::Generation(_))
            ),
        }
    }

    /// Returns the diagnostic phrase naming the failed preparation step.
    const fn description(self) -> &'static str {
        match self {
            Self::WallClock => "an unusable wall clock",
            Self::Generation => "an unusable generation source",
        }
    }
}

#[rstest]
#[case::wall_clock(PreparationFailure::WallClock)]
#[case::generation(PreparationFailure::Generation)]
fn a_preparation_failure_before_refresh_leaves_no_intent(#[case] failure: PreparationFailure) {
    let mut harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    failure.apply(&mut harness);

    let result = harness.run();

    assert!(
        matches!(&result, Err(actual) if failure.is_expected(actual)),
        "{} must be a configuration failure, got {result:?}",
        failure.description()
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "{} must not record a refresh intent",
        failure.description()
    );
}

#[test]
fn a_non_interactive_refreshing_record_retires_with_reauthentication_reason() {
    let src = LoadedCredential::Versioned {
        status: CredentialStatus::Refreshing,
        credential: issued_with_refresh("gho_old"),
        metadata: metadata(7, 100, true),
    };
    let harness = Harness::new(src, 200);

    let (result, logs) =
        capture_info_logs(|| harness.run()).expect("capturing lifecycle logs should succeed");

    assert!(
        matches!(result, Err(LifecycleFailure::ReauthenticationRequired)),
        "a non-interactive Refreshing record must require reauthentication, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "the Refreshing record must be retired"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "a non-interactive run must not start a device flow"
    );
    assert!(
        logs.contains("event=\"reauthentication_required\"")
            && logs.contains("reason=\"reauthentication_required\""),
        "retirement must record the core-selected reason: {logs}"
    );
}

#[test]
fn an_interactive_refreshing_record_starts_the_device_flow() {
    let src = LoadedCredential::Versioned {
        status: CredentialStatus::Refreshing,
        credential: issued_with_refresh("gho_old"),
        metadata: metadata(7, 100, true),
    };
    let harness = Harness::new(src, 200);
    let present = |_prompt: &DeviceLoginPrompt| {};

    let (result, logs) = capture_info_logs(|| harness.run_mode(&EnsureMode::Interactive(&present)))
        .expect("capturing lifecycle logs should succeed");

    assert!(
        result.is_ok(),
        "an interactive Refreshing record may recover through one device flow: {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow, CredentialStatus::Ready],
        "the interrupted pair must be retired before the fresh credential is stored"
    );
    assert_eq!(
        harness.device.requests.get(),
        1,
        "the interactive recovery must start one device authorization"
    );
    assert!(
        logs.contains("reason=\"device_flow_required\""),
        "the retirement must name the device-flow recovery: {logs}"
    );
}

#[test]
fn a_non_interactive_needs_device_flow_record_reports_without_a_commit() {
    let src = LoadedCredential::Versioned {
        status: CredentialStatus::NeedsDeviceFlow,
        credential: issued_with_refresh("gho_old"),
        metadata: metadata(7, 100, true),
    };
    let harness = Harness::new(src, 200);

    let (result, logs) =
        capture_info_logs(|| harness.run()).expect("capturing lifecycle logs should succeed");

    assert!(
        matches!(result, Err(LifecycleFailure::ReauthenticationRequired)),
        "a NeedsDeviceFlow record must require a fresh login, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "an already-retired record needs no further commit"
    );
    assert!(
        logs.contains("event=\"reauthentication_required\"")
            && logs.contains("reason=\"reauthentication_required\""),
        "the reason must match the core-selected decision: {logs}"
    );
}

#[test]
fn an_interactive_needs_device_flow_record_starts_the_device_flow() {
    let src = LoadedCredential::Versioned {
        status: CredentialStatus::NeedsDeviceFlow,
        credential: issued_with_refresh("gho_old"),
        metadata: metadata(7, 100, true),
    };
    let harness = Harness::new(src, 200);
    let present = |_prompt: &DeviceLoginPrompt| {};

    let result = harness
        .run_mode(&EnsureMode::Interactive(&present))
        .expect("an interactive NeedsDeviceFlow record should recover");

    assert_eq!(
        result.token.secret(),
        "gho_new",
        "the device flow should release the new token"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Ready],
        "the already-retired record needs only the fresh Ready commit"
    );
    assert_eq!(
        harness.device.requests.get(),
        1,
        "the interactive run should start one device flow"
    );
}

#[test]
fn a_rejected_refresh_uses_the_core_prompting_decision() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Rejected));

    let (result, logs) =
        capture_info_logs(|| harness.run()).expect("capturing lifecycle logs should succeed");

    assert!(
        matches!(result, Err(LifecycleFailure::ReauthenticationRequired)),
        "a rejected refresh in non-interactive mode must require reauthentication, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [
            CredentialStatus::Refreshing,
            CredentialStatus::NeedsDeviceFlow
        ],
        "the rejected pair must be retired"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "non-interactive rejection must not start a device flow"
    );
    assert!(
        logs.contains("reason=\"reauthentication_required\""),
        "the core decision must supply the retirement reason: {logs}"
    );
}
