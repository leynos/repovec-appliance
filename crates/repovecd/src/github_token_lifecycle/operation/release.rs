//! Release and legacy-migration handling for a ready candidate.
//!
//! A usable candidate is returned unchanged when it is a versioned record, or
//! migrated atomically to a versioned `Ready` record before release when it
//! was a legacy bare bearer.

use repovec_core::github_oauth::lifecycle::CredentialStatus;

use super::{
    super::{
        events,
        failure::LifecycleFailure,
        session::{CommittedCredential, CredentialSession},
    },
    Candidate,
    Invocation,
    IssuedUserToken,
    check_cancel,
    support::{mark_current_witness, released},
    wall_now,
};
use crate::github_device_flow::{DeviceFlowApi, Sleeper};

impl<H, A, S> Invocation<'_, '_, H, A, S>
where
    H: super::super::session::CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Releases a candidate, migrating a legacy record first.
    pub(super) fn release<St>(
        &self,
        session: &St,
        candidate: Candidate,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        check_cancel(self.runtime.cancellation)?;
        if candidate.legacy {
            let now = wall_now(self.runtime.wall)?;
            let metadata = candidate.metadata.clone().with_observed_at(now);
            self.commit_record(
                session,
                &CommittedCredential {
                    status: CredentialStatus::Ready,
                    credential: candidate.credential.clone(),
                    metadata: metadata.clone(),
                },
            )?;
            check_cancel(self.runtime.cancellation)?;
            mark_current_witness(self.runtime, &metadata, now)?;
            events::token_stored(metadata.generation, "migrated");
            return Ok(released(candidate.credential, &metadata));
        }
        Ok(released(candidate.credential, &candidate.metadata))
    }
}
