//! Core state and decision bridge for the abstract trace model.
//!
//! The model applies the Rust kernel's decision to its own state and then
//! delegates the durable and external effects to the effects module. It also
//! tracks issued and retired generations, the emitted output, and named
//! coverage points for every state and action exercised by tests.

use std::collections::BTreeSet;

use proptest::prelude::*;

use super::{
    super::{
        CredentialGeneration,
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
        decide_rejection,
    },
    Emitted,
    GrantPair,
    GrantPlan,
    Op,
    ReportTarget,
    Store,
    StoredRecord,
    checks::{restart, retire},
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
    pub(super) store: Store,
    /// Generations the model knows were retired.
    pub(super) retired: Vec<CredentialGeneration>,
    /// Generations the model has issued into a durable record.
    pub(super) used: Vec<CredentialGeneration>,
    /// Complete access/refresh grant provenance observed by the model.
    pub(super) granted: Vec<GrantPair>,
    /// Grants already consumed by a replacement publication commit.
    pub(super) consumed: Vec<usize>,
    /// Whether the model's process witness records the current generation.
    pub(super) witness_current: bool,
    /// Next fresh generation candidate; retired and used labels are skipped.
    pub(super) next_generation: u128,
    /// Output emitted by the most recent operation.
    pub(super) emitted: Emitted,
    /// Coverage labels reached so far.
    pub(super) coverage: BTreeSet<&'static str>,
}

impl Model {
    /// Builds a model whose initial durable record is the supplied metadata.
    pub(super) fn new(initial: Option<CredentialMetadata>) -> Self {
        let initial_pair = initial.as_ref().map(|metadata| GrantPair {
            access: metadata.generation.to_u128(),
            refresh: metadata.has_refresh.then(|| metadata.generation.to_u128()),
        });
        let granted = initial_pair.into_iter().collect();
        // The initial Ready record is the durable result of its grant, so
        // that initial grant is already consumed.
        let consumed = initial_pair.map_or_else(Vec::new, |_| vec![0_usize]);
        let (store, used) = initial.map_or_else(
            || (Store::Empty, Vec::new()),
            |metadata| {
                let generation = metadata.generation;
                let pair = GrantPair {
                    access: metadata.generation.to_u128(),
                    refresh: metadata.has_refresh.then(|| metadata.generation.to_u128()),
                };
                (
                    Store::Ready(StoredRecord { metadata, pair }),
                    vec![generation],
                )
            },
        );
        Self {
            store,
            retired: Vec::new(),
            used,
            granted,
            consumed,
            witness_current: false,
            next_generation: 1_u128 << 100,
            emitted: Emitted::None,
            coverage: BTreeSet::new(),
        }
    }

    /// Applies one operation and checks every promise it exercises.
    pub(super) fn apply(&mut self, op: &Op) -> Result<(), TestCaseError> {
        self.emitted = Emitted::None;
        self.mark_state();
        match op {
            Op::Restart => {
                self.restart();
                Ok(())
            }
            Op::Report(reported) => self.report(reported),
            Op::Ensure { .. } => self.ensure(op),
        }?;
        self.mark_state();
        self.check_invariants()?;
        self.check_emitted()
    }

    /// Returns the generation named by a rejection report target.
    fn reported_generation(&self, target: &ReportTarget) -> CredentialGeneration {
        let current = self.store.generation();
        match target {
            ReportTarget::Stored => current.unwrap_or_else(|| CredentialGeneration::from_u128(0)),
            ReportTarget::Previous => {
                let previous =
                    current.map_or(0, |generation| generation.to_u128().saturating_sub(1));
                CredentialGeneration::from_u128(previous)
            }
            ReportTarget::Other(value) => CredentialGeneration::from_u128(*value),
        }
    }

    /// Returns the expected decision for a reported generation against stored identity.
    fn expected_rejection(
        identity: Option<StoredIdentity>,
        reported_generation: CredentialGeneration,
    ) -> RejectionDecision {
        match identity {
            None => RejectionDecision::Superseded,
            Some(stored) if stored.generation() != reported_generation => {
                RejectionDecision::Superseded
            }
            Some(stored) if stored.is_ready() => RejectionDecision::Retire,
            Some(_) => RejectionDecision::AlreadyRetired,
        }
    }

