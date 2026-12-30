//! Tests for GitHub OAuth device-flow policy.
//!
//! They check device authorization, polling outcomes, and error redaction.

use std::time::Duration;

use proptest::prelude::*;
use rstest::rstest;

use super::{
    AccessToken,
    DeviceCode,
    DeviceFlowErrorCode,
    IssuedCredential,
    PollDecision,
    SLOW_DOWN_EXTRA_DELAY,
    TerminalDeviceFlowError,
    TokenPollOutcome,
    UserCode,
    apply_poll_outcome,
    classify_device_flow_error,
    lifecycle::CredentialLifetime,
};

/// Builds one issued credential for outcome tests.
fn issued(secret: &str) -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: None,
        lifetime: CredentialLifetime::default(),
    }
}

#[rstest]
#[case(
    DeviceFlowErrorCode::AuthorizationPending,
    Some(TokenPollOutcome::AuthorizationPending)
)]
#[case(DeviceFlowErrorCode::SlowDown, Some(TokenPollOutcome::SlowDown))]
#[case(
    DeviceFlowErrorCode::AccessDenied,
    Some(TokenPollOutcome::AccessDenied)
)]
#[case(
    DeviceFlowErrorCode::ExpiredToken,
    Some(TokenPollOutcome::ExpiredToken)
)]
#[case(DeviceFlowErrorCode::Unsupported, None)]
fn device_code_errors_are_classified(
    #[case] error: DeviceFlowErrorCode,
    #[case] expected: Option<TokenPollOutcome>,
) {
    assert_eq!(
        classify_device_flow_error(error),
        expected,
        "each device-flow error code must map to its expected poll outcome"
    );
}

#[rstest]
#[case::authorization_pending(TokenPollOutcome::AuthorizationPending, Duration::ZERO)]
#[case::slow_down(TokenPollOutcome::SlowDown, SLOW_DOWN_EXTRA_DELAY)]
fn active_outcomes_keep_or_extend_the_interval(
    #[case] outcome: TokenPollOutcome,
    #[case] extra_delay: Duration,
) {
    let interval = Duration::from_secs(7);

    let decision = apply_poll_outcome(outcome, interval);

    assert_eq!(
        decision,
        PollDecision::Continue {
            next_interval: interval + extra_delay
        },
        "an active outcome must keep or extend the polling interval"
    );
}

#[test]
fn slow_down_saturates_extreme_active_interval() {
    let decision = apply_poll_outcome(TokenPollOutcome::SlowDown, Duration::MAX);

    assert_eq!(
        decision,
        PollDecision::Continue {
            next_interval: Duration::MAX
        },
        "slow_down must saturate at the maximum duration"
    );
}

#[rstest]
#[case(TokenPollOutcome::AccessDenied, TerminalDeviceFlowError::AccessDenied)]
#[case(TokenPollOutcome::ExpiredToken, TerminalDeviceFlowError::ExpiredToken)]
fn terminal_outcomes_stop_polling(
    #[case] outcome: TokenPollOutcome,
    #[case] expected: TerminalDeviceFlowError,
) {
    let decision = apply_poll_outcome(outcome, Duration::from_secs(5));

    assert_eq!(
        decision,
        PollDecision::Failed(expected),
        "a terminal outcome must stop polling with its expected error"
    );
}

#[test]
fn authorized_outcome_returns_redacted_token() {
    let decision = apply_poll_outcome(
        TokenPollOutcome::Authorized(issued("gho_secret")),
        Duration::from_secs(5),
    );

    assert!(
        matches!(decision, PollDecision::Complete(_)),
        "an authorized outcome must complete polling"
    );
    assert!(
        !format!("{decision:?}").contains("gho_secret"),
        "a completed decision must not render its access token"
    );
}

#[test]
fn secret_debug_output_is_redacted() {
    let token = AccessToken::new("gho_secret", ["repo"]);

    assert!(
        !format!("{:?}", DeviceCode::new("device-secret")).contains("device-secret"),
        "device codes must be redacted in debug output"
    );
    assert!(
        !format!("{:?}", UserCode::new("ABCD-1234")).contains("ABCD-1234"),
        "user codes must be redacted in debug output"
    );
    assert!(
        !format!("{token:?}").contains("gho_secret"),
        "access tokens must be redacted in debug output"
    );
}

proptest! {
    #[test]
    fn pending_never_reduces_the_poll_interval(seconds in 0_u64..86_400) {
        let interval = Duration::from_secs(seconds);

        let decision = apply_poll_outcome(TokenPollOutcome::AuthorizationPending, interval);

        prop_assert_eq!(decision, PollDecision::Continue { next_interval: interval });
    }

    #[test]
    fn slow_down_monotonically_increases_the_poll_interval(seconds in 0_u64..86_400) {
        let interval = Duration::from_secs(seconds);

        let decision = apply_poll_outcome(TokenPollOutcome::SlowDown, interval);

        match decision {
            PollDecision::Continue { next_interval } => {
                prop_assert_eq!(next_interval, interval.saturating_add(SLOW_DOWN_EXTRA_DELAY));
            }
            unexpected => prop_assert!(false, "unexpected decision: {unexpected:?}"),
        }
    }
}
