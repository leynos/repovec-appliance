//! Snapshot contracts for redacted lifecycle events and typed failures.
//!
//! They keep credential sentinels out of text and JSON event output.

use std::{fmt, time::Duration};

use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    TerminalDeviceFlowError,
    lifecycle::{CredentialGeneration, CredentialLifetime, RefreshToken},
};

use super::{Failure, FakeDeviceError, FakeStoreError, Harness, LifecycleFailure, metadata, ready};
use crate::{
    github_token_lifecycle::{ConfigurationError, RefreshOutcome, events},
    tracing_test::{capture_info_json_logs, capture_info_logs},
};

/// Emits every lifecycle event once with a fixed generation.
fn emit_all_events(generation: CredentialGeneration) {
    events::token_loaded(generation, "ready");
    events::token_expired(generation, "known_deadline");
    events::token_rejected(generation);
    events::validation_accepted(generation);
    events::validation_uncertain("uncertain_transport");
    events::refresh_started(generation);
    events::refresh_succeeded(generation);
    events::refresh_failed(generation, "refresh_uncertain");
    events::reauthentication_required(generation, "device_flow_required");
    events::token_stored(generation, "refreshed");
    events::token_rejection_stale(generation, None);
    events::token_rejection_unrecorded(generation);
}

#[test]
fn lifecycle_events_render_the_same_redacted_contract_in_text_and_json() {
    let generation = CredentialGeneration::from_u128(7);
    let ((), text) = capture_info_logs(|| emit_all_events(generation))
        .expect("capturing text logs should succeed");
    let ((), json) = capture_info_json_logs(|| emit_all_events(generation))
        .expect("capturing JSON logs should succeed");

    for sentinel in ["gho_", "ghr_", "device-", "USER-"] {
        assert!(
            !text.contains(sentinel) && !json.contains(sentinel),
            "no event may reveal {sentinel:?}: text={text} json={json}"
        );
    }
    insta::assert_snapshot!("lifecycle_events_text", text);
    insta::assert_snapshot!("lifecycle_events_json", json);
}

#[test]
fn typed_failures_render_without_credentials() {
    let failures = [
        Failure::Busy,
        Failure::ReauthenticationRequired,
        Failure::Retryable,
        Failure::Storage(FakeStoreError),
        Failure::Terminal(TerminalDeviceFlowError::AccessDenied),
        Failure::DeviceFlowOAuth(FakeDeviceError),
        Failure::Configuration(ConfigurationError::Request {
            reason: "test configuration",
        }),
        Failure::Configuration(ConfigurationError::ClientNotConfigured),
        Failure::Cancelled,
        Failure::BudgetExceeded,
    ];
    let rendered = failures
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        !rendered.contains("gho_") && !rendered.contains("ghr_"),
        "a typed failure must not reveal a credential: {rendered}"
    );
    insta::assert_snapshot!("lifecycle_failure_text", rendered);
}

#[test]
fn a_live_operation_never_renders_credential_bearing_inputs() {
    let old_access = "gho_sentinel_access_old";
    let old_refresh = "ghr_sentinel_refresh_old";
    let new_access = "gho_sentinel_access_new";
    let new_refresh = "ghr_sentinel_refresh_new";

    let make_harness = || {
        let harness = Harness::new(
            ready(
                IssuedCredential {
                    access_token: AccessToken::new(old_access, ["repo"]),
                    refresh_token: Some(RefreshToken::new(old_refresh)),
                    lifetime: CredentialLifetime {
                        access: Some(Duration::from_secs(60)),
                        refresh: Some(Duration::from_secs(600)),
                    },
                },
                metadata(7, 100, true),
            ),
            200,
        );
        harness
            .http
            .refreshes
            .borrow_mut()
            .push_back(Ok(RefreshOutcome::Refreshed(IssuedCredential {
                access_token: AccessToken::new(new_access, ["repo"]),
                refresh_token: Some(RefreshToken::new(new_refresh)),
                lifetime: CredentialLifetime {
                    access: Some(Duration::from_secs(60)),
                    refresh: Some(Duration::from_secs(600)),
                },
            })));
        harness
    };

    let text_harness = make_harness();
    let (text_result, text) =
        capture_info_logs(|| text_harness.run()).expect("capturing text logs should succeed");
    text_result.expect("the refresh should release a replacement");

    let json_harness = make_harness();
    let (json_result, json) =
        capture_info_json_logs(|| json_harness.run()).expect("capturing JSON logs should succeed");
    json_result.expect("the refresh should release a replacement");

    for sentinel in [
        old_access,
        old_refresh,
        new_access,
        new_refresh,
        "gho_",
        "ghr_",
    ] {
        assert!(
            !text.contains(sentinel) && !json.contains(sentinel),
            "a live lifecycle event must not reveal {sentinel:?}: text={text} json={json}"
        );
    }
    assert!(
        text.contains("refresh_succeeded") && json.contains("refresh_succeeded"),
        "the live operation must emit the refresh events under test: text={text} json={json}"
    );
}

/// Sentinel secret a careless source error might carry into diagnostics.
const SENTINEL_SECRET: &str = "ghp_SENTINEL_SOURCE_SECRET";

/// A source error whose rendered text contains the sentinel secret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SentinelStoreError;

impl fmt::Display for SentinelStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "storage adapter failed near {SENTINEL_SECRET}")
    }
}

impl std::error::Error for SentinelStoreError {}

/// Lifecycle failure carrying the sentinel-bearing source error.
type SentinelFailure = LifecycleFailure<SentinelStoreError, FakeDeviceError>;

#[test]
fn a_sentinel_bearing_source_failure_is_redacted() {
    let source = SentinelStoreError;
    let source_text = source.to_string();
    assert!(
        source_text.contains(SENTINEL_SECRET),
        "the source's display must carry the sentinel precondition: {source_text}"
    );
    let failure = SentinelFailure::Storage(source);
    let rendered = failure.to_string();

    assert!(
        rendered.contains("the GitHub credential could not be stored"),
        "the display form must state the public storage failure: {rendered}"
    );
    assert!(
        !rendered.contains(SENTINEL_SECRET),
        "the display form must redact the source's sentinel: {rendered}"
    );
}
