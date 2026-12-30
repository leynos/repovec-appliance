//! Durable invalidation for a rejected credential whose recovery needs an
//! absent OAuth client identifier.
//!
//! Core policy selects `LifecycleDecision::InvalidateRejected` when validation
//! rejects an access token and refresh or device authorization would need a
//! client identifier that is not configured. The operation then commits the
//! preserved pair under a fresh `Ready` generation with a zero access lifetime,
//! so no other process's witness for the rejected generation can release the
//! token, while the refresh credential and its deadline remain available for a
//! later corrected invocation. Setting the effective access lifetime to zero
//! makes the access token unreleasable even if a later validation reports
//! acceptance.
//!
//! If a fresh generation cannot be allocated, the operation retires the record
//! with its existing generation so the credential is still unreleasable. When
//! durable storage rejects the commit, the previous `Ready` record remains and
//! the storage failure is returned; persisting the invalidation is impossible
//! until the store can be written again, which is the unavoidable limit of an
//! unavailable store.

use std::time::Duration;

use repovec_core::github_oauth::lifecycle::{
    CredentialGeneration,
    CredentialMetadata,
    CredentialStatus,
};

use super::{
    super::{
        failure::{ConfigurationError, LifecycleFailure},
        session::{CommittedCredential, CredentialHttp, CredentialSession},
    },
    Candidate,
    Invocation,
    check_cancel,
};
use crate::github_device_flow::{DeviceFlowApi, Sleeper};

/// Builds metadata for a preserved rejected pair under a fresh generation.
///
/// The access lifetime is set to zero so the policy treats the access token as
/// already expired and never releases it, even after a later validation
/// reports acceptance. The refresh deadline is preserved so a client-enabled
/// invocation can still exchange the refresh credential.
fn rejected_access_metadata(
    metadata: &CredentialMetadata,
    generation: CredentialGeneration,
) -> CredentialMetadata {
    let mut invalidated = metadata.clone();
    invalidated.generation = generation;
    invalidated.lifetime.access = Some(Duration::ZERO);
    invalidated
}

impl<H, A, S> Invocation<'_, '_, H, A, S>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Commits the rejected pair under a fresh, expired-access generation
    /// while keeping it `Ready`.
    ///
    /// # Errors
    ///
    /// Returns a configuration failure when a fresh generation cannot be
    /// allocated and the fallback retirement succeeds, or a storage failure
    /// when the rotated or retirement record cannot be committed.
    pub(super) fn invalidate_rejected_generation<St>(
        &self,
        session: &St,
        candidate: &mut Candidate,
        retire_reason: &'static str,
    ) -> Result<(), LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let generation = match self.runtime.generations.next_generation() {
            Ok(generation) => generation,
            Err(error) => {
                let retirement = candidate.retirement();
                self.retire(session, Some(&retirement), retire_reason)?;
                check_cancel(self.runtime.cancellation)?;
                return Err(LifecycleFailure::Configuration(
                    ConfigurationError::Generation(error),
                ));
            }
        };
        let metadata = rejected_access_metadata(&candidate.metadata, generation);
        self.commit_record(
            session,
            &CommittedCredential {
                status: CredentialStatus::Ready,
                credential: candidate.credential.clone(),
                metadata: metadata.clone(),
            },
        )?;
        check_cancel(self.runtime.cancellation)?;
        candidate.metadata = metadata;
        Ok(())
    }
}
