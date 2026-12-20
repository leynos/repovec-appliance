//! One fallback device authorization and its publication.

use std::time::{Duration, Instant};

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{
        CredentialStatus,
        LifecycleDecision,
        ReadyCredential,
        TimeEvidence,
        decide_publication,
    },
};

use super::{
    super::{
        budget::DEVICE_FLOW_EXTENSION_LIMIT,
        events,
        failure::LifecycleFailure,
        session::{Cancellation, CommittedCredential, CredentialHttp, CredentialSession},
    },
    EnsureMode,
    Invocation,
    IssuedUserToken,
    Recovery,
    check_cancel,
    commit::{map_device_flow_failure, require_reauthentication, retire},
    mark_current_witness,
    released,
    wall_now,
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

    fn store(&self, credential: &ReadyCredential) -> Result<(), Self::Error> {
        self.0.commit(&CommittedCredential {
            status: CredentialStatus::Ready,
            credential: credential.credential.clone(),
            metadata: credential.metadata.clone(),
        })
    }
}

/// Bridges cancellation and the budget deadline to the device-flow abort signal.
struct ControlBridge<'a> {
    /// Caller's cancellation signal.
    cancellation: &'a dyn Cancellation,
    /// Monotonic clock used for the deadline check.
    clock: &'a dyn MonotonicClock,
    /// Instant after which polling must stop.
    deadline: Instant,
}

impl FlowControl for ControlBridge<'_> {
    fn should_abort(&self) -> bool {
        self.cancellation.is_cancelled() || self.clock.now() >= self.deadline
    }

    fn step_limit(&self) -> Option<Duration> {
        let remaining = self.deadline.checked_duration_since(self.clock.now())?;
        (remaining >= Duration::from_secs(1)).then(|| remaining.min(Duration::from_secs(30)))
    }

    fn sleep_limit(&self) -> Option<Duration> {
        self.deadline.checked_duration_since(self.clock.now())
    }
}

/// The inputs one device-flow attempt needs.
struct FlowPlan<'p> {
    /// Configured OAuth client identifier.
    client_id: ClientId,
    /// Requested scopes.
    scopes: &'p [String],
    /// Prompt callback presented before polling.
    present_prompt: &'p dyn Fn(&DeviceLoginPrompt),
    /// Instant after which polling must stop.
    deadline: Instant,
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
                require_reauthentication(session, recovery, "reauthentication_required")?;
                Err(LifecycleFailure::ReauthenticationRequired)
            }
            // Core selects recovery only for these two decisions; any other
            // value would be a caller defect best surfaced as retryable.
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
            require_reauthentication(session, recovery, "reauthentication_required")?;
            return Err(LifecycleFailure::ReauthenticationRequired);
        };
        let Some(client_id) = self.request.client_id.clone() else {
            return Err(LifecycleFailure::Configuration(
                super::super::failure::ConfigurationError::Request {
                    reason: "GitHub OAuth client identifier is not configured",
                },
            ));
        };
        check_cancel(self.runtime.cancellation)?;
        retire(
            session,
            recovery.retirement.as_ref(),
            "device_flow_required",
        )?;
        check_cancel(self.runtime.cancellation)?;
        self.budget.extend(DEVICE_FLOW_EXTENSION_LIMIT);
        let plan = FlowPlan {
            client_id,
            scopes: &self.request.scopes,
            present_prompt: *present_prompt,
            deadline: self.budget.deadline(),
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
        let checked_at = wall_now(self.runtime.wall)?;
        let elapsed = self.runtime.clock.now().saturating_duration_since(started);
        decide_publication(
            &pending.metadata,
            TimeEvidence {
                now: checked_at,
                elapsed_since_issue: Some(elapsed),
            },
        )
        .map_err(LifecycleFailure::Policy)?;
        session
            .commit(&CommittedCredential {
                status: CredentialStatus::Ready,
                credential: pending.credential.clone(),
                metadata: pending.metadata.clone(),
            })
            .map_err(LifecycleFailure::Storage)?;
        record_storage_success();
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
            clock: self.runtime.clock,
            deadline: plan.deadline,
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
