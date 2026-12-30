//! Durable and external effects of the abstract trace model.
//!
//! These methods model intent and retirement commits, failed persistence with
//! old-or-new complete visible records, external grants, publication checks,
//! generation freshness, and invariant/output verification. Keeping them apart
//! from the decision bridge lets the model file stay focused on operation
//! selection and state observation.

use std::time::Duration;

use proptest::prelude::*;

use super::{
    super::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        TimeEvidence,
        UnixSeconds,
        ValidationEvidence,
        decide_publication,
    },
    CommitStage,
    Emitted,
    GrantPair,
    GrantPlan,
    Persistence,
    Store,
    StoreChange,
    model::{Model, current_pair},
};
impl Model {
    /// Returns whether a generation has never been issued or retired.
    fn is_unused_generation(&self, candidate: CredentialGeneration) -> bool {
        !self.used.contains(&candidate) && !self.retired.contains(&candidate)
    }

    /// Returns a generation label not present in the issued or retired set.
    fn fresh_generation(&mut self) -> CredentialGeneration {
        loop {
            let value = if self.next_generation == 0 {
                1
            } else {
                self.next_generation
            };
            let candidate = CredentialGeneration::from_u128(value);
            self.next_generation = match value.checked_add(1) {
                Some(next) if next != 0 => next,
                _ => 1,
            };
            if value != 0 && self.is_unused_generation(candidate) {
                self.mark("generation:fresh");
                return candidate;
            }
            self.mark("generation:collision-skipped");
        }
    }

    /// Records retirement of the old generation, when one was replaced.
    fn retire_old(&mut self, old: Option<CredentialGeneration>) {
        if let Some(generation) = old.filter(|candidate| !self.retired.contains(candidate)) {
            self.retired.push(generation);
        }
    }

    /// Rejects a newly issued generation that was already used or retired.
    fn record_new_generation(&mut self, new: CredentialGeneration) -> Result<(), TestCaseError> {
        if new.to_u128() == 0 {
            return Err(TestCaseError::fail("a commit reused the zero generation"));
        }
        if self.used.contains(&new) {
            return Err(TestCaseError::fail(
                "a commit reused an already issued generation",
            ));
        }
        if self.retired.contains(&new) {
            return Err(TestCaseError::fail("a commit reused a retired generation"));
        }
        self.used.push(new);
        Ok(())
    }

    /// Commits a complete intended store, recording its generation history
    /// and grant provenance.
    pub(super) fn commit_transition(&mut self, change: StoreChange) -> Result<(), TestCaseError> {
        self.retire_old(change.old_retired);
        if let Some(new) = change.new_used {
            self.record_new_generation(new)?;
        }
        self.store = change.intended;
        if let Some(pair) = change.new_pair {
            self.granted.push(pair);
        }
        self.refresh_witness();
        self.mark("persistence:succeeded");
        Ok(())
    }

    /// Applies a failed commit, leaving either the old or new complete record.
    pub(super) fn fail_commit(
        &mut self,
        change: StoreChange,
        persistence: Persistence,
    ) -> Result<(), TestCaseError> {
        match persistence {
            Persistence::FailedOld => {
                self.mark("persistence:failed-old");
                Ok(())
            }
            Persistence::FailedNew => {
                self.mark("persistence:failed-new");
                self.commit_transition(change)
            }
            Persistence::Succeeded => Err(TestCaseError::fail(
                "fail_commit requires a failed persistence outcome",
            )),
        }
    }

