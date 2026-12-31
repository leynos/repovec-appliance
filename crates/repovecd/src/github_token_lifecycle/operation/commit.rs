//! Durable status commits shared by the recovery paths.
//!
//! Every lifecycle commit passes through one invocation helper that checks
//! cancellation and the remaining operation budget before starting storage,
//! then applies the recovery rule that retirement events are emitted only
//! after their durable `NeedsDeviceFlow` commit succeeds.

use std::time::Instant;

use repovec_core::github_oauth::lifecycle::CredentialStatus;

use super::{
    super::{
        budget::STORAGE_TIMEOUT,
        events,
        failure::{ConfigurationError, LifecycleFailure},
        session::{CommittedCredential, CredentialHttp, CredentialSession},
    },
    Invocation,
    Recovery,
    Retirement,
    check_cancel,
};
use crate::github_device_flow::{DeviceFlowApi, DeviceFlowRunError, Sleeper};

/// Maps a device-flow failure onto the lifecycle failure.
pub(super) fn map_device_flow_failure<StoreError, OAuthError>(
    failure: DeviceFlowRunError<OAuthError, StoreError>,
    cancelled: bool,
) -> LifecycleFailure<StoreError, OAuthError>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    match failure {
        DeviceFlowRunError::OAuth(error) => LifecycleFailure::DeviceFlowOAuth(error),
        DeviceFlowRunError::Storage(error) => LifecycleFailure::Storage(error),
        DeviceFlowRunError::Terminal(error) => LifecycleFailure::Terminal(error),
        DeviceFlowRunError::Aborted => {
            if cancelled {
                LifecycleFailure::Cancelled
            } else {
                LifecycleFailure::BudgetExceeded
            }
        }
        DeviceFlowRunError::Clock(error) => {
            LifecycleFailure::Configuration(ConfigurationError::Clock(error))
        }
        DeviceFlowRunError::Generation(error) => {
            LifecycleFailure::Configuration(ConfigurationError::Generation(error))
        }
    }
}

impl<H, A, S> Invocation<'_, '_, H, A, S>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Returns the absolute storage step deadline or budget-exceeded.
    pub(super) fn storage_deadline<St>(
        &self,
    ) -> Result<Instant, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        self.budget
            .step_deadline_limit(STORAGE_TIMEOUT)
            .ok_or(LifecycleFailure::BudgetExceeded)
    }

    /// Checks cancellation and storage budget, then returns the storage
    /// deadline.
    fn storage_step<St>(&self) -> Result<Instant, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        check_cancel(self.runtime.cancellation)?;
        self.storage_deadline::<St>()
    }

    /// Runs one bounded storage effect after checking cancellation and budget.
    fn with_storage<St, Out>(
        &self,
        session: &St,
        effect: impl FnOnce(&St, Instant) -> Result<Out, St::Error>,
    ) -> Result<Out, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let deadline = self.storage_step::<St>()?;
        effect(session, deadline).map_err(LifecycleFailure::Storage)
    }

    /// Checks cancellation and storage budget, then commits a durable record.
    pub(super) fn commit_record<St>(
        &self,
        session: &St,
        record: &CommittedCredential,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        self.with_storage(session, |target, deadline| target.commit(record, deadline))
    }

    /// Commits `NeedsDeviceFlow` for a retired pair.
    ///
    /// The `reauthentication_required` event is emitted only after the durable
    /// commit succeeds, so a failed or cancelled retirement never claims one.
    pub(crate) fn retire<St>(
        &self,
        session: &St,
        retirement: Option<&Retirement>,
        reason: &'static str,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let Some(retired) = retirement else {
            return Ok(());
        };
        self.commit_record(
            session,
            &CommittedCredential {
                status: CredentialStatus::NeedsDeviceFlow,
                credential: retired.credential.clone(),
                metadata: retired.metadata.clone(),
            },
        )?;
        events::reauthentication_required(retired.metadata.generation, reason);
        Ok(())
    }

    /// Retires the pair, or announces the requirement when nothing is stored.
    ///
    /// A record with no retirement still names a generation when it is durably
    /// unreleasable (for example `NeedsDeviceFlow`); the journal still records
    /// why the run could not release it.
    pub(crate) fn require_reauthentication<St>(
        &self,
        session: &St,
        recovery: &Recovery,
        reason: &'static str,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        if recovery.retirement.is_none() {
            if let Some(generation) = recovery.generation {
                events::reauthentication_required(generation, reason);
            }
            return Ok(());
        }
        self.retire(session, recovery.retirement.as_ref(), reason)
    }

    /// Commits a status-only change that keeps the stored pair.
    pub(crate) fn commit_status<St>(
        &self,
        session: &St,
        status: CredentialStatus,
        retirement: &Retirement,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        self.commit_record(
            session,
            &CommittedCredential {
                status,
                credential: retirement.credential.clone(),
                metadata: retirement.metadata.clone(),
            },
        )
    }

    /// Preserves a corrupt record within the operation budget.
    pub(crate) fn preserve_corrupt<St>(
        &self,
        session: &St,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        self.with_storage(session, CredentialSession::preserve_corrupt)
    }
}

#[cfg(test)]
mod tests {
    //! Unit tests for device-flow failure mapping.

    use std::convert::Infallible;

    use super::{DeviceFlowRunError, LifecycleFailure, map_device_flow_failure};

    #[test]
    fn aborted_device_flow_maps_to_cancelled_only_when_cancelled() {
        let cancelled: LifecycleFailure<Infallible, Infallible> =
            map_device_flow_failure(DeviceFlowRunError::Aborted, true);
        assert!(
            matches!(cancelled, LifecycleFailure::Cancelled),
            "an aborted flow with cancellation must report Cancelled, got {cancelled:?}"
        );

        let budget: LifecycleFailure<Infallible, Infallible> =
            map_device_flow_failure(DeviceFlowRunError::Aborted, false);
        assert!(
            matches!(budget, LifecycleFailure::BudgetExceeded),
            "an aborted flow without cancellation must report BudgetExceeded, got {budget:?}"
        );
    }
}
