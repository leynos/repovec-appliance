//! Abstract model implementation for the lifecycle trace property.

use std::time::Duration;

use proptest::prelude::*;

use super::{
    super::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        LifecycleDecision,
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
    },
    Op,
    ReportTarget,
    Store,
};

/// Inputs that describe the observation offered to the lifecycle kernel.
#[derive(Clone, Copy)]
struct ObservationSpec {
    /// Wall time offset from the stored credential's issuance time.
    offset: i64,
    /// Selector for the validation evidence offered to the decision.
    validation: u8,
    /// Whether the invocation may prompt.
    interactive: bool,
    /// Whether an OAuth client identifier is configured.
    client_configured: bool,
}

/// The independent abstract model.
pub(super) struct Model {
    /// Durable record the model believes is stored.
    store: Store,
    /// Generations the model knows were retired.
    retired: Vec<CredentialGeneration>,
    /// Next fresh generation generator; never reused.
    next_generation: u128,
}

impl Model {
    /// Builds a model whose initial durable record is the supplied metadata.
    pub(super) fn new(metadata: CredentialMetadata) -> Self {
        Self {
            store: Store::Ready {
                metadata,
                witnessed: false,
            },
            retired: Vec::new(),
            next_generation: 1_u128 << 100,
        }
    }

    /// Applies one operation and checks every promise it exercises.
    pub(super) fn apply(&mut self, op: &Op) -> Result<(), TestCaseError> {
        match op {
            Op::Restart => {
                self.store = restart(self.store.clone());
                Ok(())
            }
            Op::Report(reported) => self.report(reported),
            Op::Ensure { .. } => self.ensure(op),
        }
    }

    /// Applies a rejection report to the model store.
    fn report(&mut self, target: &ReportTarget) -> Result<(), TestCaseError> {
        let current = self.store.generation();
        let reported_generation = match target {
            ReportTarget::Stored => current.unwrap_or_else(|| CredentialGeneration::from_u128(0)),
            ReportTarget::Previous => {
                let previous =
                    current.map_or(0, |generation| generation.to_u128().saturating_sub(1));
                CredentialGeneration::from_u128(previous)
            }
            ReportTarget::Other(value) => CredentialGeneration::from_u128(*value),
        };
        let identity = current.map(|generation| StoredIdentity::new(self.status(), generation));
        let expected = match identity {
            None => RejectionDecision::Superseded,
            Some(stored) if stored.generation() != reported_generation => {
                RejectionDecision::Superseded
            }
            Some(stored) if stored.is_ready() => RejectionDecision::Retire,
            Some(_) => RejectionDecision::AlreadyRetired,
        };
        let decision = decide_rejection(identity, reported_generation);
        prop_assert_eq!(
            decision,
            expected,
            "rejection of {:?} against {:?} must follow the stored identity",
            reported_generation,
            current,
        );
        let before_store = self.store.clone();
        let before_retired = self.retired.clone();
        match decision {
            RejectionDecision::Retire => {
                prop_assert!(
                    current == Some(reported_generation),
                    "only the stored generation may be retired"
                );
                self.retired.push(reported_generation);
                self.store = retire(&self.store);
                Ok(())
            }
            RejectionDecision::AlreadyRetired => {
                prop_assert_eq!(
                    self.store.clone(),
                    before_store,
                    "an already-retired report must leave the store unchanged",
                );
                prop_assert_eq!(
                    self.retired.clone(),
                    before_retired,
                    "an already-retired report must not add a retirement",
                );
                Ok(())
            }
            RejectionDecision::Superseded => {
                prop_assert_eq!(
                    self.store.clone(),
                    before_store,
                    "a stale rejection must leave the store unchanged",
                );
                prop_assert_eq!(
                    self.retired.clone(),
                    before_retired,
                    "a stale rejection must not retire anything",
                );
                Ok(())
            }
        }
    }

    /// Applies one invocation step to the model store.
    fn ensure(&mut self, op: &Op) -> Result<(), TestCaseError> {
        let Op::Ensure {
            offset,
            validation,
            interactive,
            client_configured,
            grant,
            fresh_lifetime,
        } = op
        else {
            return Err(TestCaseError::fail("an Ensure operation was expected"));
        };
        let evidence = self.evidence(ObservationSpec {
            offset: *offset,
            validation: *validation,
            interactive: *interactive,
            client_configured: *client_configured,
        });
        let decision = decide_lifecycle(&self.state(), &evidence);
        match decision {
            LifecycleDecision::Use => self.release(evidence.time, evidence.validation),
            LifecycleDecision::Validate => {
                // The invocation's own validation accepts this credential; a
                // rejection is offered directly as evidence by another op.
                if let Store::Ready { witnessed, .. } = &mut self.store {
                    *witnessed = true;
                }
                Ok(())
            }
            LifecycleDecision::InvalidateRejected => self.invalidate_rejected(),
            LifecycleDecision::Refresh => {
                self.intend_refresh();
                self.grant(evidence.time, *grant, *fresh_lifetime)
            }
            LifecycleDecision::BeginDeviceFlow => {
                self.store = retire(&self.store);
                self.grant(evidence.time, *grant, *fresh_lifetime)
            }
            LifecycleDecision::ReauthenticationRequired => {
                self.store = retire(&self.store);
                Ok(())
            }
            LifecycleDecision::Retryable | LifecycleDecision::FailClosed(_) => Ok(()),
        }
    }