    /// Rotates a rejected credential to a fresh unreleasable generation.
    pub(super) fn invalidate_rejected(
        &mut self,
        persistence: Persistence,
    ) -> Result<(), TestCaseError> {
        let Some(metadata) = self.store.metadata().cloned() else {
            return Err(TestCaseError::fail(
                "invalidated a rejection without a ready credential",
            ));
        };
        let generation = self.fresh_generation();
        let rotated = CredentialMetadata::new(
            generation,
            metadata.issued_at,
            CredentialLifetime {
                access: Some(Duration::ZERO),
                refresh: metadata.lifetime.refresh,
            },
            metadata.has_refresh,
        );
        let intended = Store::Ready { metadata: rotated };
        let old = metadata.generation;
        let change = StoreChange {
            intended,
            old_retired: Some(old),
            new_used: Some(generation),
            new_pair: Some(GrantPair {
                access: generation.to_u128(),
                refresh: metadata.has_refresh.then(|| generation.to_u128()),
            }),
        };
        if persistence != Persistence::Succeeded {
            self.fail_commit(change, persistence)?;
            self.refresh_witness();
            return Ok(());
        }
        self.commit_transition(change)
    }

    /// Checks the generation guards before a release.
    fn check_release_generation(
        &self,
        generation: CredentialGeneration,
    ) -> Result<(), TestCaseError> {
        if generation.to_u128() == 0 {
            return Err(TestCaseError::fail("released the zero generation"));
        }
        if self.retired.contains(&generation) {
            return Err(TestCaseError::fail("released a retired generation"));
        }
        if !self.used.contains(&generation) {
            return Err(TestCaseError::fail(
                "released a generation that was never issued",
            ));
        }
        Ok(())
    }

    /// Checks the validation and witness evidence of a release.
    fn check_release_evidence(&self, validation: ValidationEvidence) -> Result<(), TestCaseError> {
        if matches!(
            validation,
            ValidationEvidence::Rejected | ValidationEvidence::TransientFailure
        ) {
            return Err(TestCaseError::fail(
                "released despite rejected or transient validation evidence",
            ));
        }
        let witnessed = matches!(self.store, Store::Ready { .. }) && self.witness_current;
        if !(matches!(validation, ValidationEvidence::Accepted) || witnessed) {
            return Err(TestCaseError::fail(
                "released without an accepted validation or a witness",
            ));
        }
        Ok(())
    }

    /// Releases the current credential after checking its guards.
    pub(super) fn release(
        &self,
        time: TimeEvidence,
        validation: ValidationEvidence,
    ) -> Result<CredentialGeneration, TestCaseError> {
        let Some(metadata) = self.store.metadata() else {
            return Err(TestCaseError::fail("released without a ready credential"));
        };
        self.check_release_generation(metadata.generation)?;
        self.check_release_evidence(validation)?;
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
        Ok(metadata.generation)
    }

    /// Persists a refresh intent, then performs one grant and publication.
    pub(super) fn refresh(&mut self, plan: GrantPlan) -> Result<(), TestCaseError> {
        let Some(current) = self.store.generation() else {
            return Err(TestCaseError::fail(
                "selected refresh without a stored generation",
            ));
        };
        let change = StoreChange {
            intended: Store::Refreshing(current),
            old_retired: Some(current),
            new_used: None,
            new_pair: None,
        };
        if plan.persistence != Persistence::Succeeded && plan.failure_stage == CommitStage::Initial
        {
            return self.fail_commit(change, plan.persistence);
        }
        self.commit_transition(change)?;
        self.grant_and_publish(plan)
    }

