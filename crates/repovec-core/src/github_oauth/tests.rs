//! Tests for GitHub OAuth device-flow policy.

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
    assert_eq!(classify_device_flow_error(error), expected);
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
    );
}

#[test]
fn slow_down_saturates_extreme_active_interval() {
    let decision = apply_poll_outcome(TokenPollOutcome::SlowDown, Duration::MAX);

    assert_eq!(
        decision,
        PollDecision::Continue {
            next_interval: Duration::MAX
        }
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

    assert_eq!(decision, PollDecision::Failed(expected));
}

#[test]
fn authorized_outcome_returns_redacted_token() {
    let decision = apply_poll_outcome(
        TokenPollOutcome::Authorized(issued("gho_secret")),
        Duration::from_secs(5),
    );

    assert!(matches!(decision, PollDecision::Complete(_)));
    assert!(!format!("{decision:?}").contains("gho_secret"));
}

#[test]
fn secret_debug_output_is_redacted() {
    let token = AccessToken::new("gho_secret", ["repo"]);

    assert!(!format!("{:?}", DeviceCode::new("device-secret")).contains("device-secret"));
    assert!(!format!("{:?}", UserCode::new("ABCD-1234")).contains("ABCD-1234"));
    assert!(!format!("{token:?}").contains("gho_secret"));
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
