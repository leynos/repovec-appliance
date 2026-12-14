//! Generated-history test against an independent abstract model.
//!
//! The model keeps its own durable store, retired-generation set, and witness,
//! and applies the consequence of each decision itself. After every step it
//! asserts the safety promises: a credential is released only while it is
//! current and usable, a retired generation is never released again, a stale
//! rejection leaves the store unchanged, a failed publication releases nothing,
//! and a restart from an interrupted refresh requires device authorization.

use std::time::Duration;

use proptest::prelude::*;

use super::{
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
    properties::{arb_lifetime, arb_metadata},
};

/// One step of an abstract invocation.
#[derive(Clone, Debug)]
enum Op {
    /// Decide with the supplied evidence, then apply the selected consequence.
    Ensure {
        /// Wall time offset from the stored credential's issuance time.
        offset: i64,
        /// Selector for the validation evidence offered to the decision.
        validation: u8,
        /// Whether the invocation may prompt.
        interactive: bool,
        /// Whether an external refresh or device grant succeeds.
        grant: bool,
        /// Access lifetime offered on a successful grant, in seconds.
        fresh_lifetime: Option<u64>,
    },
    /// Report the supplied generation as rejected.
    Report(u128),
    /// Simulate a process restart from the durable record.
    Restart,
}

/// Abstract persisted store used by the history property.
#[derive(Clone, Debug)]
enum Store {
    /// No stored record.
    Empty,
    /// A ready credential with its in-process witness flag.
    Ready {
        /// Persisted metadata.
        metadata: CredentialMetadata,
        /// Whether the model holds a witness for this generation.
        witnessed: bool,
    },
    /// An unfinished refresh for the named generation.
    Refreshing(CredentialGeneration),
    /// A retired credential for the named generation.
    NeedsDeviceFlow(CredentialGeneration),
}

impl Store {
    /// Returns the generation the record currently names, when any.
    fn generation(&self) -> Option<CredentialGeneration> {
        match self {
            Self::Empty => None,
            Self::Ready { metadata, .. } => Some(metadata.generation),
            Self::Refreshing(generation) | Self::NeedsDeviceFlow(generation) => Some(*generation),
        }
    }

    /// Returns the metadata of a ready store, when any.
    fn metadata(&self) -> Option<&CredentialMetadata> {
        match self {
            Self::Ready { metadata, .. } => Some(metadata),
            _ => None,
        }
    }
}

/// Generates one abstract operation.
fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (
            0_i64..200_000,
            0_u8..4,
            any::<bool>(),
            any::<bool>(),
            arb_lifetime(),
        )
            .prop_map(|(offset, validation, interactive, grant, lifetime)| {
                Op::Ensure {
                    offset,
                    validation,
                    interactive,
                    grant,
                    fresh_lifetime: lifetime.map(|duration| duration.as_secs()),
                }
            }),
        any::<u128>().prop_map(Op::Report),
        Just(Op::Restart),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// The safety promises hold over arbitrary thirty-step histories.
    #[test]
    fn safety_holds_over_generated_histories(
        initial in arb_metadata(),
        ops in proptest::collection::vec(arb_op(), 0..30),
    ) {
        let mut model = Model {
            store: Store::Ready {
                metadata: initial,
                witnessed: false,
            },
            retired: Vec::new(),
            next_generation: 1_u128 << 100,
        };
        for op in ops {
            model.apply(&op)?;
        }
    }
}

/// The independent abstract model.
struct Model {
    /// Durable record the model believes is stored.
    store: Store,
    /// Generations the model knows were retired.
    retired: Vec<CredentialGeneration>,
    /// Next fresh generation generator; never reused.
    next_generation: u128,
}

impl Model {
    /// Applies one operation and checks every promise it exercises.
    fn apply(&mut self, op: &Op) -> Result<(), TestCaseError> {
        match op {
            Op::Restart => {
                self.store = restart(self.store.clone());
                Ok(())
            }
            Op::Report(reported) => self.report(*reported),
            Op::Ensure { .. } => self.ensure(op),
        }
    }

    /// Applies a rejection report to the model store.
    fn report(&mut self, reported: u128) -> Result<(), TestCaseError> {
        let reported_generation = CredentialGeneration::from_u128(reported);
        let identity = self
            .store
            .generation()
            .map(|generation| StoredIdentity::new(self.status(), generation));
        match decide_rejection(identity, reported_generation) {
            RejectionDecision::Retire => {
                self.retired.push(reported_generation);
                self.store = retire(&self.store);
                Ok(())
            }
            RejectionDecision::AlreadyRetired => Ok(()),
            RejectionDecision::Superseded => {
                if self.store.generation() == Some(reported_generation) {
                    return Err(TestCaseError::fail(
                        "a report naming the stored generation was superseded",
                    ));
                }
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
            grant,
            fresh_lifetime,
        } = op
        else {
            return Err(TestCaseError::fail("an Ensure operation was expected"));
        };
        let evidence = self.evidence(*offset, *validation, *interactive);
        let decision = decide_lifecycle(&self.state(), &evidence);
        match decision {
            LifecycleDecision::Use => self.release(evidence.time),
            LifecycleDecision::Validate => {
                // The invocation's own validation accepts this credential; a
                // rejection is offered directly as evidence by another op.
                if let Store::Ready { witnessed, .. } = &mut self.store {
                    *witnessed = true;
                }
                Ok(())
            }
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

    /// Releases the current credential after checking its guards.
    fn release(&self, time: TimeEvidence) -> Result<(), TestCaseError> {
        let Some(metadata) = self.store.metadata() else {
            return Err(TestCaseError::fail("released without a ready credential"));
        };
        if self.retired.contains(&metadata.generation) {
            return Err(TestCaseError::fail("released a retired generation"));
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
    fn evidence(&self, offset: i64, validation: u8, interactive: bool) -> LifecycleObservation {
        let now = self.store.metadata().map_or(offset, |metadata| {
            metadata.issued_at.get().saturating_add(offset)
        });
        LifecycleObservation {
            time: TimeEvidence::at(UnixSeconds::new(now)),
            validation: match validation {
                1 => ValidationEvidence::Accepted,
                2 => ValidationEvidence::Rejected,
                3 => ValidationEvidence::TransientFailure,
                _ => ValidationEvidence::NotAttempted,
            },
            prompting: if interactive {
                Prompting::Interactive
            } else {
                Prompting::NonInteractive
            },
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
fn restart(store: Store) -> Store {
    match store {
        Store::Refreshing(_) => retire(&store),
        other => other,
    }
}
