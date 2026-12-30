//! The single refresh exchange and publication of its replacement pair.
//!
//! An uncertain or rejected exchange never retries: the durable `Refreshing`
//! intent makes a later invocation recover through a fresh login instead.

use std::time::Instant;

use repovec_core::github_oauth::{
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialMetadata,
        CredentialStatus,
        RefreshToken,
        UnixSeconds,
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
    released,
    support::publication_check,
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
}

/// The stored pair and generation a failed refresh must retire.
struct RefreshFailure {
    /// Pair and metadata to retire on failure.
    retirement: Retirement,
    /// Generation of the pair being refreshed.
    generation: CredentialGeneration,
}

/// Everything a successful refresh outcome needs to publish its replacement.
struct RefreshContext {
    /// Stored pair and generation to retire on failure.
    failure: RefreshFailure,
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
        let setup = match Self::refresh_setup(candidate) {
            Ok(setup) => setup,
            Err(recovery) => {
                let decision = prompt_or_reauth(self.mode.prompting());
                return self.recover(session, &recovery, decision);
            }
        };
        let client_id = self
            .request
            .client_id
            .clone()
            .ok_or(LifecycleFailure::Configuration(
                ConfigurationError::ClientNotConfigured,
            ))?;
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
        if let Err(error) =
            self.commit_status(session, CredentialStatus::Refreshing, &setup.retirement)
        {
            if !matches!(error, LifecycleFailure::Cancelled) {
                events::refresh_failed(setup.generation, "intent_commit_failed");
            }
            return Err(error);
        }
        // A cancellation observed during the durable intent commit stops
        // before the read-only exchange; the durable `Refreshing` state forces
        // recovery instead of replaying a possibly consumed pair.
        check_cancel(self.runtime.cancellation)?;
        // The intent commit consumed budget. If too little remains to start
        // the request, leave the durable `Refreshing` intent and send nothing;
        // a later invocation recovers through a fresh login instead of
        // replaying the exchange, and no storage step starts past the deadline.
        let Some(timeout) = self.budget.step_limit(self.limits.refresh) else {
            events::refresh_failed(setup.generation, "budget_exceeded");
            check_cancel(self.runtime.cancellation)?;
            return Err(LifecycleFailure::BudgetExceeded);
        };
        check_cancel(self.runtime.cancellation)?;
        events::refresh_started(setup.generation);
        let outcome = self
            .runtime
            .http
            .refresh(&client_id, &setup.refresh_token, timeout);
        check_cancel(self.runtime.cancellation)?;
        let context = RefreshContext {
            failure: RefreshFailure {
                retirement: setup.retirement,
                generation: setup.generation,
            },
            issued_at,
            started,
            replacement_generation,
        };
        self.act_on_refresh(session, context, outcome)
    }

    /// Returns the refresh inputs, or the recovery action when refresh is
    /// impossible.
    fn refresh_setup(candidate: &Candidate) -> Result<RefreshSetup, Box<Recovery>> {
        let generation = candidate.metadata.generation;
        let retirement = candidate.retirement();
        let Some(refresh_token) = candidate.credential.refresh_token.clone() else {
            return Err(Box::new(Recovery {
                retirement: Some(retirement),
                generation: Some(generation),
            }));
        };
        Ok(RefreshSetup {
            refresh_token,
            retirement,
            generation,
        })
    }

    /// Acts on the single refresh exchange's outcome.
    fn act_on_refresh<St>(
        &mut self,
        session: &St,
        context: RefreshContext,
        outcome: Result<RefreshOutcome, HttpError>,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        match outcome {
            Ok(RefreshOutcome::Refreshed(credential)) => {
                self.publish_refreshed(session, &context, credential)
            }
            Ok(RefreshOutcome::Rejected) => self.reject_refresh(session, context.failure),
            Err(HttpError::Configuration { reason }) => {
                self.reject_configuration(session, &context.failure, reason)
            }
            Err(HttpError::Uncertain) => self.retire_uncertain_refresh(session, &context.failure),
        }
    }

    /// Publishes a replacement pair returned by the refresh exchange.
    fn publish_refreshed<St>(
        &self,
        session: &St,
        context: &RefreshContext,
        credential: IssuedCredential,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        self.publish(
            session,
            Replacement {
                credential,
                issued_at: context.issued_at,
                started: context.started,
                generation: context.replacement_generation,
            },
        )
    }

    /// Recovers from an explicit refresh rejection.
    fn reject_refresh<St>(
        &mut self,
        session: &St,
        failure: RefreshFailure,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        events::refresh_failed(failure.generation, "refresh_rejected");
        let decision = prompt_or_reauth(self.mode.prompting());
        self.recover(
            session,
            &Recovery {
                retirement: Some(failure.retirement),
                generation: Some(failure.generation),
            },
            decision,
        )
    }

    /// Clears the intent when the HTTP port rejects the request configuration.
    ///
    /// The port contract promises a configuration rejection happens before any
    /// exchange, so the pair is still refreshable.
    fn reject_configuration<St>(
        &mut self,
        session: &St,
        failure: &RefreshFailure,
        reason: &'static str,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        events::refresh_failed(failure.generation, "configuration");
        self.commit_status(session, CredentialStatus::Ready, &failure.retirement)?;
        check_cancel(self.runtime.cancellation)?;
        Err(LifecycleFailure::Configuration(
            ConfigurationError::Request { reason },
        ))
    }

    /// Retires a pair whose refresh outcome is uncertain.
    fn retire_uncertain_refresh<St>(
        &mut self,
        session: &St,
        failure: &RefreshFailure,
    ) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
    where
        St: CredentialSession,
    {
        events::refresh_failed(failure.generation, "refresh_uncertain");
        self.retire(session, Some(&failure.retirement), "refresh_uncertain")?;
        check_cancel(self.runtime.cancellation)?;
        Err(LifecycleFailure::ReauthenticationRequired)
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
        let _checked_before = publication_check::<St::Error, A::Error>(
            &metadata,
            replacement.started,
            self.runtime.wall,
            self.runtime.clock,
        )?;
        match self.commit_record(
            session,
            &CommittedCredential {
                status: CredentialStatus::Ready,
                credential: replacement.credential.clone(),
                metadata: metadata.clone(),
            },
        ) {
            Ok(()) => {}
            Err(error @ LifecycleFailure::Storage(_)) => {
                events::refresh_failed(replacement.generation, "replacement_commit_failed");
                return Err(error);
            }
            Err(error) => return Err(error),
        }
        // Recheck cancellation and both deadlines after durable persistence so
        // a pair that expired during encryption or write is never released or
        // announced as a success, even though the complete record is durable.
        check_cancel(self.runtime.cancellation)?;
        if self.budget.remaining().is_none() {
            return Err(LifecycleFailure::BudgetExceeded);
        }
        let _checked_after = publication_check::<St::Error, A::Error>(
            &metadata,
            replacement.started,
            self.runtime.wall,
            self.runtime.clock,
        )?;
        self.runtime
            .witnesses
            .mark(replacement.generation, replacement.started)
            .map_err(|error| LifecycleFailure::Configuration(ConfigurationError::Witness(error)))?;
        events::refresh_succeeded(replacement.generation);
        events::token_stored(replacement.generation, "refreshed");
        Ok(released(replacement.credential, &metadata))
    }
}
