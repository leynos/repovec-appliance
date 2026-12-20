//! Durable status commits shared by the recovery paths.

use repovec_core::github_oauth::lifecycle::CredentialStatus;

use super::{
    super::{
        events,
        failure::{ConfigurationError, LifecycleFailure},
        session::{CommittedCredential, CredentialSession},
    },
    Recovery,
    Retirement,
};
use crate::github_device_flow::DeviceFlowRunError;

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

/// Commits `NeedsDeviceFlow` for a retired pair.
pub(super) fn retire<StoreError, OAuthError>(
    session: &impl CredentialSession<Error = StoreError>,
    retirement: Option<&Retirement>,
    reason: &'static str,
) -> Result<(), LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    let Some(retired) = retirement else {
        return Ok(());
    };
    events::reauthentication_required(retired.metadata.generation, reason);
    session
        .commit(&CommittedCredential {
            status: CredentialStatus::NeedsDeviceFlow,
            credential: retired.credential.clone(),
            metadata: retired.metadata.clone(),
        })
        .map_err(LifecycleFailure::Storage)
}

/// Retires the pair, or announces the requirement when nothing is stored.
///
/// A record with no retirement still names a generation when it is durably
/// unreleasable (for example `NeedsDeviceFlow`); the journal still records
/// why the run could not release it.
pub(super) fn require_reauthentication<StoreError, OAuthError>(
    session: &impl CredentialSession<Error = StoreError>,
    recovery: &Recovery,
    reason: &'static str,
) -> Result<(), LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    if recovery.retirement.is_none() {
        if let Some(generation) = recovery.generation {
            events::reauthentication_required(generation, reason);
        }
        return Ok(());
    }
    retire(session, recovery.retirement.as_ref(), reason)
}

/// Commits a status-only change that keeps the stored pair.
pub(super) fn commit_status<StoreError, OAuthError>(
    session: &impl CredentialSession<Error = StoreError>,
    status: CredentialStatus,
    retirement: &Retirement,
) -> Result<(), LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    session
        .commit(&CommittedCredential {
            status,
            credential: retirement.credential.clone(),
            metadata: retirement.metadata.clone(),
        })
        .map_err(LifecycleFailure::Storage)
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
