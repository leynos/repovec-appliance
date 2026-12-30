//! Sampled consistency check between the Rust kernel and a transcription of
//! the Verus decision relation.
//!
//! The Rust model below is a separate transcription of `spec_decision` and the
//! relational branches in `verus/github_token_lifecycle_model.rs`, written
//! without calling the production policy helpers. It checks the Rust
//! `decide_lifecycle` result over well-formed generated metadata, states, and
//! observations. This is sampled consistency evidence, not a formal equivalence
//! between the two implementations; the Verus relation and its theorems remain
//! the unbounded contract, and a change to that relation must be mirrored here
//! deliberately. The checked-addition test records the `i64` conversion and
//! bounds case that `verus/github_token_lifecycle_proof.rs` models; the broader
//! `properties.rs` property checks `UnixSeconds::checked_add` itself over
//! generated bases and durations.

use std::time::Duration;

use proptest::prelude::*;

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
    properties::{arb_metadata, arb_validation},
};

/// Abstract status matching the Verus `Status` type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ModelStatus {
    Empty,
    Ready,
    Refreshing,
    NeedsDeviceFlow,
}

/// Abstract decision matching the Verus `Decision` type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ModelDecision {
    Use,
    Validate,
    Refresh,
    BeginDeviceFlow,
    ReauthenticationRequired,
    InvalidateRejected,
    ConfigurationRequired,
    Retryable,
    FailClosed,
}

/// Abstract credential view matching the Verus `CredentialView`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ModelView {
    status: ModelStatus,
    access_deadline: Option<i64>,
    refresh_deadline: Option<i64>,
    has_refresh: bool,
}

/// Abstract observation matching the Verus `Obs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ModelObservation {
    now: i64,
    clock_consistent: bool,
    validation: ValidationEvidence,
    prompting: Prompting,
    client_configured: bool,
    witnessed: bool,
}

/// Returns whether a deadline has been reached; equality counts as reached.
fn deadline_reached(deadline: Option<i64>, now: i64) -> bool {
    deadline.is_some_and(|value| now >= value)
}

/// Returns the independent device-authorization choice.
fn device_flow_choice(prompting: Prompting, client_configured: bool) -> ModelDecision {
    match (prompting, client_configured) {
        (Prompting::Interactive, true) => ModelDecision::BeginDeviceFlow,
        (Prompting::Interactive, false) => ModelDecision::ConfigurationRequired,
        (Prompting::NonInteractive, _) => ModelDecision::ReauthenticationRequired,
    }
}

/// Returns the independent decision relation for one view and observation.
fn model_decision(view: ModelView, obs: ModelObservation) -> ModelDecision {
    if view.status != ModelStatus::Ready {
        return device_flow_choice(obs.prompting, obs.client_configured);
    }
    if !obs.clock_consistent {
        return ModelDecision::FailClosed;
    }
    let refresh_usable = view.has_refresh && !deadline_reached(view.refresh_deadline, obs.now);
    let access_expired = deadline_reached(view.access_deadline, obs.now);
    let releasable = match obs.validation {
        ValidationEvidence::Accepted => true,
        _ => obs.witnessed,
    };
    match obs.validation {
        ValidationEvidence::TransientFailure => ModelDecision::Retryable,
        ValidationEvidence::Rejected => rejected_recovery(obs, refresh_usable),
        ValidationEvidence::Accepted | ValidationEvidence::NotAttempted => {
            if access_expired {
                expired_recovery(obs, refresh_usable)
            } else if releasable {
                ModelDecision::Use
            } else {
                ModelDecision::Validate
            }
        }
    }
}

/// Returns whether an interactive client without configuration invalidates.
fn invalidates_without_refresh(obs: ModelObservation) -> bool {
    obs.prompting == Prompting::Interactive && !obs.client_configured
}

/// Returns whether a rejected credential is invalidated instead of prompting.
fn should_invalidate_rejected(obs: ModelObservation, refresh_usable: bool) -> bool {
    refresh_usable || invalidates_without_refresh(obs)
}

/// Selects the recovery-family outcome for a rejected credential.
fn rejected_recovery(obs: ModelObservation, refresh_usable: bool) -> ModelDecision {
    if refresh_usable && obs.client_configured {
        return ModelDecision::Refresh;
    }
    if should_invalidate_rejected(obs, refresh_usable) {
        return ModelDecision::InvalidateRejected;
    }
    device_flow_choice(obs.prompting, obs.client_configured)
}

/// Selects recovery for an expired access credential.
fn expired_recovery(obs: ModelObservation, refresh_usable: bool) -> ModelDecision {
    if !refresh_usable {
        return device_flow_choice(obs.prompting, obs.client_configured);
    }
    if obs.client_configured {
        ModelDecision::Refresh
    } else {
        ModelDecision::ConfigurationRequired
    }
}

/// Converts a production decision into the independent decision vocabulary.
fn observed_decision(decision: LifecycleDecision) -> ModelDecision {
    match decision {
        LifecycleDecision::Use => ModelDecision::Use,
        LifecycleDecision::Validate => ModelDecision::Validate,
        LifecycleDecision::Refresh => ModelDecision::Refresh,
        LifecycleDecision::BeginDeviceFlow => ModelDecision::BeginDeviceFlow,
        LifecycleDecision::ReauthenticationRequired => ModelDecision::ReauthenticationRequired,
        LifecycleDecision::InvalidateRejected => ModelDecision::InvalidateRejected,
        LifecycleDecision::ConfigurationRequired => ModelDecision::ConfigurationRequired,
        LifecycleDecision::Retryable => ModelDecision::Retryable,
        LifecycleDecision::FailClosed(_) => ModelDecision::FailClosed,
    }
}

