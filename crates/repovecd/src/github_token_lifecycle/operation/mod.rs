//! One serialized GitHub credential-lifecycle invocation.
//!
//! The operation holds an exclusive `CredentialSession` lease for its whole
//! run, evaluates the pure policy once per step, and performs at most one
//! refresh and one fallback device authorization. It never releases a
//! credential the policy refuses, and it never retries a refresh exchange whose
//! outcome is uncertain: the durable `Refreshing` intent makes that require a
//! fresh login instead.

mod classify;
mod commit;
mod device;
mod invalidate;
mod recovery;
mod rejection;
mod request;
mod support;

use classify::{Classified, Recovery, RecoveryStep, Step, classify_loaded, is_recovery};
use commit::{require_reauthentication, retire};
use invalidate::should_invalidate_rejection;
pub use rejection::{rejection_unrecorded, report_rejection};
use repovec_core::github_oauth::lifecycle::{
    CredentialStatus,
    LifecycleDecision,
    LifecycleObservation,
    ValidationEvidence,
    Witness,
    decide_lifecycle,
};
pub use request::{EnsureMode, IssuedUserToken, LifecycleRequest, LifecycleRuntime};
pub(super) use support::{
    Candidate,
    Retirement,
    StepLimits,
    check_cancel,
    legacy_candidate,
    wall_now,
};
use support::{evidence_for, ready_state, record_loaded, released, witness_for};
use tracing::info_span;

use super::{
    budget::{NON_INTERACTIVE_BUDGET, OperationBudget},
    events,
    failure::{ConfigurationError, LifecycleFailure},
    session::{
        CommittedCredential,
        CredentialHttp,
        CredentialSession,
        HttpError,
        ValidationOutcome,
    },
};
use crate::github_device_flow::{DeviceFlowApi, DeviceLoginPrompt, Sleeper};

/// One invocation's adapters, request, mode, and budget.
struct Invocation<'r, 'a, H, A, S> {
    /// Injected adapters.
    runtime: &'r LifecycleRuntime<'a, H, A, S>,
    /// Request naming the client and scopes.
    request: &'r LifecycleRequest,
    /// Prompting permission.
    mode: &'r EnsureMode<'a>,
    /// Remaining operation budget.
    budget: OperationBudget<'a>,
    /// Fixed step limits.
    limits: StepLimits,
}

