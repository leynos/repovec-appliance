//! Terminal device-flow outcome tests.
//!
//! They cover denial, expiry, and unsupported errors without a token.

use std::time::Duration;

use repovec_core::github_oauth::TokenPollOutcome;
use rstest::rstest;

use super::{
    login_request,
    recording_sleeper,
    support::{FakeApi, FakeStore, RecordingSleeper},
};
use crate::github_device_flow::{
    DeviceFlowLoginRequest,
    DeviceFlowRunError,
    DeviceFlowRuntime,
    TerminalDeviceFlowError,
    complete_device_flow,
};

/// The adapter response, terminal error, and post-condition one case pins.
struct TerminalCase {
    /// Scripted adapter responses for the flow.
    api: FakeApi,
    /// Terminal error the flow must report.
    expected_error: TerminalDeviceFlowError,
    /// Token poll requests the flow must have sent.
    expected_polls: u32,
    /// Assertion checking the observable post-condition.
    assert_post_condition: fn(&FakeStore, &RecordingSleeper),
}

#[rstest]
#[case::access_denied(TerminalCase {
    api: FakeApi::new(vec![TokenPollOutcome::AccessDenied]),
    expected_error: TerminalDeviceFlowError::AccessDenied,
    expected_polls: 1,
    assert_post_condition: token_store_is_empty,
})]
#[case::local_expiry(TerminalCase {
    api: FakeApi::new(vec![TokenPollOutcome::AuthorizationPending])
        .with_expires_in(Duration::from_secs(4)),
    expected_error: TerminalDeviceFlowError::ExpiredToken,
    expected_polls: 0,
    assert_post_condition: no_sleep_before_the_deadline,
})]
fn terminal_outcomes_stop_without_side_effects(
    login_request: DeviceFlowLoginRequest,
    recording_sleeper: RecordingSleeper,
    #[case] case: TerminalCase,
) {
    let store = FakeStore::new();

    let runtime = DeviceFlowRuntime::new(&case.api, &store, &recording_sleeper);
    let result = complete_device_flow(&runtime, &login_request, |_| {});

    assert!(
        matches!(
            result,
            Err(DeviceFlowRunError::Terminal(error)) if error == case.expected_error
        ),
        "the flow must end with {:?}, got {result:?}",
        case.expected_error
    );
    assert_eq!(
        case.api.poll_requests(),
        case.expected_polls,
        "the flow must send exactly {:?} token polls before {:?}",
        case.expected_polls,
        case.expected_error
    );
    (case.assert_post_condition)(&store, &recording_sleeper);
}

/// Access denial must not leave a token behind.
fn token_store_is_empty(store: &FakeStore, _sleeper: &RecordingSleeper) {
    assert!(
        store.credentials.borrow().is_empty(),
        "a terminal outcome must not commit a credential"
    );
}

/// Local expiry must be detected before another sleep is attempted.
fn no_sleep_before_the_deadline(_store: &FakeStore, sleeper: &RecordingSleeper) {
    assert!(
        sleeper.sleeps.borrow().is_empty(),
        "local expiry must be detected before sleeping"
    );
}
