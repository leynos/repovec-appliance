//! Unit tests for the pure credential-lifecycle policy.
//!
//! They cover expiry, validation, refresh, rejection, and publication rules.

use std::time::Duration;

use rstest::rstest;

use super::{
    CredentialGeneration,
    CredentialLifetime,
    CredentialMetadata,
    CredentialStatus,
    LifecycleDecision,
    LifecycleError,
    LifecycleObservation,
    LifecycleState,
    Prompting,
    RejectionDecision,
    StoredIdentity,
    TimeEvidence,
    UnixSeconds,
    ValidationEvidence,
    Witness,
    decide_lifecycle,
    decide_publication,
    decide_rejection,
};

/// Builds metadata issued at 100 seconds with the supplied lifetimes.
fn metadata(access: Option<u64>, refresh: Option<u64>, has_refresh: bool) -> CredentialMetadata {
    CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        UnixSeconds::new(100),
        CredentialLifetime {
            access: access.map(Duration::from_secs),
            refresh: refresh.map(Duration::from_secs),
        },
        has_refresh,
    )
}

/// Builds an observation at `now` seconds with the supplied evidence.
fn observation(
    now: i64,
    validation: ValidationEvidence,
    prompting: Prompting,
) -> LifecycleObservation {
    LifecycleObservation {
        time: TimeEvidence::at(UnixSeconds::new(now)),
        validation,
        prompting,
        client_configured: true,
    }
}

/// Builds a stored `Ready` state with the supplied witness.
fn ready(metadata: CredentialMetadata, witness: Witness) -> LifecycleState {
    LifecycleState::Ready { metadata, witness }
}

/// One decision scenario: a stored `Ready` state and one observation.
struct Scenario {
    /// In-process evidence for the stored generation.
    witness: Witness,
    /// Seconds at which the decision is evaluated.
    now: i64,
    /// Live validation evidence presented to the decision.
    validation: ValidationEvidence,
    /// Whether the invocation may prompt.
    prompting: Prompting,
}

impl Scenario {
    /// A scenario over the standard 60-second lifetime, no refresh.
    const fn new(now: i64, validation: ValidationEvidence, prompting: Prompting) -> Self {
        Self {
            witness: Witness::Unwitnessed,
            now,
            validation,
            prompting,
        }
    }

    /// Returns this scenario with the supplied witness.
    const fn witnessed(mut self, witness: Witness) -> Self {
        self.witness = witness;
        self
    }

    /// Decides this scenario and asserts the outcome.
    fn assert_decides(&self, expected: LifecycleDecision, expectation: &str) {
        let state = ready(metadata(Some(60), None, false), self.witness);
        let evidence = observation(self.now, self.validation, self.prompting);
        assert_eq!(
            decide_lifecycle(&state, &evidence),
            expected,
            "{expectation}"
        );
    }
}

#[rstest]
#[case::witnessed(120, Witness::Witnessed, LifecycleDecision::Use)]
#[case::unwitnessed(120, Witness::Unwitnessed, LifecycleDecision::Validate)]
fn a_usable_unvalidated_credential_uses_a_witness(
    #[case] now: i64,
    #[case] witness: Witness,
    #[case] expected: LifecycleDecision,
) {
    Scenario::new(
        now,
        ValidationEvidence::NotAttempted,
        Prompting::Interactive,
    )
    .witnessed(witness)
    .assert_decides(
        expected,
        &format!("witness {witness:?} at {now} seconds should decide {expected:?}"),
    );
}

#[rstest]
#[case::accepted(120, LifecycleDecision::Use)]
#[case::accepted_at_the_deadline_before_the_recheck(
    160,
    LifecycleDecision::ReauthenticationRequired
)]
fn an_accepted_credential_is_rechecked_before_release(
    #[case] now: i64,
    #[case] expected: LifecycleDecision,
) {
    Scenario::new(now, ValidationEvidence::Accepted, Prompting::NonInteractive).assert_decides(
        expected,
        &format!("an accepted credential at {now} seconds should decide {expected:?}"),
    );
}

