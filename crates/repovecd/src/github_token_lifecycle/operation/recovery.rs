//! The single refresh exchange and publication of its replacement pair.
//!
//! An uncertain or rejected exchange never retries: the durable `Refreshing`
//! intent makes a later invocation recover through a fresh login instead.

use std::time::Instant;

use repovec_core::github_oauth::{
    ClientId,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialMetadata,
        CredentialStatus,
        RefreshToken,
        TimeEvidence,
        UnixSeconds,
        decide_publication,
        prompt_or_reauth,
    },
};

use super::{
    super::{
        events,
        failure::{ConfigurationError, LifecycleFailure},
        session::{
            CommittedCredential,
            CredentialHttp,
            CredentialSession,
            HttpError,
            RefreshOutcome,
        },
    },
    Candidate,
    Invocation,
    IssuedUserToken,
    Recovery,
    Retirement,
    check_cancel,
    commit::{commit_status, retire},
    released,
    wall_now,
};
use crate::github_device_flow::{DeviceFlowApi, Sleeper};

/// A replacement pair and the bounds captured before its request.
struct Replacement {
    /// Pair returned by GitHub.
    credential: IssuedCredential,
    /// Wall time captured before the request.
    issued_at: UnixSeconds,
    /// Monotonic instant captured before the request.
    started: Instant,
    /// Generation assigned to the replacement.
    generation: CredentialGeneration,
}

/// The inputs one refresh exchange needs, once they are known to exist.
struct RefreshSetup {
    /// Stored refresh credential.
    refresh_token: RefreshToken,
    /// Pair and metadata to retire if the exchange is not usable.
    retirement: Retirement,
    /// Generation of the pair being refreshed.
    generation: CredentialGeneration,
    /// Configured OAuth client identifier.
    client_id: ClientId,
}

/// Why a loaded candidate cannot start a refresh exchange.
enum RefreshBlocker {
    /// The pair needs recovery through the core-selected decision.
    Recovery(Box<Recovery>),
    /// Local configuration is incomplete and the pair stays intact.
    Configuration(ConfigurationError),
}

/// Everything the refresh outcome needs to select its next step.
struct RefreshContext {
    /// The exchange outcome.
    outcome: Result<RefreshOutcome, HttpError>,
    /// Pair and metadata to retire on failure.
    retirement: Retirement,
    /// Generation of the pair being refreshed.
    generation: CredentialGeneration,
    /// Wall time captured before the request.
    issued_at: UnixSeconds,
    /// Monotonic instant captured before the request.
    started: Instant,
    /// Generation assigned to a replacement.
    replacement_generation: CredentialGeneration,
}

