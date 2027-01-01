//! One fallback device authorization and its publication.
//!
//! The operation retires the stored pair, runs at most one interactive device
//! flow under the invocation budget, and commits the approved credential as a
//! durable `Ready` record before releasing it. Publication freshness and
//! cancellation are rechecked both before and after that final commit.

use std::time::{Duration, Instant};

use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{CredentialStatus, LifecycleDecision, ReadyCredential},
};

use super::{
    super::{
        budget::OperationBudget,
        events,
        failure::{ConfigurationError, LifecycleFailure},
        session::{Cancellation, CommittedCredential, CredentialHttp, CredentialSession},
    },
    EnsureMode,
    Invocation,
    IssuedUserToken,
    Recovery,
    check_cancel,
    commit::map_device_flow_failure,
    support::{mark_current_witness, publication_check, released},
};
use crate::github_device_flow::{
    DeviceFlowApi,
    DeviceFlowLoginRequest,
    DeviceFlowRuntime,
    DeviceLoginPrompt,
    FlowControl,
    PendingDeviceFlow,
    Sleeper,
    TokenStore,
    complete_device_flow_pending,
    record_storage_success,
};

/// Commits device-flow records through the held lifecycle session.
struct LeaseStore<'a, S: CredentialSession>(&'a S);

impl<S: CredentialSession> TokenStore for LeaseStore<'_, S> {
    type Error = S::Error;

    fn store(&self, credential: &ReadyCredential, deadline: Instant) -> Result<(), Self::Error> {
        self.0.commit(
            &CommittedCredential {
                status: CredentialStatus::Ready,
                credential: credential.credential.clone(),
                metadata: credential.metadata.clone(),
            },
            deadline,
        )
    }
}

/// Fixed limit for one device-flow request or poll, capped by the budget.
const POLL_STEP_LIMIT: Duration = Duration::from_secs(30);

/// Bridges cancellation and the operation budget to the device-flow control.
struct ControlBridge<'b, 'a> {
    /// Caller's cancellation signal.
    cancellation: &'b dyn Cancellation,
    /// Remaining operation budget, extended once on authorization.
    budget: &'b OperationBudget<'a>,
}

impl FlowControl for ControlBridge<'_, '_> {
    fn should_abort(&self) -> bool {
        self.cancellation.is_cancelled() || self.budget.remaining().is_none()
    }

    fn step_limit(&self) -> Option<Duration> { self.budget.step_limit(POLL_STEP_LIMIT) }

    fn step_deadline(&self) -> Option<Instant> { self.budget.step_deadline_limit(POLL_STEP_LIMIT) }

    fn sleep_limit(&self) -> Option<Duration> { self.budget.remaining() }

    fn on_authorization(&self, expires_in: Duration) { self.budget.extend(expires_in); }
}

/// The inputs one device-flow attempt needs.
struct FlowPlan<'p> {
    /// Configured OAuth client identifier.
    client_id: ClientId,
    /// Requested scopes.
    scopes: &'p [String],
    /// Prompt callback presented before polling.
    present_prompt: &'p dyn Fn(&DeviceLoginPrompt),
}