impl<'r, 'a, H, A, S> Invocation<'r, 'a, H, A, S>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Creates an invocation with a fresh budget.
    fn new(
        runtime: &'r LifecycleRuntime<'a, H, A, S>,
        request: &'r LifecycleRequest,
        mode: &'r EnsureMode<'a>,
    ) -> Self {
        Self {
            runtime,
            request,
            mode,
            budget: OperationBudget::new(runtime.clock, NON_INTERACTIVE_BUDGET),
            limits: StepLimits::defaults(),
        }
    }

    /// Runs the fixed order of checks for one invocation.
    fn ensure<St>(
        &mut self,
        session: &St,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        check_cancel(self.runtime.cancellation)?;
        let loaded = session.load().map_err(LifecycleFailure::Storage)?;
        record_loaded(&loaded);
        let candidate = match classify_loaded(self.runtime, &loaded, self.mode.prompting())? {
            Classified::Ready(candidate) => candidate,
            Classified::Recovery(recovery) => {
                return self.recover(session, &recovery, LifecycleDecision::BeginDeviceFlow);
            }
            Classified::Reauthenticate(recovery) => {
                require_reauthentication(session, &recovery, "reauthentication_required")?;
                return Err(LifecycleFailure::ReauthenticationRequired);
            }
        };
        let now = wall_now(self.runtime.wall)?;
        let witness = witness_for(self.runtime, &candidate.metadata);
        let time = evidence_for(self.runtime, &candidate.metadata, now);
        let decision = decide_lifecycle(
            &ready_state(&candidate.metadata, witness),
            &LifecycleObservation {
                time,
                validation: ValidationEvidence::NotAttempted,
                prompting: self.mode.prompting(),
            },
        );
        self.act_on_decision(
            session,
            candidate,
            Step {
                decision,
                evidence: ValidationEvidence::NotAttempted,
                time,
            },
        )
    }

    /// Performs the action the initial decision selected.
    fn act_on_decision<St>(
        &mut self,
        session: &St,
        candidate: Candidate,
        step: Step,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        if is_recovery(step.decision) && candidate.metadata.access_usable(step.time) == Ok(false) {
            events::token_expired(candidate.metadata.generation, "known_deadline");
        }
        match step.decision {
            LifecycleDecision::Use => self.release(session, candidate),
            LifecycleDecision::Validate => self.validate(session, candidate),
            decision => self.act_on_recovery(
                session,
                RecoveryStep {
                    candidate,
                    decision,
                    retire_reason: "reauthentication_required",
                },
            ),
        }
    }

    /// Performs the recovery-or-terminal branches both decision points share.
    fn act_on_recovery<St>(
        &mut self,
        session: &St,
        step: RecoveryStep,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let RecoveryStep {
            candidate,
            decision,
            retire_reason,
        } = step;
        match decision {
            LifecycleDecision::Refresh => self.refresh(session, &candidate),
            LifecycleDecision::BeginDeviceFlow => self.recover(
                session,
                &Recovery {
                    retirement: Some(candidate.retirement()),
                    generation: Some(candidate.metadata.generation),
                },
                LifecycleDecision::BeginDeviceFlow,
            ),
            LifecycleDecision::ReauthenticationRequired => {
                retire(session, Some(&candidate.retirement()), retire_reason)?;
                Err(LifecycleFailure::ReauthenticationRequired)
            }
            LifecycleDecision::Retryable => Err(LifecycleFailure::Retryable),
            LifecycleDecision::FailClosed(error) => Err(LifecycleFailure::Policy(error)),
            // `Use` is dispatched by both callers before this helper, and a
            // repeated `Validate` after a validation would make no progress.
            // Treating both as retryable keeps this helper total.
            LifecycleDecision::Use | LifecycleDecision::Validate => {
                Err(LifecycleFailure::Retryable)
            }
        }
    }

    /// Runs one live identity validation, then releases or recovers.
    fn validate<St>(
        &mut self,
        session: &St,
        candidate: Candidate,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        check_cancel(self.runtime.cancellation)?;
        let timeout = self
            .budget
            .step_limit(self.limits.validate)
            .ok_or(LifecycleFailure::BudgetExceeded)?;
        let evidence = match self
            .runtime
            .http
            .validate(&candidate.credential.access_token, timeout)
        {
            Ok(ValidationOutcome::Accepted) => {
                events::validation_accepted(candidate.metadata.generation);
                ValidationEvidence::Accepted
            }
            Ok(ValidationOutcome::Rejected) => ValidationEvidence::Rejected,
            Err(HttpError::Configuration { reason }) => {
                return Err(LifecycleFailure::Configuration(
                    ConfigurationError::Request { reason },
                ));
            }
            Err(HttpError::Uncertain) => {
                events::validation_uncertain("uncertain_transport");
                return Err(LifecycleFailure::Retryable);
            }
        };
        if evidence == ValidationEvidence::Accepted {
            self.runtime
                .witnesses
                .mark(candidate.metadata.generation, self.runtime.clock.now());
        } else {
            self.runtime.witnesses.clear(candidate.metadata.generation);
        }
        let now = wall_now(self.runtime.wall)?;
        let time = evidence_for(self.runtime, &candidate.metadata, now);
        let decision = decide_lifecycle(
            &ready_state(&candidate.metadata, Witness::Unwitnessed),
            &LifecycleObservation {
                time,
                validation: evidence,
                prompting: self.mode.prompting(),
            },
        );
        self.act_on_validated(
            session,
            candidate,
            Step {
                decision,
                evidence,
                time,
            },
        )
    }

    /// Performs the action the post-validation decision selected.
    fn act_on_validated<St>(
        &mut self,
        session: &St,
        mut candidate: Candidate,
        step: Step,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        if step.evidence == ValidationEvidence::Rejected {
            events::token_rejected(candidate.metadata.generation);
        }
        if step.evidence == ValidationEvidence::Accepted
            && candidate.metadata.access_usable(step.time) == Ok(false)
        {
            events::token_expired(
                candidate.metadata.generation,
                "deadline_reached_during_validation",
            );
        }
        // Without a client identifier recovery cannot commit its retirement
        // intent, so rotate the generation to invalidate other witnesses.
        if should_invalidate_rejection(&step, self.request.client_id.is_some()) {
            self.invalidate_rejected_generation(session, &mut candidate)?;
        }
        match step.decision {
            LifecycleDecision::Use => self.release(session, candidate),
            decision => self.act_on_recovery(
                session,
                RecoveryStep {
                    candidate,
                    decision,
                    retire_reason: "validation_rejected",
                },
            ),
        }
    }

    /// Releases a candidate, migrating a legacy record first.
    fn release<St>(
        &self,
        session: &St,
        candidate: Candidate,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        if candidate.legacy {
            let now = wall_now(self.runtime.wall)?;
            let metadata = candidate.metadata.clone().with_observed_at(now);
            session
                .commit(&CommittedCredential {
                    status: CredentialStatus::Ready,
                    credential: candidate.credential.clone(),
                    metadata: metadata.clone(),
                })
                .map_err(LifecycleFailure::Storage)?;
            self.runtime
                .witnesses
                .mark(metadata.generation, self.runtime.clock.now());
            events::token_stored(metadata.generation, "migrated");
            return Ok(released(candidate.credential, &metadata));
        }
        Ok(released(candidate.credential, &candidate.metadata))
    }
}

