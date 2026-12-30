//! Property tests for the lifecycle decision functions.
//!
//! These properties exercise the decision surface over boundary-biased states:
//! release, validation, recovery, publication, and rejection reporting. The
//! multi-step history property lives in [`super::trace_model`].

use std::time::Duration;

use proptest::prelude::*;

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

/// Boundary-biased lifetimes, in seconds.
pub(super) fn arb_lifetime() -> impl Strategy<Value = Option<Duration>> {
    prop_oneof![
        Just(None),
        Just(Some(Duration::ZERO)),
        Just(Some(Duration::from_secs(1))),
        Just(Some(Duration::from_secs(60))),
        (0_u64..3_600).prop_map(|seconds| Some(Duration::from_secs(seconds))),
    ]
}

/// Metadata with a bounded issuance time and biased lifetimes.
pub(super) fn arb_metadata() -> impl Strategy<Value = CredentialMetadata> {
    (
        arb_lifetime(),
        arb_lifetime(),
        any::<bool>(),
        0_i64..1_000_000,
        any::<u128>(),
    )
        .prop_map(|(access, refresh, has_refresh, issued_at, generation)| {
            CredentialMetadata::new(
                CredentialGeneration::from_u128(generation),
                UnixSeconds::new(issued_at),
                CredentialLifetime { access, refresh },
                has_refresh,
            )
        })
}

/// Validation evidence varied across all four outcomes.
pub(super) fn arb_validation() -> impl Strategy<Value = ValidationEvidence> {
    prop_oneof![
        Just(ValidationEvidence::NotAttempted),
        Just(ValidationEvidence::Accepted),
        Just(ValidationEvidence::Rejected),
        Just(ValidationEvidence::TransientFailure),
    ]
}

/// Prompting permission varied across both modes.
pub(super) fn arb_prompting() -> impl Strategy<Value = Prompting> {
    prop_oneof![
        Just(Prompting::Interactive),
        Just(Prompting::NonInteractive)
    ]
}

