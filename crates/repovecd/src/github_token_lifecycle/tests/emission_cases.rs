//! Operation-level event emission: the events the operation itself must emit.
//!
//! The snapshot suite calls `events::*` directly, so deleting a call site would
//! leave it green. These cases drive the real operation and assert that the
//! committed events appear in order, so removing an emission fails the test.

use repovec_core::github_oauth::lifecycle::CredentialGeneration;

use super::*;
use crate::tracing_test::capture_info_logs;

/// Extracts the value of the `event` field from one formatted text line.
fn event_name(line: &str) -> Option<&str> {
    line.split_once("event=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(name, _)| name)
}

/// Returns the emitted event names, in the order they were logged.
fn emitted_events(logs: &str) -> Vec<&str> { logs.lines().filter_map(event_name).collect() }

/// Returns the index of the first occurrence of `event`, if any.
fn position(events: &[&str], event: &str) -> Option<usize> {
    events.iter().position(|logged| *logged == event)
}

#[test]
fn an_expired_refreshable_credential_emits_refresh_and_storage_events() {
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

    let (result, logs) =
        capture_info_logs(|| harness.run()).expect("capturing logs should succeed");
    result.expect("the refresh should release a replacement");
    let events = emitted_events(&logs);

    let started = position(&events, "refresh_started").expect("refresh_started must be emitted");
    let succeeded =
        position(&events, "refresh_succeeded").expect("refresh_succeeded must be emitted");
    let stored = position(&events, "token_stored").expect("token_stored must be emitted");
    assert!(
        started < succeeded && succeeded < stored,
        "refresh must be started, then succeed, then be stored: {events:?}"
    );
    assert!(
        logs.contains("outcome=\"refreshed\""),
        "the stored event must name the refreshed outcome: {logs}"
    );
}

#[test]
fn an_interactive_device_flow_emits_reauthentication_and_stored_events() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let present = |_prompt: &DeviceLoginPrompt| {};

    let (result, logs) = capture_info_logs(|| harness.run_mode(&EnsureMode::Interactive(&present)))
        .expect("capturing logs should succeed");
    result.expect("the approved flow should release a credential");
    let events = emitted_events(&logs);

    assert!(
        position(&events, "reauthentication_required").is_some(),
        "a retired credential must emit reauthentication_required: {events:?}"
    );
    assert!(
        position(&events, "token_stored").is_some(),
        "the committed flow credential must emit token_stored: {events:?}"
    );
    assert!(
        logs.contains("outcome=\"device_flow\""),
        "the stored event must name the device-flow outcome: {logs}"
    );
}

/// Reports a rejection of `reported` and returns the events it emitted.
fn rejection_events(
    harness: &Harness,
    reported: u128,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let (decision, logs) = capture_info_logs(|| {
        report_rejection(
            &harness.session,
            &harness.witnesses,
            CredentialGeneration::from_u128(reported),
            &harness.clock,
        )
    })?;
    decision?;
    Ok(emitted_events(&logs)
        .into_iter()
        .map(str::to_owned)
        .collect())
}

/// Builds a ready generation-8 record over one harness.
fn ready_eight() -> Harness {
    Harness::new(
        ready(issued_with_refresh("gho_current"), metadata(8, 100, true)),
        120,
    )
}

/// Asserts `events` contains `expected`.
fn assert_emitted(events: &[String], expected: &str) {
    assert!(
        events.iter().any(|event| event == expected),
        "the report must emit {expected}: {events:?}"
    );
}

#[test]
fn a_rejection_report_emits_a_stale_event() -> Result<(), Box<dyn std::error::Error>> {
    let harness = ready_eight();

    let events = rejection_events(&harness, 7)?;

    assert_emitted(&events, "token_rejection_stale");
    Ok(())
}

#[test]
fn a_matching_rejection_emits_a_rejected_event() -> Result<(), Box<dyn std::error::Error>> {
    let harness = ready_eight();
    harness
        .witnesses
        .mark(CredentialGeneration::from_u128(8), harness.clock.now())
        .expect("the witness registry should accept the mark");

    let events = rejection_events(&harness, 8)?;

    assert_emitted(&events, "token_rejected");
    Ok(())
}

#[test]
fn an_uncertain_validation_emits_an_uncertain_event_and_stores_nothing() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_secret"), metadata(7, 100, true)),
        120,
    );
    harness
        .http
        .validations
        .borrow_mut()
        .push_back(Err(HttpError::Uncertain));

    let (result, logs) =
        capture_info_logs(|| harness.run()).expect("capturing logs should succeed");
    assert!(
        matches!(result, Err(LifecycleFailure::Retryable)),
        "an uncertain validation must be retryable, got {result:?}"
    );
    let events = emitted_events(&logs);

    assert!(
        position(&events, "validation_uncertain").is_some(),
        "an uncertain validation must emit validation_uncertain: {events:?}"
    );
    assert!(
        position(&events, "token_stored").is_none(),
        "an uncertain validation must not claim a stored credential: {events:?}"
    );
}