    /// Applies an external grant and its publication commit.
    pub(super) fn grant_and_publish(&mut self, plan: GrantPlan) -> Result<(), TestCaseError> {
        let GrantPlan {
            time,
            grant,
            fresh_lifetime,
            persistence,
            failure_stage,
            storage_advance,
        } = plan;
        if !grant {
            self.mark("grant:rejected");
            if let Some(generation) = self.store.generation() {
                self.store = Store::NeedsDeviceFlow(generation);
            }
            self.refresh_witness();
            return Ok(());
        }
        let generation = self.fresh_generation();
        let metadata = CredentialMetadata::new(
            generation,
            time.now,
            CredentialLifetime {
                access: fresh_lifetime.map(Duration::from_secs),
                refresh: None,
            },
            false,
        );
        if decide_publication(&metadata, time).is_err() {
            self.mark("publication:pre-check-failed");
            return Ok(());
        }
        let post_time = TimeEvidence::at(UnixSeconds::new(
            time.now.get().saturating_add(storage_advance),
        ));
        let post_ok = decide_publication(&metadata, post_time).is_ok();
        let pair = GrantPair {
            access: generation.to_u128(),
            refresh: None,
        };
        self.granted.push(pair);
        self.mark("grant:recorded");
        if persistence != Persistence::Succeeded && failure_stage == CommitStage::Publication {
            let change = StoreChange {
                intended: Store::Ready { metadata },
                old_retired: None,
                new_used: Some(generation),
                new_pair: None,
            };
            // A failed publication write emits nothing; a failed-new write
            // leaves the complete new record without a recorded witness.
            self.witness_current = false;
            self.fail_commit(change, persistence)?;
            return Ok(());
        }
        let change = StoreChange {
            intended: Store::Ready { metadata },
            old_retired: None,
            new_used: Some(generation),
            new_pair: None,
        };
        self.witness_current = false;
        self.commit_transition(change)?;
        if post_ok {
            self.witness_current = true;
            self.mark("witness:recorded");
            self.emitted = Emitted::Publication(generation);
        } else {
            self.mark("publication:post-check-failed");
        }
        Ok(())
    }

    /// Checks the durable and generation invariants after one operation.
    pub(super) fn check_invariants(&self) -> Result<(), TestCaseError> {
        if let Some(generation) = self.store.generation() {
            prop_assert_ne!(
                generation.to_u128(),
                0,
                "a stored generation must be non-zero",
            );
            prop_assert!(
                self.used.contains(&generation),
                "a stored generation must have been issued",
            );
            if matches!(self.store, Store::Ready { .. }) {
                prop_assert!(
                    !self.retired.contains(&generation),
                    "a ready generation must not be retired",
                );
            }
        }
        for generation in &self.retired {
            prop_assert!(
                self.used.contains(generation),
                "every retired generation must have been issued",
            );
        }
        if let Some(pair) = current_pair(&self.store) {
            prop_assert!(
                self.granted.iter().any(|grant| grant.access == pair.access),
                "a stored access identity must come from an observed grant; store={:?}",
                self.store,
            );
        }
        if self.witness_current {
            let Store::Ready { metadata } = &self.store else {
                return Err(TestCaseError::fail(
                    "a witness must name a ready credential",
                ));
            };
            prop_assert_ne!(
                metadata.generation.to_u128(),
                0,
                "a witnessed credential must have a non-zero generation",
            );
        }
        Ok(())
    }

    /// Checks that an emitted output names the current committed generation.
    pub(super) fn check_emitted(&self) -> Result<(), TestCaseError> {
        match self.emitted {
            Emitted::None => Ok(()),
            Emitted::Use(generation) => {
                let Some(metadata) = self.store.metadata() else {
                    return Err(TestCaseError::fail(
                        "a used output must leave a ready credential",
                    ));
                };
                prop_assert_eq!(
                    metadata.generation,
                    generation,
                    "a used output must name the current generation",
                );
                prop_assert!(
                    !self.retired.contains(&generation),
                    "a used output must not name a retired generation",
                );
                Ok(())
            }
            Emitted::Publication(generation) => {
                let Store::Ready { metadata } = &self.store else {
                    return Err(TestCaseError::fail(
                        "a publication must leave a ready credential",
                    ));
                };
                prop_assert_eq!(
                    metadata.generation,
                    generation,
                    "a publication must name the newly committed generation",
                );
                prop_assert!(
                    self.witness_current,
                    "a publication must mark a current witness",
                );
                prop_assert!(
                    !self.retired.contains(&generation),
                    "a publication must not name a retired generation",
                );
                Ok(())
            }
        }
    }
}