/// An observation biased around the metadata's access deadline.
fn arb_observation(
    metadata: CredentialMetadata,
) -> impl Strategy<Value = (CredentialMetadata, LifecycleObservation)> {
    let issued_at = metadata.issued_at.get();
    let access_deadline = metadata
        .lifetime
        .access
        .and_then(|lifetime| i64::try_from(lifetime.as_secs()).ok())
        .and_then(|seconds| issued_at.checked_add(seconds))
        .unwrap_or(issued_at);
    let low = issued_at.saturating_sub(5);
    let high = access_deadline
        .saturating_add(5)
        .max(issued_at.saturating_add(5));
    let window = u64::try_from(high.saturating_sub(low)).unwrap_or(u64::MAX);
    (
        0_u64..=window.max(1),
        arb_validation(),
        arb_prompting(),
        any::<bool>(),
        any::<bool>(),
        arb_lifetime(),
    )
        .prop_map(
            move |(
                offset,
                validation,
                prompting,
                client_configured,
                has_elapsed,
                elapsed_lifetime,
            )| {
                let now = low.saturating_add(i64::try_from(offset).unwrap_or(i64::MAX));
                let time = TimeEvidence {
                    now: UnixSeconds::new(now),
                    elapsed_since_issue: has_elapsed
                        .then(|| elapsed_lifetime.unwrap_or(Duration::ZERO)),
                };
                let observation = LifecycleObservation {
                    time,
                    validation,
                    prompting,
                    client_configured,
                };
                (metadata.clone(), observation)
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    /// A release is emitted only for a current, usable credential.
    #[test]
    fn release_is_sound(
        observed in arb_metadata().prop_flat_map(arb_observation),
        witnessed in any::<bool>(),
    ) {
        let (metadata, evidence) = observed;
        let state = LifecycleState::Ready {
            metadata: metadata.clone(),
            witness: if witnessed { Witness::Witnessed } else { Witness::Unwitnessed },
        };
        if decide_lifecycle(&state, &evidence) == LifecycleDecision::Use {
            prop_assert_eq!(
                metadata.check_clock(evidence.time),
                Ok(()),
                "a released credential must have consistent clock evidence",
            );
            prop_assert_eq!(
                metadata.access_usable(evidence.time),
                Ok(true),
                "a released credential must be usable at its observation",
            );
            prop_assert!(
                !matches!(evidence.validation, ValidationEvidence::Rejected),
                "a rejected credential must never be released",
            );
        }
    }

    /// A validation request is sent only for an unexpired unwitnessed credential.
    #[test]
    fn validation_is_sound(metadata in arb_metadata()) {
        let state = LifecycleState::Ready {
            metadata: metadata.clone(),
            witness: Witness::Unwitnessed,
        };
        let evidence = LifecycleObservation {
            time: TimeEvidence::at(metadata.issued_at),
            validation: ValidationEvidence::NotAttempted,
            prompting: Prompting::Interactive,
            client_configured: true,
        };
        let decision = decide_lifecycle(&state, &evidence);
        if metadata.access_usable(evidence.time) == Ok(true) {
            prop_assert_eq!(
                decision,
                LifecycleDecision::Validate,
                "an unexpired unwitnessed credential must be validated",
            );
        } else {
            prop_assert_ne!(
                decision,
                LifecycleDecision::Validate,
                "a known-expired credential must never be validated",
            );
        }
    }

    /// Recovery selects refresh only when both of its guards hold.
    #[test]
    fn recovery_respects_available_capability(
        metadata in arb_metadata(),
        offset in 0_i64..100_000,
        validation in arb_validation(),
        prompting in arb_prompting(),
        client_configured in any::<bool>(),
    ) {
        let state = LifecycleState::Ready {
            metadata: metadata.clone(),
            witness: Witness::Unwitnessed,
        };
        let evidence = LifecycleObservation {
            time: TimeEvidence::at(UnixSeconds::new(
                metadata.issued_at.get().saturating_add(offset),
            )),
            validation,
            prompting,
            client_configured,
        };
        let decision = decide_lifecycle(&state, &evidence);
        if decision == LifecycleDecision::Refresh {
            prop_assert_eq!(
                metadata.refresh_usable(evidence.time),
                Ok(true),
                "refresh requires a usable refresh credential",
            );
            if matches!(validation, ValidationEvidence::Rejected) {
                prop_assert!(
                    client_configured,
                    "refresh after rejection requires a configured client",
                );
            } else {
                prop_assert_eq!(
                    metadata.access_usable(evidence.time),
                    Ok(false),
                    "refresh without a rejection requires an unusable access token",
                );
            }
        }
        if matches!(decision, LifecycleDecision::BeginDeviceFlow) {
            prop_assert_eq!(
                metadata.refresh_usable(evidence.time),
                Ok(false),
                "device authorization follows only an unusable refresh credential",
            );
            prop_assert!(
                client_configured,
                "device authorization requires a configured client",
            );
        }
        if decision == LifecycleDecision::ConfigurationRequired {
            prop_assert!(
                !client_configured,
                "configuration-required reports an absent client identifier",
            );
            prop_assert_ne!(
                validation,
                ValidationEvidence::Rejected,
                "a rejection with an absent client invalidates instead of requiring configuration",
            );
            prop_assert!(
                metadata.refresh_usable(evidence.time) == Ok(true)
                    || prompting == Prompting::Interactive,
                "configuration is required only when recovery would need a client",
            );
        }
        if decision == LifecycleDecision::InvalidateRejected {
            prop_assert_eq!(
                validation,
                ValidationEvidence::Rejected,
                "generation invalidation follows only an authoritative rejection",
            );
            prop_assert!(
                !client_configured,
                "generation invalidation requires the client identifier to be absent",
            );
            prop_assert!(
                metadata.refresh_usable(evidence.time) == Ok(true)
                    || prompting == Prompting::Interactive,
                "invalidation rotates only a pair whose recovery would need a client",
            );
        }
    }

    /// A published replacement satisfies both advertised deadlines.
    #[test]
    fn publication_never_releases_an_expired_replacement(
        metadata in arb_metadata(),
        offset in 0_i64..100_000,
    ) {
        let time = TimeEvidence::at(UnixSeconds::new(
            metadata.issued_at.get().saturating_add(offset),
        ));
        let published = decide_publication(&metadata, time);
        if published.is_ok() {
            prop_assert_eq!(
                metadata.any_lifetime_reached(time),
                Ok(false),
                "publication requires both advertised lifetimes to be unreached",
            );
        }
        if published == Err(LifecycleError::UnusableReplacement) {
            prop_assert_eq!(
                metadata.any_lifetime_reached(time),
                Ok(true),
                "an unusable replacement must have reached a deadline",
            );
        }
    }

    /// Checked deadline arithmetic refines mathematical addition or errors.
    ///
    /// A returned instant equals the mathematical sum, and a representable sum
    /// whose duration fits the signed range is always returned. This property
    /// exercises `UnixSeconds::checked_add` itself over generated bases and
    /// durations, complementing the `checked_deadline` model in
    /// `verus/github_token_lifecycle_proof.rs`.
    #[test]
    fn checked_addition_refines_mathematical_addition(
        base in any::<i64>(),
        seconds in any::<u64>(),
    ) {
        let checked = UnixSeconds::new(base).checked_add(Duration::from_secs(seconds));
        let expected = i128::from(base) + i128::from(seconds);
        if let Some(result) = checked {
            prop_assert_eq!(
                i128::from(result.get()),
                expected,
                "a checked instant must equal the mathematical sum",
            );
        }
        if expected <= i128::from(i64::MAX)
            && seconds <= u64::try_from(i64::MAX).expect("i64::MAX fits in u64")
        {
            prop_assert_eq!(
                checked.map(|result| i128::from(result.get())),
                Some(expected),
                "a representable sum must be returned",
            );
        }
    }

    /// A rejection report never retires a generation other than the named one.
    #[test]
    fn rejection_reports_never_retire_another_generation(
        status in prop_oneof![
            Just(CredentialStatus::Ready),
            Just(CredentialStatus::Refreshing),
            Just(CredentialStatus::NeedsDeviceFlow),
        ],
        stored in any::<u128>(),
        reported in any::<u128>(),
    ) {
        let identity = StoredIdentity::new(status, CredentialGeneration::from_u128(stored));
        let decision = decide_rejection(Some(identity), CredentialGeneration::from_u128(reported));
        if stored != reported {
            prop_assert_eq!(
                decision,
                RejectionDecision::Superseded,
                "a report naming another generation must be superseded",
            );
        } else if status == CredentialStatus::Ready {
            prop_assert_eq!(
                decision,
                RejectionDecision::Retire,
                "a report naming the ready generation must retire it",
            );
        } else {
            prop_assert_eq!(
                decision,
                RejectionDecision::AlreadyRetired,
                "a report naming an already-retired generation is a no-op",
            );
        }
    }
}