impl<H, A, S> Invocation<'_, '_, H, A, S>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    /// Commits the refresh intent, exchanges once, and publishes the result.
    pub(super) fn refresh<St>(
        &mut self,
        session: &St,
        candidate: &Candidate,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        let setup = match self.refresh_setup(candidate) {
            Ok(setup) => setup,
            Err(RefreshBlocker::Recovery(recovery)) => {
                let decision = prompt_or_reauth(self.mode.prompting());
                return self.recover(session, &recovery, decision);
            }
            Err(RefreshBlocker::Configuration(error)) => {
                return Err(LifecycleFailure::Configuration(error));
            }
        };
        check_cancel(self.runtime.cancellation)?;
        // Prepare every local input before durably recording the refresh
        // intent: a budget, clock, or generation failure must leave the record
        // `Ready`, not stranded behind an intent for a request never sent.
        self.budget
            .step_limit(self.limits.refresh)
            .ok_or(LifecycleFailure::BudgetExceeded)?;
        // Capture both clocks before the request so latency cannot extend the
        // replacement's usable lifetime.
        let issued_at = wall_now(self.runtime.wall)?;
        let started = self.runtime.clock.now();
        let replacement_generation =
            self.runtime
                .generations
                .next_generation()
                .map_err(|error| {
                    LifecycleFailure::Configuration(ConfigurationError::Generation(error))
                })?;
        if let Err(error) = commit_status(session, CredentialStatus::Refreshing, &setup.retirement)
        {
            events::refresh_failed(setup.generation, "intent_commit_failed");
            return Err(error);
        }
        // The intent commit consumed budget. If too little remains to start
        // the request, restore `Ready` without sending it. If that restore
        // fails, the durable `Refreshing` intent remains and forces a fresh
        // login instead of replaying the exchange.
        let Some(timeout) = self.budget.step_limit(self.limits.refresh) else {
            events::refresh_failed(setup.generation, "budget_exceeded");
            commit_status(session, CredentialStatus::Ready, &setup.retirement)?;
            return Err(LifecycleFailure::BudgetExceeded);
        };
        events::refresh_started(setup.generation);
        let outcome = self
            .runtime
            .http
            .refresh(&setup.client_id, &setup.refresh_token, timeout);
        let context = RefreshContext {
            outcome,
            retirement: setup.retirement,
            generation: setup.generation,
            issued_at,
            started,
            replacement_generation,
        };
        self.act_on_refresh(session, context)
    }

    /// Returns the refresh inputs, or the recovery action when refresh is
    /// impossible.
    fn refresh_setup(&self, candidate: &Candidate) -> Result<RefreshSetup, RefreshBlocker> {
        let generation = candidate.metadata.generation;
        let retirement = candidate.retirement();
        let Some(refresh_token) = candidate.credential.refresh_token.clone() else {
            return Err(RefreshBlocker::Recovery(Box::new(Recovery {
                retirement: Some(retirement),
                generation: Some(generation),
            })));
        };
        let Some(client_id) = self.request.client_id.clone() else {
            // A missing OAuth client is local configuration, not evidence the
            // refresh credential is unusable. Report it without committing an
            // intent or retiring the pair, so a corrected retry can refresh.
            return Err(RefreshBlocker::Configuration(ConfigurationError::Request {
                reason: "GitHub OAuth client identifier is not configured",
            }));
        };
        Ok(RefreshSetup {
            refresh_token,
            retirement,
            generation,
            client_id,
        })
    }

    /// Acts on the single refresh exchange's outcome.
    fn act_on_refresh<St>(
        &mut self,
        session: &St,
        context: RefreshContext,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        match context.outcome {
            Ok(RefreshOutcome::Refreshed(credential)) => self.publish(
                session,
                Replacement {
                    credential,
                    issued_at: context.issued_at,
                    started: context.started,
                    generation: context.replacement_generation,
                },
            ),
            Ok(RefreshOutcome::Rejected) => {
                events::refresh_failed(context.generation, "refresh_rejected");
                let decision = prompt_or_reauth(self.mode.prompting());
                self.recover(
                    session,
                    &Recovery {
                        retirement: Some(context.retirement),
                        generation: Some(context.generation),
                    },
                    decision,
                )
            }
            Err(HttpError::Configuration { reason }) => {
                // The port contract promises a configuration rejection happens
                // before any exchange, so the pair is still refreshable. Clear
                // the intent before reporting the configuration failure.
                events::refresh_failed(context.generation, "configuration");
                commit_status(session, CredentialStatus::Ready, &context.retirement)?;
                Err(LifecycleFailure::Configuration(
                    ConfigurationError::Request { reason },
                ))
            }
            Err(HttpError::Uncertain) => {
                events::refresh_failed(context.generation, "refresh_uncertain");
                retire(session, Some(&context.retirement), "refresh_uncertain")?;
                Err(LifecycleFailure::ReauthenticationRequired)
            }
        }
    }

    /// Rechecks both deadlines, then commits and publishes a replacement pair.
    fn publish<St>(
        &self,
        session: &St,
        replacement: Replacement,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        if self.budget.remaining().is_none() {
            return Err(LifecycleFailure::BudgetExceeded);
        }
        let metadata = CredentialMetadata::new(
            replacement.generation,
            replacement.issued_at,
            replacement.credential.lifetime,
            replacement.credential.refresh_token.is_some(),
        );
        // Observe time again and recheck both bounds before the durable Ready
        // commit, so a refused replacement never becomes durable Ready.
        let checked_at = wall_now(self.runtime.wall)?;
        let elapsed = self
            .runtime
            .clock
            .now()
            .saturating_duration_since(replacement.started);
        decide_publication(
            &metadata,
            TimeEvidence {
                now: checked_at,
                elapsed_since_issue: Some(elapsed),
            },
        )
        .map_err(LifecycleFailure::Policy)?;
        if let Err(error) = session
            .commit(&CommittedCredential {
                status: CredentialStatus::Ready,
                credential: replacement.credential.clone(),
                metadata: metadata.clone(),
            })
            .map_err(LifecycleFailure::Storage)
        {
            events::refresh_failed(replacement.generation, "replacement_commit_failed");
            return Err(error);
        }
        self.runtime
            .witnesses
            .mark(replacement.generation, replacement.started)
            .map_err(|error| LifecycleFailure::Configuration(ConfigurationError::Witness(error)))?;
        events::refresh_succeeded(replacement.generation);
        events::token_stored(replacement.generation, "refreshed");
        Ok(released(replacement.credential, &metadata))
    }
}