#[rstest]
#[case::just_before(159, LifecycleDecision::Validate)]
#[case::at_the_deadline(160, LifecycleDecision::ReauthenticationRequired)]
#[case::after(161, LifecycleDecision::ReauthenticationRequired)]
fn the_deadline_comparison_treats_equality_as_expiry(
    #[case] now: i64,
    #[case] expected: LifecycleDecision,
) {
    Scenario::new(
        now,
        ValidationEvidence::NotAttempted,
        Prompting::NonInteractive,
    )
    .assert_decides(
        expected,
        &format!("the deadline is 160 seconds, so {now} should decide {expected:?}"),
    );
}

#[test]
fn a_known_expired_credential_is_never_sent_for_validation() {
    let state = ready(metadata(Some(60), Some(600), true), Witness::Unwitnessed);
    let evidence = observation(
        160,
        ValidationEvidence::NotAttempted,
        Prompting::Interactive,
    );

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::Refresh,
        "an expired credential with a usable refresh must refresh, not validate"
    );
}

#[rstest]
#[case::no_refresh(metadata(Some(60), None, false), LifecycleDecision::BeginDeviceFlow)]
#[case::refresh_at_deadline(metadata(Some(60), Some(60), true), LifecycleDecision::BeginDeviceFlow)]
fn a_rejected_credential_recovers_through_available_capability(
    #[case] metadata: CredentialMetadata,
    #[case] expected: LifecycleDecision,
) {
    let state = ready(metadata, Witness::Unwitnessed);
    let evidence = observation(160, ValidationEvidence::Rejected, Prompting::Interactive);

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        expected,
        "a rejected credential should decide {expected:?}"
    );
}

#[rstest]
#[case::interactive(Prompting::Interactive, LifecycleDecision::BeginDeviceFlow)]
#[case::non_interactive(Prompting::NonInteractive, LifecycleDecision::ReauthenticationRequired)]
fn recovery_without_refresh_respects_prompting(
    #[case] prompting: Prompting,
    #[case] expected: LifecycleDecision,
) {
    let state = ready(metadata(Some(60), None, false), Witness::Witnessed);
    let evidence = observation(160, ValidationEvidence::Rejected, prompting);

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        expected,
        "prompting {prompting:?} should decide {expected:?}"
    );
}

#[rstest]
#[case::empty(LifecycleState::Empty)]
#[case::refreshing(LifecycleState::Refreshing)]
#[case::needs_device_flow(LifecycleState::NeedsDeviceFlow)]
fn non_ready_states_never_release_a_credential(#[case] state: LifecycleState) {
    let evidence = observation(
        120,
        ValidationEvidence::NotAttempted,
        Prompting::Interactive,
    );

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::BeginDeviceFlow,
        "{state:?} must begin device authorization, never release a credential"
    );
}

#[test]
fn a_transient_validation_failure_changes_nothing() {
    let state = ready(metadata(Some(60), Some(600), true), Witness::Unwitnessed);
    let evidence = observation(
        200,
        ValidationEvidence::TransientFailure,
        Prompting::Interactive,
    );

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::Retryable,
        "a transient failure must stay retryable even once a deadline has passed"
    );
}

#[test]
fn a_wall_clock_before_recorded_evidence_fails_closed() {
    let state = ready(metadata(Some(600), None, false), Witness::Unwitnessed);
    let evidence = observation(99, ValidationEvidence::NotAttempted, Prompting::Interactive);

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::FailClosed(LifecycleError::ClockInconsistent),
        "a clock earlier than issuance must fail closed before any request"
    );
}

#[test]
fn a_monotonic_elapsed_time_reaches_the_advertised_lifetime() {
    let state = ready(metadata(Some(60), None, false), Witness::Witnessed);
    let evidence = LifecycleObservation {
        time: TimeEvidence {
            elapsed_since_issue: Some(Duration::from_secs(60)),
            ..TimeEvidence::at(UnixSeconds::new(120))
        },
        validation: ValidationEvidence::NotAttempted,
        prompting: Prompting::NonInteractive,
        client_configured: true,
    };

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::ReauthenticationRequired,
        "the monotonic bound must expire the credential even when the wall clock has not"
    );
}

