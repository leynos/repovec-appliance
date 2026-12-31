//! Application module for the GitHub token lifecycle.
//!
//! The pure policy lives in `repovec_core::github_oauth::lifecycle`. This
//! module supplies the runtime adapters, the application ports, and the one
//! serialized operation that turns a stored record into a usable credential or
//! a typed failure. It also owns the in-process witness registry and the
//! operation budget.

mod adapters;
mod budget;
mod events;
mod failure;
mod http;
mod operation;
mod session;
mod witness;

pub use adapters::{OsGenerationSource, SystemWallClock};
pub use budget::{
    DEVICE_FLOW_EXTENSION_LIMIT,
    NON_INTERACTIVE_BUDGET,
    OperationBudget,
    STORAGE_TIMEOUT,
};
pub use failure::{ConfigurationError, LifecycleCategory, LifecycleFailure};
pub use http::{GitHubCredentialHttp, GitHubIdentityClient};
use operation::report_rejection_with_budget;
pub use operation::{
    EnsureMode,
    IssuedUserToken,
    LifecycleInvocation,
    LifecycleRequest,
    LifecycleRuntime,
    RejectionReportError,
    recover_credential,
    recover_stored_credential,
    rejection_unrecorded,
    report_rejection,
    run_credential_lifecycle,
    run_credential_lifecycle_with_budget,
    run_stored_credential_lifecycle,
    run_stored_credential_lifecycle_with_budget,
};
use repovec_core::github_oauth::lifecycle::{CredentialGeneration, RejectionDecision};
pub use session::{
    Cancellation,
    CommittedCredential,
    CredentialHttp,
    CredentialSession,
    HttpError,
    LoadedCredential,
    NeverCancelled,
    RefreshOutcome,
    ValidationOutcome,
};
pub use witness::{WitnessRegistry, WitnessRegistryError};

use crate::github_token_store::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LeaseError,
    LeaseSession,
    TokenStoreError,
};

/// Reports a rejection through the store, taking the lease without waiting.
///
/// A busy lease emits `token_rejection_unrecorded`; the next invocation's
/// validation still detects a genuinely revoked credential.
///
/// # Errors
///
/// Returns [`LifecycleFailure::Busy`] when another operation holds the lease,
/// and a storage or configuration failure otherwise.
pub fn report_rejection_for_store<E>(
    store: &EncryptedGitHubTokenStore<E>,
    witnesses: &WitnessRegistry,
    reported: CredentialGeneration,
    clock: &dyn monotony::MonotonicClock,
) -> Result<RejectionDecision, LifecycleFailure<TokenStoreError<E::Error>, std::convert::Infallible>>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    let budget = OperationBudget::new(clock, NON_INTERACTIVE_BUDGET);
    report_rejection_for_store_with_budget(store, witnesses, reported, &budget)
}

/// Reports a rejection through the store under a caller-owned operation
/// budget.
///
/// The budget also bounds opening the stable lock file and acquiring the
/// exclusive lease, so a composition root that created the budget before
/// opening the store keeps one deadline across opening, lease acquisition,
/// loading, and retirement. A lease timeout is reported as budget-exceeded;
/// a poisoned registry still fails closed before any lease is acquired.
///
/// # Errors
///
/// Returns [`LifecycleFailure::Busy`] when another operation holds the lease,
/// [`LifecycleFailure::BudgetExceeded`] when the budget cannot start or finish
/// lease acquisition or a storage step, and a storage or configuration failure
/// otherwise.
pub fn report_rejection_for_store_with_budget<E>(
    store: &EncryptedGitHubTokenStore<E>,
    witnesses: &WitnessRegistry,
    reported: CredentialGeneration,
    budget: &OperationBudget<'_>,
) -> Result<RejectionDecision, LifecycleFailure<TokenStoreError<E::Error>, std::convert::Infallible>>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    // The reporting process saw this generation rejected, so any witness it
    // held stops being evidence of acceptance even when the lease cannot be
    // taken. A poisoned registry fails closed before any lease is acquired.
    witnesses
        .clear(reported)
        .map_err(|error| LifecycleFailure::Configuration(ConfigurationError::Witness(error)))?;
    let lease_deadline = budget
        .step_deadline_limit(STORAGE_TIMEOUT)
        .ok_or(LifecycleFailure::BudgetExceeded)?;
    match store.acquire_lease_by(lease_deadline) {
        Ok(lease) => {
            let session = LeaseSession::new(&lease);
            report_rejection_with_budget(&session, reported, budget).map_err(|report_error| {
                match report_error {
                    RejectionReportError::Witness(witness_error) => {
                        LifecycleFailure::Configuration(ConfigurationError::Witness(witness_error))
                    }
                    RejectionReportError::Store(store_error) => {
                        LifecycleFailure::Storage(store_error)
                    }
                    RejectionReportError::BudgetExceeded => LifecycleFailure::BudgetExceeded,
                }
            })
        }
        Err(LeaseError::Busy) => {
            rejection_unrecorded(reported);
            Err(LifecycleFailure::Busy)
        }
        Err(LeaseError::TimedOut(_)) => Err(LifecycleFailure::BudgetExceeded),
        Err(_) => Err(LifecycleFailure::Configuration(
            ConfigurationError::Request {
                reason: "credential lease unavailable",
            },
        )),
    }
}

#[cfg(test)]
mod tests;
