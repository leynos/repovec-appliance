//! One fallback device authorization and its publication.

use std::time::{Duration, Instant};

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{CredentialStatus, ReadyCredential, TimeEvidence, decide_publication},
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
    commit::{map_device_flow_failure, retire},
    released,
    wall_now,
};
use crate::github_device_flow::{
    CompletedDeviceFlow,
    DeviceFlowApi,
    DeviceFlowLoginRequest,
    DeviceFlowRuntime,
    DeviceLoginPrompt,
    FlowControl,
    Sleeper,
    TokenStore,
    complete_device_flow,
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
    pub(super) fn recover<St>(
        &mut self,
        session: &St,
        recovery: &Recovery,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        retire(
            session,
            recovery.retirement.as_ref(),
            "device_flow_required",
        )?;
        let EnsureMode::Interactive(present_prompt) = self.mode else {
            if let Some(generation) = recovery.generation {
                events::reauthentication_required(generation, "non_interactive");
            }
            return Err(LifecycleFailure::ReauthenticationRequired);
        };
        let Some(client_id) = self.request.client_id.clone() else {
            if let Some(generation) = recovery.generation {
                events::reauthentication_required(generation, "client_id_missing");
            }
            return Err(LifecycleFailure::ReauthenticationRequired);
        };
        check_cancel(self.runtime.cancellation)?;
        self.budget.extend(DEVICE_FLOW_EXTENSION_LIMIT);
        let plan = FlowPlan {
            client_id,
            scopes: &self.request.scopes,
            present_prompt: *present_prompt,
            deadline: self.budget.deadline(),
        };
        let completed = self.run_device_flow(session, &plan)?;
        if self.budget.remaining().is_none() {
            return Err(LifecycleFailure::BudgetExceeded);
        }
        let checked_at = wall_now(self.runtime.wall)?;
        decide_publication(&completed.metadata, TimeEvidence::at(checked_at))
            .map_err(LifecycleFailure::Policy)?;
        self.runtime
            .witnesses
            .mark(completed.generation, self.runtime.clock.now());
        events::token_stored(completed.generation, "device_flow");
        Ok(released(completed.credential, &completed.metadata))
    }

    /// Runs exactly one device authorization through the held session.
    fn run_device_flow<St>(
        &self,
        session: &St,
        plan: &FlowPlan<'_>,
    ) -> Result<CompletedDeviceFlow, LifecycleFailure<St::Error, A::Error>>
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
        complete_device_flow(&device_runtime, &login, plan.present_prompt).map_err(|error| {
            map_device_flow_failure(error, self.runtime.cancellation.is_cancelled())
        })
    }
}