    /// Applies a rejection report to the model store.
    fn report(&mut self, target: &ReportTarget) -> Result<(), TestCaseError> {
        let current = self.store.generation();
        let reported_generation = self.reported_generation(target);
        let identity = current.map(|generation| StoredIdentity::new(self.status(), generation));
        let expected = Self::expected_rejection(identity, reported_generation);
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
                self.refresh_witness();
                self.mark("report:retire");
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
                self.mark("report:already-retired");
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
                self.mark("report:superseded");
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
            grant_refresh,
            fresh_lifetime,
            persistence,
            failure_stage,
            storage_advance,
            validation_accepted,
            post_commit_refused,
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
        self.mark_decision(decision);
        let plan = GrantPlan {
            time: evidence.time,
            grant: *grant,
            grant_refresh: *grant_refresh,
            fresh_lifetime: *fresh_lifetime,
            persistence: *persistence,
            failure_stage: *failure_stage,
            storage_advance: *storage_advance,
            post_commit_refused: *post_commit_refused,
        };
        match decision {
            LifecycleDecision::Use => {
                let generation = self.release(evidence.time, evidence.validation)?;
                self.emitted = Emitted::Use(generation);
                Ok(())
            }
            LifecycleDecision::Validate => {
                self.record_validation_outcome(*validation_accepted);
                Ok(())
            }
            LifecycleDecision::InvalidateRejected => self.invalidate_rejected(*persistence),
            LifecycleDecision::Refresh => self.refresh(plan),
            LifecycleDecision::BeginDeviceFlow => self.begin_device_flow(plan),
            LifecycleDecision::ReauthenticationRequired => self.retire_for_reauth(*persistence),
            LifecycleDecision::ConfigurationRequired
            | LifecycleDecision::Retryable
            | LifecycleDecision::FailClosed(_) => Ok(()),
        }
    }

    /// Records a validation request's witness only when the result is accepted.
    ///
    /// A rejection or transient result leaves the process unwitnessed; a
    /// non-ready store cannot carry a witness.
    fn record_validation_outcome(&mut self, accepted: bool) {
        if !accepted {
            self.mark("witness:not-recorded");
            return;
        }
        self.witness_current = matches!(self.store, Store::Ready(_));
        if self.witness_current {
            self.mark("witness:recorded");
        }
    }

    /// Applies one process restart to the model state.
    fn restart(&mut self) {
        if let Store::Refreshing(record) = &self.store {
            if !self.retired.contains(&record.metadata.generation) {
                self.retired.push(record.metadata.generation);
            }
            self.mark("restart:refreshing");
        }
        self.store = restart(self.store.clone());
        if self.witness_current {
            self.mark("witness:cleared");
        }
        self.witness_current = false;
        self.mark("restart");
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
            Store::Ready(_) => CredentialStatus::Ready,
            Store::Refreshing(_) => CredentialStatus::Refreshing,
            Store::NeedsDeviceFlow(_) | Store::Empty => CredentialStatus::NeedsDeviceFlow,
        }
    }

    /// Mirrors the abstract store as the kernel's decision state.
    fn state(&self) -> LifecycleState {
        match &self.store {
            Store::Empty => LifecycleState::Empty,
            Store::Ready(record) => LifecycleState::Ready {
                metadata: record.metadata.clone(),
                witness: if self.witness_current {
                    Witness::Witnessed
                } else {
                    Witness::Unwitnessed
                },
            },
            Store::Refreshing(_) => LifecycleState::Refreshing,
            Store::NeedsDeviceFlow(_) => LifecycleState::NeedsDeviceFlow,
        }
    }

    /// Records a named coverage point.
    pub(super) fn mark(&mut self, label: &'static str) { self.coverage.insert(label); }

    /// Records the current durable state as a coverage point.
    fn mark_state(&mut self) {
        let label = match self.store {
            Store::Empty => "state:empty",
            Store::Ready(_) => "state:ready",
            Store::Refreshing(_) => "state:refreshing",
            Store::NeedsDeviceFlow(_) => "state:needs-device-flow",
        };
        self.mark(label);
    }

    /// Records the decision chosen by the kernel.
    fn mark_decision(&mut self, decision: LifecycleDecision) {
        let label = match decision {
            LifecycleDecision::Use => "decision:use",
            LifecycleDecision::Validate => "decision:validate",
            LifecycleDecision::Refresh => "decision:refresh",
            LifecycleDecision::BeginDeviceFlow => "decision:begin-device-flow",
            LifecycleDecision::ReauthenticationRequired => "decision:reauthentication-required",
            LifecycleDecision::InvalidateRejected => "decision:invalidate-rejected",
            LifecycleDecision::ConfigurationRequired => "decision:configuration-required",
            LifecycleDecision::Retryable => "decision:retryable",
            LifecycleDecision::FailClosed(_) => "decision:fail-closed",
        };
        self.mark(label);
    }

    /// Clears the process witness when the store is no longer ready for the
    /// witnessed generation.
    pub(super) fn refresh_witness(&mut self) {
        let is_ready = matches!(self.store, Store::Ready(_));
        if !is_ready && self.witness_current {
            self.witness_current = false;
            self.mark("witness:cleared");
        }
    }

    /// Returns the coverage labels recorded so far.
    #[cfg(test)]
    pub(super) fn coverage(&self) -> &BTreeSet<&'static str> { &self.coverage }
}
