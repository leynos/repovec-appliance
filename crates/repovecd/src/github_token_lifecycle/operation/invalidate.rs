//! Durable generation invalidation for a rejected credential whose recovery
//! cannot commit a retirement intent.
//!
//! When validation rejects an unexpired access token and recovery needs an
//! OAuth client identifier that is not configured, the operation still
//! returns a configuration failure. Before returning, it commits the preserved
//! pair under a fresh `Ready` generation so no other process's witness for the
//! rejected generation can release the token, while the refresh credential
//! remains available for a later corrected invocation.

use repovec_core::github_oauth::lifecycle::{
    CredentialMetadata,
    CredentialStatus,
    LifecycleDecision,
    ValidationEvidence,
};

use super::{
    super::{
        failure::{ConfigurationError, LifecycleFailure},
        session::{CommittedCredential, CredentialHttp, CredentialSession},
    },
    Candidate,
    Invocation,
    Step,
};
use crate::github_device_flow::{DeviceFlowApi, Sleeper};

/// Returns whether a validated step must rotate its rejected generation before
/// returning a missing-client-identifier configuration failure.
pub(super) fn should_invalidate_rejection(step: &Step, has_client_id: bool) -> bool {
    step.evidence == ValidationEvidence::Rejected
        && !has_client_id
        && matches!(
            step.decision,
            LifecycleDecision::Refresh | LifecycleDecision::BeginDeviceFlow
        )
}

impl<H, A, S> Invocation<'_, '_, H, A, S>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Commits the rejected pair under a fresh generation while keeping it
    /// `Ready`, invalidating any witness for the rejected generation.
    ///
    /// # Errors
    ///
    /// Returns a configuration failure when a fresh generation cannot be
    /// allocated, or a storage failure when the rotated record cannot be
    /// committed.
    pub(super) fn invalidate_rejected_generation<St>(
        &self,
        session: &St,
        candidate: &mut Candidate,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let generation = self
            .runtime
            .generations
            .next_generation()
            .map_err(|error| {
                LifecycleFailure::Configuration(ConfigurationError::Generation(error))
            })?;
        let metadata = CredentialMetadata {
            generation,
            ..candidate.metadata.clone()
        };
        session
            .commit(&CommittedCredential {
                status: CredentialStatus::Ready,
                credential: candidate.credential.clone(),
                metadata: metadata.clone(),
            })
            .map_err(LifecycleFailure::Storage)?;
        candidate.metadata = metadata;
        Ok(())
    }
}