    /// Rotates a rejected credential to a fresh unreleasable generation.
    fn invalidate_rejected(&mut self) -> Result<(), TestCaseError> {
        let Some(metadata) = self.store.metadata().cloned() else {
            return Err(TestCaseError::fail(
                "invalidated a rejection without a ready credential",
            ));
        };
        if self.retired.contains(&metadata.generation) {
            return Err(TestCaseError::fail(
                "invalidated a generation that was already retired",
            ));
        }
        let generation = CredentialGeneration::from_u128(self.next_generation);
        self.next_generation = self.next_generation.saturating_add(1);
        let rotated = CredentialMetadata::new(
            generation,
            metadata.issued_at,
            CredentialLifetime {
                access: Some(Duration::ZERO),
                refresh: metadata.lifetime.refresh,
            },
            metadata.has_refresh,
        );
        self.store = Store::Ready {
            metadata: rotated,
            witnessed: false,
        };
        Ok(())
    }

    /// Releases the current credential after checking its guards.
    fn release(
        &self,
        time: TimeEvidence,
        validation: ValidationEvidence,
    ) -> Result<(), TestCaseError> {
        let Some(metadata) = self.store.metadata() else {
            return Err(TestCaseError::fail("released without a ready credential"));
        };
        if self.retired.contains(&metadata.generation) {
            return Err(TestCaseError::fail("released a retired generation"));
        }
        if matches!(
            validation,
            ValidationEvidence::Rejected | ValidationEvidence::TransientFailure
        ) {
            return Err(TestCaseError::fail(
                "released despite rejected or transient validation evidence",
            ));
        }
        let witnessed = matches!(
            self.store,
            Store::Ready {
                witnessed: true,
                ..
            }
        );
        if !(matches!(validation, ValidationEvidence::Accepted) || witnessed) {
            return Err(TestCaseError::fail(
                "released without an accepted validation or a witness",
            ));
        }
        prop_assert_eq!(
            metadata.access_usable(time),
            Ok(true),
            "a released credential must be usable",
        );
        prop_assert_eq!(
            metadata.check_clock(time),
            Ok(()),
            "a released credential must have consistent clock evidence",
        );
        Ok(())
    }

    /// Commits a durable refresh intent for the current generation.
    fn intend_refresh(&mut self) {
        if let Some(generation) = self.store.generation() {
            self.retired.push(generation);
            self.store = Store::Refreshing(generation);
        }
    }

    /// Applies an external grant or its failure, then the publication check.
    fn grant(
        &mut self,
        time: TimeEvidence,
        grant: bool,
        fresh_lifetime: Option<u64>,
    ) -> Result<(), TestCaseError> {
        if !grant {
            self.store = retire(&self.store);
            return Ok(());
        }
        let generation = CredentialGeneration::from_u128(self.next_generation);
        self.next_generation = self.next_generation.saturating_add(1);
        if self.retired.contains(&generation) {
            return Err(TestCaseError::fail("the model reused a retired generation"));
        }
        let metadata = CredentialMetadata::new(
            generation,
            time.now,
            CredentialLifetime {
                access: fresh_lifetime.map(Duration::from_secs),
                refresh: None,
            },
            false,
        );
        if let Ok(()) = decide_publication(&metadata, time) {
            self.store = Store::Ready {
                metadata,
                witnessed: true,
            };
            Ok(())
        } else {
            if matches!(self.store, Store::Ready { .. }) {
                return Err(TestCaseError::fail(
                    "a failed publication restored a ready state",
                ));
            }
            Ok(())
        }
    }

    /// Builds the observation the model offers to the kernel.
    fn evidence(&self, spec: ObservationSpec) -> LifecycleObservation {
        let now = self.store.metadata().map_or(spec.offset, |metadata| {
            metadata.issued_at.get().saturating_add(spec.offset)
        });
        LifecycleObservation {
            time: TimeEvidence::at(UnixSeconds::new(now)),
            validation: match spec.validation {
                1 => ValidationEvidence::Accepted,
                2 => ValidationEvidence::Rejected,
                3 => ValidationEvidence::TransientFailure,
                _ => ValidationEvidence::NotAttempted,
            },
            prompting: if spec.interactive {
                Prompting::Interactive
            } else {
                Prompting::NonInteractive
            },
            client_configured: spec.client_configured,
        }
    }

    /// Returns the persisted status of the model store.
    fn status(&self) -> CredentialStatus {
        match &self.store {
            Store::Ready { .. } => CredentialStatus::Ready,
            Store::Refreshing(_) => CredentialStatus::Refreshing,
            Store::NeedsDeviceFlow(_) | Store::Empty => CredentialStatus::NeedsDeviceFlow,
        }
    }

    /// Mirrors the abstract store as the kernel's decision state.
    fn state(&self) -> LifecycleState {
        match &self.store {
            Store::Empty => LifecycleState::Empty,
            Store::Ready {
                metadata,
                witnessed,
            } => LifecycleState::Ready {
                metadata: metadata.clone(),
                witness: if *witnessed {
                    Witness::Witnessed
                } else {
                    Witness::Unwitnessed
                },
            },
            Store::Refreshing(_) => LifecycleState::Refreshing,
            Store::NeedsDeviceFlow(_) => LifecycleState::NeedsDeviceFlow,
        }
    }
}

/// Maps a store to the retirement state for its current generation.
fn retire(store: &Store) -> Store {
    store
        .generation()
        .map_or(Store::Empty, Store::NeedsDeviceFlow)
}

/// Maps a restart onto the durable record's recovery relation.
///
/// The witness is process-scoped, so a restarted `Ready` record loses it; an
/// interrupted refresh still retires its generation.
fn restart(store: Store) -> Store {
    match store {
        Store::Refreshing(_) => retire(&store),
        Store::Ready { metadata, .. } => Store::Ready {
            metadata,
            witnessed: false,
        },
        other => other,
    }
}
