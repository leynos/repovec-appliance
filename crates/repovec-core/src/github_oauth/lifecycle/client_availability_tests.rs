//! Policy tests for recovery without an OAuth client identifier.
//!
//! Recovery cannot refresh or start device authorization when no client
//! identifier is configured. The core policy selects
//! `ConfigurationRequired` for an expired credential that needs a client,
//! preserves a rejected pair under a fresh, unreleasable generation when a
//! rejection would otherwise enter recovery, and retires an unrefreshable
//! non-interactive record without needing a client.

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

/// Builds an observation at 200 seconds with the supplied evidence.
fn observation(
    prompting: Prompting,
    client_configured: bool,
    validation: ValidationEvidence,
) -> LifecycleObservation {
    LifecycleObservation {
        time: TimeEvidence::at(UnixSeconds::new(200)),
        validation,
        prompting,
        client_configured,
    }
}

/// Builds a rejected observation at 200 seconds.
fn rejected(prompting: Prompting, client_configured: bool) -> LifecycleObservation {
    observation(prompting, client_configured, ValidationEvidence::Rejected)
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

#[rstest]
#[case::refreshable_interactive(true, Prompting::Interactive)]
#[case::refreshable_non_interactive(true, Prompting::NonInteractive)]
#[case::unrefreshable_interactive(false, Prompting::Interactive)]
fn an_expired_credential_without_a_client_requires_configuration(
    #[case] has_refresh: bool,
    #[case] prompting: Prompting,
) {
    let state = LifecycleState::Ready {
        metadata: metadata(has_refresh),
        witness: Witness::Witnessed,
    };

    assert_eq!(
        decide_lifecycle(
            &state,
            &observation(prompting, false, ValidationEvidence::NotAttempted),
        ),
        LifecycleDecision::ConfigurationRequired,
        "refresh or device authorization without a client must report configuration",
    );
}

#[test]
fn an_unrefreshable_non_interactive_expired_credential_without_a_client_retires() {
    let state = LifecycleState::Ready {
        metadata: metadata(false),
        witness: Witness::Witnessed,
    };

    assert_eq!(
        decide_lifecycle(
            &state,
            &observation(
                Prompting::NonInteractive,
                false,
                ValidationEvidence::NotAttempted,
            ),
        ),
        LifecycleDecision::ReauthenticationRequired,
        "a direct retirement needs no client identifier",
    );
}

#[rstest]
#[case::empty(
    Prompting::Interactive,
    false,
    LifecycleDecision::ConfigurationRequired
)]
#[case::empty_configured(Prompting::Interactive, true, LifecycleDecision::BeginDeviceFlow)]
#[case::empty_non_interactive(
    Prompting::NonInteractive,
    false,
    LifecycleDecision::ReauthenticationRequired
)]
#[case::needs_device_flow(
    Prompting::Interactive,
    false,
    LifecycleDecision::ConfigurationRequired
)]
#[case::refreshing(
    Prompting::Interactive,
    false,
    LifecycleDecision::ConfigurationRequired
)]
fn unreleasable_states_apply_the_client_precondition(
    #[case] prompting: Prompting,
    #[case] client_configured: bool,
    #[case] expected: LifecycleDecision,
) {
    // Every state here is durably unreleasable; the helper runs each one so
    // the shared recovery branch covers all states that need device flow.
    for state in [
        LifecycleState::Empty,
        LifecycleState::NeedsDeviceFlow,
        LifecycleState::Refreshing,
    ] {
        assert_eq!(
            decide_lifecycle(
                &state,
                &observation(
                    prompting,
                    client_configured,
                    ValidationEvidence::NotAttempted,
                ),
            ),
            expected,
            "an unreleasable state must apply the client precondition: {state:?}",
        );
    }
}
