//! Snapshot contracts for redacted lifecycle events and typed failures.

use repovec_core::github_oauth::{TerminalDeviceFlowError, lifecycle::CredentialGeneration};

use super::{Failure, FakeDeviceError, FakeStoreError};
use crate::{
    github_token_lifecycle::{ConfigurationError, events},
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