/// Computes a deadline as the Verus checked arithmetic model does.
fn model_deadline(metadata: &CredentialMetadata, lifetime: Option<Duration>) -> Option<i64> {
    let seconds = lifetime.and_then(|value| i64::try_from(value.as_secs()).ok())?;
    metadata.issued_at.get().checked_add(seconds)
}

/// Builds the model view for a generated state.
fn model_view(state: &LifecycleState) -> ModelView {
    match state {
        LifecycleState::Empty => ModelView {
            status: ModelStatus::Empty,
            access_deadline: None,
            refresh_deadline: None,
            has_refresh: false,
        },
        LifecycleState::Refreshing => ModelView {
            status: ModelStatus::Refreshing,
            access_deadline: None,
            refresh_deadline: None,
            has_refresh: false,
        },
        LifecycleState::NeedsDeviceFlow => ModelView {
            status: ModelStatus::NeedsDeviceFlow,
            access_deadline: None,
            refresh_deadline: None,
            has_refresh: false,
        },
        LifecycleState::Ready { metadata, .. } => ModelView {
            status: ModelStatus::Ready,
            access_deadline: model_deadline(metadata, metadata.lifetime.access),
            refresh_deadline: model_deadline(metadata, metadata.lifetime.refresh),
            has_refresh: metadata.has_refresh,
        },
    }
}

/// Builds a model observation from production evidence.
fn model_observation(
    metadata: Option<&CredentialMetadata>,
    observation: &LifecycleObservation,
    witnessed: bool,
) -> ModelObservation {
    let clock_consistent = metadata.is_none_or(|stored| {
        observation.time.now >= stored.issued_at && observation.time.now >= stored.observed_at
    });
    ModelObservation {
        now: observation.time.now.get(),
        clock_consistent,
        validation: observation.validation,
        prompting: observation.prompting,
        client_configured: observation.client_configured,
        witnessed,
    }
}

/// Selects one of the four abstract states.
#[derive(Clone, Copy, Debug)]
enum StateTag {
    Empty,
    Ready,
    Refreshing,
    NeedsDeviceFlow,
}

/// Generates a state, its observation, and its witness flag.
fn arb_state_and_observation() -> impl Strategy<Value = (LifecycleState, LifecycleObservation, bool)>
{
    (
        arb_metadata(),
        prop_oneof![
            Just(StateTag::Empty),
            Just(StateTag::Ready),
            Just(StateTag::Refreshing),
            Just(StateTag::NeedsDeviceFlow),
        ],
        arb_validation(),
        any::<bool>(),
        any::<bool>(),
        -100_i64..200_000,
        any::<bool>(),
    )
        .prop_map(
            |(metadata, tag, validation, interactive, client_configured, offset, witnessed)| {
                let state = match tag {
                    StateTag::Empty => LifecycleState::Empty,
                    StateTag::Refreshing => LifecycleState::Refreshing,
                    StateTag::NeedsDeviceFlow => LifecycleState::NeedsDeviceFlow,
                    StateTag::Ready => LifecycleState::Ready {
                        metadata: metadata.clone(),
                        witness: if witnessed {
                            Witness::Witnessed
                        } else {
                            Witness::Unwitnessed
                        },
                    },
                };
                let now = metadata.issued_at.get().saturating_add(offset);
                let observation = LifecycleObservation {
                    time: TimeEvidence::at(UnixSeconds::new(now)),
                    validation,
                    prompting: if interactive {
                        Prompting::Interactive
                    } else {
                        Prompting::NonInteractive
                    },
                    client_configured,
                };
                (state, observation, witnessed)
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    /// The Rust kernel agrees with the transcribed Verus decision relation over
    /// sampled generated inputs.
    #[test]
    fn rust_kernel_matches_the_independent_decision_relation(
        (state, observation, witnessed) in arb_state_and_observation(),
    ) {
        let metadata = match &state {
            LifecycleState::Ready { metadata, .. } => Some(metadata),
            _ => None,
        };
        let actual = observed_decision(decide_lifecycle(&state, &observation));
        let expected = model_decision(
            model_view(&state),
            model_observation(metadata, &observation, witnessed),
        );
        prop_assert_eq!(
            actual,
            expected,
            "kernel decision for {:?} with {:?} must match the transcribed Verus relation",
            state,
            observation,
        );
    }
}

#[test]
fn checked_addition_rejects_an_oversized_duration_conversion() {
    let duration = Duration::from_secs(u64::try_from(i64::MAX).expect("i64::MAX fits in u64") + 1);

    assert_eq!(
        UnixSeconds::new(-1).checked_add(duration),
        None,
        "a duration exceeding i64::MAX seconds must fail conversion even for a negative base"
    );
}

#[test]
fn model_deadline_matches_checked_seconds_arithmetic() {
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        UnixSeconds::new(-1),
        CredentialLifetime {
            access: Some(Duration::from_secs(5)),
            refresh: None,
        },
        false,
    );

    assert_eq!(
        model_deadline(&metadata, metadata.lifetime.access),
        Some(4),
        "the model must reproduce checked seconds addition"
    );
}
