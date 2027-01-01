//! Retirement effects of the abstract trace model.
//!
//! These effects persist a retirement that makes the stored credential
//! unreleasable until the next grant: the start of a device flow replaces any
//! stored generation, and a reauthentication-required decision retires the
//! current one without an external grant.

use proptest::prelude::*;

use super::{CommitStage, GrantPlan, Persistence, Store, StoreChange, model::Model};

impl Model {
    /// Persists a device-flow retirement, then performs one grant and publication.
    pub(super) fn begin_device_flow(&mut self, plan: GrantPlan) -> Result<(), TestCaseError> {
        let current = self.store.stored_record().cloned();
        let effective_plan = if let Some(record) = current {
            let generation = record.metadata.generation;
            let change = StoreChange {
                intended: Store::NeedsDeviceFlow(record),
                old_retired: Some(generation),
                new_used: None,
                new_grant: None,
                consumes_grant: false,
            };
            if plan.persistence != Persistence::Succeeded
                && plan.failure_stage == CommitStage::Initial
            {
                return self.fail_commit(change, plan.persistence);
            }
            self.commit_transition(change)?;
            plan
        } else {
            GrantPlan {
                failure_stage: CommitStage::Publication,
                ..plan
            }
        };
        self.grant_and_publish(effective_plan)
    }

    /// Retires the stored generation for a reauthentication-required decision.
    pub(super) fn retire_for_reauth(
        &mut self,
        persistence: Persistence,
    ) -> Result<(), TestCaseError> {
        let Some(record) = self.store.stored_record().cloned() else {
            return Ok(());
        };
        let generation = record.metadata.generation;
        let change = StoreChange {
            intended: Store::NeedsDeviceFlow(record),
            old_retired: Some(generation),
            new_used: None,
            new_grant: None,
            consumes_grant: false,
        };
        if persistence != Persistence::Succeeded {
            return self.fail_commit(change, persistence);
        }
        self.commit_transition(change)
    }
}
