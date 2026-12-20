//! Policy tests for rejection recovery without an OAuth client identifier.
//!
//! Recovery cannot refresh or start device authorization when no client
//! identifier is configured. The core policy distinguishes preserving a
//! refreshable or interactive rejected pair under a fresh, unreleasable
//! generation from retiring an unrefreshable non-interactive record.

use std::time::Duration;

use rstest::rstest;

use super::{
    CredentialGeneration,
    CredentialLifetime,
    CredentialMetadata,
    LifecycleDecision,
    LifecycleObservation,
    LifecycleState,
    Prompting,
    TimeEvidence,
    UnixSeconds,
    ValidationEvidence,
    Witness,
    decide_lifecycle,
};

/// Builds metadata issued at 100 seconds with optional access and refresh.
fn metadata(has_refresh: bool) -> CredentialMetadata {
    CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        UnixSeconds::new(100),
        CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: has_refresh.then(|| Duration::from_mins(10)),
        },
        has_refresh,
    )
}

/// Builds a rejected observation at 200 seconds.
fn rejected(prompting: Prompting, client_configured: bool) -> LifecycleObservation {
    LifecycleObservation {
        time: TimeEvidence::at(UnixSeconds::new(200)),
        validation: ValidationEvidence::Rejected,
        prompting,
        client_configured,
    }
}

#[rstest]
#[case::refreshable_interactive(true, Prompting::Interactive)]
#[case::refreshable_non_interactive(true, Prompting::NonInteractive)]
#[case::unrefreshable_interactive(false, Prompting::Interactive)]
fn a_rejection_without_a_client_invalidates_while_recovery_is_possible(
    #[case] has_refresh: bool,
    #[case] prompting: Prompting,
) {
    let state = LifecycleState::Ready {
        metadata: metadata(has_refresh),
        witness: Witness::Witnessed,
    };

    assert_eq!(
        decide_lifecycle(&state, &rejected(prompting, false)),
        LifecycleDecision::InvalidateRejected,
        "a rejection needing a client identifier must rotate the generation instead",
    );
}

#[test]
fn an_unrefreshable_non_interactive_rejection_without_a_client_retires() {
    let state = LifecycleState::Ready {
        metadata: metadata(false),
        witness: Witness::Witnessed,
    };

    assert_eq!(
        decide_lifecycle(&state, &rejected(Prompting::NonInteractive, false)),
        LifecycleDecision::ReauthenticationRequired,
        "a direct retirement needs no client identifier",
    );
}

#[rstest]
#[case::refreshable(true, Prompting::NonInteractive, LifecycleDecision::Refresh)]
#[case::interactive(false, Prompting::Interactive, LifecycleDecision::BeginDeviceFlow)]
#[case::non_interactive(
    false,
    Prompting::NonInteractive,
    LifecycleDecision::ReauthenticationRequired
)]
fn a_rejection_with_a_client_recovers_normally(
    #[case] has_refresh: bool,
    #[case] prompting: Prompting,
    #[case] expected: LifecycleDecision,
) {
    let state = LifecycleState::Ready {
        metadata: metadata(has_refresh),
        witness: Witness::Witnessed,
    };

    assert_eq!(
        decide_lifecycle(&state, &rejected(prompting, true)),
        expected,
        "a configured client must restore the normal recovery decision",
    );
}