/// Obtains a usable stored user credential, or a typed failure.
///
/// The checks run in the plan's fixed order: recorded clock evidence and known
/// deadlines before any request, one live validation for an unwitnessed
/// candidate, then recovery by refresh or one device authorization. No step
/// loops back, so an invocation performs at most one refresh and one device
/// flow.
///
/// # Errors
///
/// Returns [`LifecycleFailure`] naming the category: reauthentication required,
/// retryable, storage, policy, terminal login, configuration, cancelled, or
/// budget-exceeded.
pub fn ensure_usable_token<H, A, S, St>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    session: &St,
    request: &LifecycleRequest,
    mode: &EnsureMode<'_>,
) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
    St: CredentialSession,
{
    let span = info_span!("github_token_lifecycle.ensure");
    let _entered = span.enter();
    let mut invocation = Invocation::new(runtime, request, mode);
    invocation.ensure(session)
}

/// Preserves a corrupt record and runs one explicit recovery login.
///
/// The encrypted credential is renamed to an exclusive sibling backup and the
/// directory is synced before any device authorization starts. If the file
/// cannot be preserved, recovery fails without starting a login.
///
/// # Errors
///
/// Returns a storage failure when the corrupt record cannot be preserved, and
/// the same failures as [`ensure_usable_token`] for the device flow.
pub fn recover_credential<H, A, S, St>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    session: &St,
    request: &LifecycleRequest,
    present_prompt: &dyn Fn(&DeviceLoginPrompt),
) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
    St: CredentialSession,
{
    session
        .preserve_corrupt()
        .map_err(LifecycleFailure::Storage)?;
    let mode = EnsureMode::Interactive(present_prompt);
    let mut invocation = Invocation::new(runtime, request, &mode);
    invocation.recover(
        session,
        &Recovery {
            retirement: None,
            generation: None,
        },
        LifecycleDecision::BeginDeviceFlow,
    )
}