#[test]
fn a_lifetime_that_overflows_the_clock_fails_closed() {
    let overflowed = CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        UnixSeconds::new(i64::MAX - 5),
        CredentialLifetime {
            access: Some(Duration::from_secs(10)),
            refresh: None,
        },
        false,
    );
    let state = ready(overflowed, Witness::Witnessed);
    let evidence = observation(
        i64::MAX,
        ValidationEvidence::NotAttempted,
        Prompting::Interactive,
    );

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::FailClosed(LifecycleError::InvalidMetadata),
        "an unrepresentable deadline must fail closed, never mean an unlimited lifetime"
    );
}

#[test]
fn a_zero_lifetime_is_immediately_expired() {
    let state = ready(metadata(Some(0), None, false), Witness::Witnessed);
    let evidence = observation(
        100,
        ValidationEvidence::NotAttempted,
        Prompting::Interactive,
    );

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::BeginDeviceFlow,
        "a zero lifetime must expire at the issuance instant"
    );
}

#[rstest]
#[case::just_before(159, Ok(()))]
#[case::at_the_access_deadline(160, Err(LifecycleError::UnusableReplacement))]
fn publication_rechecks_the_access_deadline(
    #[case] now: i64,
    #[case] expected: Result<(), LifecycleError>,
) {
    let metadata = metadata(Some(60), None, false);

    assert_eq!(
        decide_publication(&metadata, TimeEvidence::at(UnixSeconds::new(now))),
        expected,
        "publication at {now} seconds should yield {expected:?}"
    );
}

#[test]
fn publication_rechecks_the_refresh_deadline() {
    let metadata = metadata(Some(600), Some(60), true);

    assert_eq!(
        decide_publication(&metadata, TimeEvidence::at(UnixSeconds::new(160))),
        Err(LifecycleError::UnusableReplacement),
        "a replacement whose refresh credential is already expired must not be published"
    );
}

#[test]
fn publication_rejects_a_clock_earlier_than_recorded_evidence() {
    let metadata = metadata(Some(600), None, false);

    assert_eq!(
        decide_publication(&metadata, TimeEvidence::at(UnixSeconds::new(99))),
        Err(LifecycleError::ClockInconsistent),
        "publication must fail closed on inconsistent clock evidence"
    );
}

#[rstest]
#[case::matching_ready(CredentialStatus::Ready, 1, RejectionDecision::Retire)]
#[case::matching_refreshing(CredentialStatus::Refreshing, 1, RejectionDecision::AlreadyRetired)]
#[case::matching_retired(
    CredentialStatus::NeedsDeviceFlow,
    1,
    RejectionDecision::AlreadyRetired
)]
#[case::stale_ready(CredentialStatus::Ready, 2, RejectionDecision::Superseded)]
fn a_rejection_retires_only_the_generation_it_names(
    #[case] status: CredentialStatus,
    #[case] stored: u128,
    #[case] expected: RejectionDecision,
) {
    let identity = StoredIdentity::new(status, CredentialGeneration::from_u128(stored));

    assert_eq!(
        decide_rejection(Some(identity), CredentialGeneration::from_u128(1)),
        expected,
        concat!(
            "a report naming generation 1 against stored generation {} ",
            "should decide {:?}",
        ),
        stored,
        expected
    );
}

#[test]
fn a_rejection_without_a_stored_credential_is_superseded() {
    assert_eq!(
        decide_rejection(None, CredentialGeneration::from_u128(1)),
        RejectionDecision::Superseded,
        "a report with no stored credential has nothing to retire"
    );
}

#[test]
fn an_accepted_validation_cannot_release_a_zero_access_lifetime() {
    let state = ready(metadata(Some(0), Some(600), true), Witness::Witnessed);
    let evidence = observation(120, ValidationEvidence::Accepted, Prompting::NonInteractive);

    assert_eq!(
        decide_lifecycle(&state, &evidence),
        LifecycleDecision::Refresh,
        "an accepted validation must still refresh a rejected access token"
    );
}
