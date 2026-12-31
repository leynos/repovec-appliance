//! Rejection reporting: retire exactly the generation an authenticated
//! rejection named, and ignore every other report.
//! Each report checks the durable generation before any invalidation commit.

use monotony::MonotonicClock;
use repovec_core::github_oauth::lifecycle::{
    CredentialGeneration,
    CredentialStatus,
    RejectionDecision,
    StoredIdentity,
    decide_rejection,
};
use thiserror::Error;

use super::{
    super::{
        budget::{NON_INTERACTIVE_BUDGET, OperationBudget, STORAGE_TIMEOUT},
        events,
        session::{CommittedCredential, CredentialSession, LoadedCredential},
        witness::{WitnessRegistry, WitnessRegistryError},
    },
    support::loaded_generation,
};

/// Failure to record a rejection report.
#[derive(Debug, Error)]
pub enum RejectionReportError<E>
where
    E: std::error::Error + Send + Sync + 'static,
{
    /// The in-process witness registry could not be accessed safely.
    #[error("the in-process witness registry is unusable")]
    Witness(#[from] WitnessRegistryError),
    /// The credential store failed while loading or retiring the record.
    #[error("the GitHub credential could not be stored")]
    Store(#[source] E),
    /// The operation budget was exhausted before a storage step could start.
    #[error("the operation budget was exhausted")]
    BudgetExceeded,
}

/// Reports a rejection of the given generation under the session lease.
///
/// A rejection retires only the generation it names. A report of another
/// generation, of an absent record, or of an already-retired record leaves the
/// store unchanged. Returns whether the stored credential was retired.
///
/// # Errors
///
/// Returns the store failure when the retirement cannot be committed, or
/// budget-exceeded when the budget cannot start the next storage step.
pub fn report_rejection<St: CredentialSession>(
    session: &St,
    witnesses: &WitnessRegistry,
    reported: CredentialGeneration,
    clock: &dyn MonotonicClock,
) -> Result<RejectionDecision, RejectionReportError<St::Error>> {
    // The reporting process saw this generation rejected, so any witness it
    // held for it is no longer evidence of acceptance.
    witnesses.clear(reported)?;
    let budget = OperationBudget::new(clock, NON_INTERACTIVE_BUDGET);
    report_rejection_with_budget(session, reported, &budget)
}

/// Reports a rejection under a caller-owned operation budget.
///
/// The caller clears the rejected generation's witness before any storage
/// step, so a composed path that opens the store and acquires the lease first
/// can pass that same budget here without a second witness clear. Every
/// storage step draws its limit from the remaining budget.
pub(crate) fn report_rejection_with_budget<St: CredentialSession>(
    session: &St,
    reported: CredentialGeneration,
    budget: &OperationBudget<'_>,
) -> Result<RejectionDecision, RejectionReportError<St::Error>> {
    let load_deadline = budget
        .step_deadline_limit(STORAGE_TIMEOUT)
        .ok_or(RejectionReportError::BudgetExceeded)?;
    let loaded = session
        .load(load_deadline)
        .map_err(RejectionReportError::Store)?;
    let stored = match &loaded {
        LoadedCredential::Versioned {
            status, metadata, ..
        } => Some(StoredIdentity::new(*status, metadata.generation)),
        LoadedCredential::Legacy(_) | LoadedCredential::Missing => None,
    };
    match decide_rejection(stored, reported) {
        RejectionDecision::Retire => {
            if let LoadedCredential::Versioned {
                credential,
                metadata,
                ..
            } = &loaded
            {
                let commit_deadline = budget
                    .step_deadline_limit(STORAGE_TIMEOUT)
                    .ok_or(RejectionReportError::BudgetExceeded)?;
                session
                    .commit(
                        &CommittedCredential {
                            status: CredentialStatus::NeedsDeviceFlow,
                            credential: credential.clone(),
                            metadata: metadata.clone(),
                        },
                        commit_deadline,
                    )
                    .map_err(RejectionReportError::Store)?;
            }
            events::token_rejected(reported);
            Ok(RejectionDecision::Retire)
        }
        RejectionDecision::Superseded => {
            events::token_rejection_stale(reported, loaded_generation(&loaded));
            Ok(RejectionDecision::Superseded)
        }
        RejectionDecision::AlreadyRetired => Ok(RejectionDecision::AlreadyRetired),
    }
}

/// Emits the unrecorded-rejection event when a report could not take the lease.
pub fn rejection_unrecorded(reported: CredentialGeneration) {
    events::token_rejection_unrecorded(reported);
}