impl<H, A, S> Invocation<'_, '_, H, A, S>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Commits `NeedsDeviceFlow`, runs at most one device flow, and publishes it.
    ///
    /// The caller supplies the decision core selected from the prompting
    /// permission, so this method only performs it. A missing OAuth client
    /// identifier is a configuration failure reported before the stored pair is
    /// retired, keeping a refreshable record intact for a corrected retry.
    pub(super) fn recover<St>(
        &mut self,
        session: &St,
        recovery: &Recovery,
        decision: LifecycleDecision,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        match decision {
            LifecycleDecision::BeginDeviceFlow => self.begin_device_flow(session, recovery),
            LifecycleDecision::ReauthenticationRequired => {
                self.require_reauthentication(session, recovery, "reauthentication_required")?;
                check_cancel(self.runtime.cancellation)?;
                Err(LifecycleFailure::ReauthenticationRequired)
            }
            LifecycleDecision::ConfigurationRequired => Err(LifecycleFailure::Configuration(
                ConfigurationError::ClientNotConfigured,
            )),
            // Core selects recovery only for these decisions; any other value
            // would be a caller defect best surfaced as retryable.
            _ => Err(LifecycleFailure::Retryable),
        }
    }

    /// Retires the pair and runs one interactive device authorization.
    fn begin_device_flow<St>(
        &mut self,
        session: &St,
        recovery: &Recovery,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let EnsureMode::Interactive(present_prompt) = self.mode else {
            self.require_reauthentication(session, recovery, "reauthentication_required")?;
            check_cancel(self.runtime.cancellation)?;
            return Err(LifecycleFailure::ReauthenticationRequired);
        };
        let client_id = self
            .request
            .client_id
            .clone()
            .ok_or(LifecycleFailure::Configuration(
                ConfigurationError::ClientNotConfigured,
            ))?;
        check_cancel(self.runtime.cancellation)?;
        self.retire(
            session,
            recovery.retirement.as_ref(),
            "device_flow_required",
        )?;
        check_cancel(self.runtime.cancellation)?;
        let plan = FlowPlan {
            client_id,
            scopes: &self.request.scopes,
            present_prompt: *present_prompt,
        };
        let started = self.runtime.clock.now();
        let pending = self.run_device_flow(session, &plan)?;
        self.publish_device_flow(session, pending, started)
    }

    /// Checks publication evidence and commits the pending device-flow pair.
    fn publish_device_flow<St>(
        &self,
        session: &St,
        pending: PendingDeviceFlow,
        started: Instant,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        check_cancel(self.runtime.cancellation)?;
        if self.budget.remaining().is_none() {
            return Err(LifecycleFailure::BudgetExceeded);
        }
        let _checked_before = publication_check::<St::Error, A::Error>(
            &pending.metadata,
            started,
            self.runtime.wall,
            self.runtime.clock,
        )?;
        self.commit_record(
            session,
            &CommittedCredential {
                status: CredentialStatus::Ready,
                credential: pending.credential.clone(),
                metadata: pending.metadata.clone(),
            },
        )?;
        record_storage_success();
        // Recheck cancellation, budget, and both deadlines after durable
        // persistence so nothing expired during storage work is released.
        check_cancel(self.runtime.cancellation)?;
        if self.budget.remaining().is_none() {
            return Err(LifecycleFailure::BudgetExceeded);
        }
        let checked_at = publication_check::<St::Error, A::Error>(
            &pending.metadata,
            started,
            self.runtime.wall,
            self.runtime.clock,
        )?;
        mark_current_witness(self.runtime, &pending.metadata, checked_at)?;
        events::token_stored(pending.generation, "device_flow");
        Ok(released(pending.credential, &pending.metadata))
    }

    /// Runs exactly one device authorization through the held session.
    fn run_device_flow<St>(
        &self,
        session: &St,
        plan: &FlowPlan<'_>,
    ) -> Result<PendingDeviceFlow, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let store = LeaseStore(session);
        let control = ControlBridge {
            cancellation: self.runtime.cancellation,
            budget: &self.budget,
        };
        let device_runtime = DeviceFlowRuntime {
            api: self.runtime.device_api,
            store: &store,
            sleeper: self.runtime.sleeper,
            clock: self.runtime.clock,
            wall: self.runtime.wall,
            generations: self.runtime.generations,
            control: &control,
        };
        let login = DeviceFlowLoginRequest {
            client_id: plan.client_id.clone(),
            scopes: plan.scopes.to_vec(),
        };
        complete_device_flow_pending(&device_runtime, &login, plan.present_prompt).map_err(
            |error| map_device_flow_failure(error, self.runtime.cancellation.is_cancelled()),
        )
    }
}
