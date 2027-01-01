//! Shared helpers for the lifecycle operation and its recovery paths.
//!
//! They check publication freshness, witness marking, and clock evidence.

use std::time::{Duration, Instant};

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    lifecycle::{
        ClockError,
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        GenerationError,
        LifecycleState,
        TimeEvidence,
        UnixSeconds,
        ValidationEvidence,
        WallClock,
        Witness,
        decide_publication,
    },
};

use super::{
    super::{
        events,
        failure::{ConfigurationError, LifecycleFailure},
        session::{Cancellation, LoadedCredential},
        witness::WitnessRegistryError,
    },
    request::{IssuedUserToken, LifecycleRuntime},
};
use crate::github_device_flow::DeviceFlowApi;

/// Fixed step limits, each capped by the remaining operation budget.
pub(crate) struct StepLimits {
    /// Identity validation request.
    pub(super) validate: Duration,
    /// One refresh exchange.
    pub(super) refresh: Duration,
}

impl StepLimits {
    /// The documented fixed limits for one invocation.
    pub(super) const fn defaults() -> Self {
        Self {
            validate: Duration::from_secs(30),
            refresh: Duration::from_secs(30),
        }
    }
}

/// The pair and metadata a retirement commit preserves.
pub(crate) struct Retirement {
    /// Secrets kept behind a status that forbids release.
    pub(super) credential: IssuedCredential,
    /// Metadata of the record being retired.
    pub(super) metadata: CredentialMetadata,
}

/// A candidate credential the policy may release.
pub(crate) struct Candidate {
    /// Secrets from the record or the legacy bearer.
    pub(super) credential: IssuedCredential,
    /// Metadata, provisional for a legacy record.
    pub(super) metadata: CredentialMetadata,
    /// Whether the record must be migrated before release.
    pub(super) legacy: bool,
}

impl Candidate {
    /// Returns the retirement value that preserves this pair.
    pub(super) fn retirement(&self) -> Retirement {
        Retirement {
            credential: self.credential.clone(),
            metadata: self.metadata.clone(),
        }
    }
}

/// Builds a provisional candidate for a legacy bare bearer.
pub(crate) fn legacy_candidate<H, A, S, StoreError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    token: &AccessToken,
) -> Result<Candidate, LifecycleFailure<StoreError, A::Error>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    A: DeviceFlowApi,
{
    let generation = configuration_failure(runtime.generations.next_generation())?;
    let issued_at = configuration_failure(runtime.wall.now())?;
    Ok(Candidate {
        credential: IssuedCredential {
            access_token: token.clone(),
            refresh_token: None,
            lifetime: CredentialLifetime::default(),
        },
        metadata: CredentialMetadata::new(
            generation,
            issued_at,
            CredentialLifetime::default(),
            false,
        ),
        legacy: true,
    })
}

/// Adapter failures that map to a configuration failure.
trait IntoConfigurationError {
    /// Converts the adapter failure into its configuration variant.
    fn into_configuration_error(self) -> ConfigurationError;
}

impl IntoConfigurationError for ClockError {
    fn into_configuration_error(self) -> ConfigurationError { ConfigurationError::Clock(self) }
}

impl IntoConfigurationError for GenerationError {
    fn into_configuration_error(self) -> ConfigurationError { ConfigurationError::Generation(self) }
}

impl IntoConfigurationError for WitnessRegistryError {
    fn into_configuration_error(self) -> ConfigurationError { ConfigurationError::Witness(self) }
}

/// Maps an adapter failure to a configuration failure.
fn configuration_failure<StoreError, OAuthError, E, T>(
    outcome: Result<T, E>,
) -> Result<T, LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
    E: IntoConfigurationError,
{
    outcome.map_err(|error| LifecycleFailure::Configuration(error.into_configuration_error()))
}

/// Returns the witness this process holds for the metadata's generation.
pub(super) fn witness_for<H, A, S, StoreError, OAuthError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    metadata: &CredentialMetadata,
) -> Result<Witness, LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    let witnessed = configuration_failure(runtime.witnesses.witnessed_at(metadata.generation))?;
    Ok(if witnessed.is_some() {
        Witness::Witnessed
    } else {
        Witness::Unwitnessed
    })
}

/// Builds the time evidence for one decision, including the monotonic bound
/// when this process witnessed the generation.
pub(super) fn evidence_for<H, A, S, StoreError, OAuthError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    metadata: &CredentialMetadata,
    now: UnixSeconds,
) -> Result<TimeEvidence, LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    let elapsed = configuration_failure(
        runtime
            .witnesses
            .elapsed_since_issue(metadata.generation, runtime.clock.now()),
    )?;
    Ok(TimeEvidence {
        now,
        elapsed_since_issue: elapsed,
    })
}

/// Returns the wall-clock age since issuance, clamped at zero.
pub(super) fn observed_age(metadata: &CredentialMetadata, now: UnixSeconds) -> Duration {
    let seconds = now.get().saturating_sub(metadata.issued_at.get()).max(0);
    Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
}

/// Marks a witness carrying the wall age accumulated since issuance.
pub(super) fn mark_current_witness<H, A, S, StoreError, OAuthError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    metadata: &CredentialMetadata,
    now: UnixSeconds,
) -> Result<(), LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    configuration_failure(runtime.witnesses.mark_with_age(
        metadata.generation,
        runtime.clock.now(),
        observed_age(metadata, now),
    ))
}

/// Records a validation outcome as a witness for the metadata's generation.
///
/// The age accumulated from issuance to the witness mark is carried into the
/// witness, so later decisions keep measuring elapsed time from issuance even
/// if the wall clock moves backwards.
pub(super) fn record_validation_witness<H, A, S, StoreError, OAuthError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    metadata: &CredentialMetadata,
    evidence: ValidationEvidence,
    now: UnixSeconds,
) -> Result<(), LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    if evidence == ValidationEvidence::Accepted {
        mark_current_witness(runtime, metadata, now)
    } else {
        configuration_failure(runtime.witnesses.clear(metadata.generation))
    }
}

/// Builds a ready policy state.
pub(super) fn ready_state(metadata: &CredentialMetadata, witness: Witness) -> LifecycleState {
    LifecycleState::Ready {
        metadata: metadata.clone(),
        witness,
    }
}

/// Returns the generation the loaded record names, when it names one.
pub(super) const fn loaded_generation(loaded: &LoadedCredential) -> Option<CredentialGeneration> {
    match loaded {
        LoadedCredential::Versioned { metadata, .. } => Some(metadata.generation),
        LoadedCredential::Legacy(_) | LoadedCredential::Missing => None,
    }
}

/// Builds the released credential value.
pub(super) fn released(
    credential: IssuedCredential,
    metadata: &CredentialMetadata,
) -> IssuedUserToken {
    IssuedUserToken {
        token: credential.access_token,
        generation: metadata.generation,
    }
}

/// Reads the wall clock, mapping an unusable clock to configuration failure.
pub(crate) fn wall_now<StoreError, OAuthError>(
    wall: &dyn WallClock,
) -> Result<UnixSeconds, LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    configuration_failure(wall.now())
}

/// Checks both publication deadlines against fresh wall and monotonic time.
///
/// The caller uses this before committing a replacement and again after the
/// durable commit, so a replacement that expires during storage work is never
/// released or announced as success.
///
/// # Errors
///
/// Returns `Clock` configuration failure when the wall clock is unusable, and
/// `Policy` for inconsistent time or an already-expired replacement.
pub(super) fn publication_check<StoreError, OAuthError>(
    metadata: &CredentialMetadata,
    started: Instant,
    wall: &dyn WallClock,
    clock: &dyn MonotonicClock,
) -> Result<UnixSeconds, LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    let checked_at = wall_now(wall)?;
    let elapsed = clock.now().saturating_duration_since(started);
    decide_publication(
        metadata,
        TimeEvidence {
            now: checked_at,
            elapsed_since_issue: Some(elapsed),
        },
    )
    .map_err(LifecycleFailure::Policy)?;
    Ok(checked_at)
}

/// Fails with `Cancelled` when the caller's signal has fired.
pub(crate) fn check_cancel<StoreError, OAuthError>(
    cancellation: &dyn Cancellation,
) -> Result<(), LifecycleFailure<StoreError, OAuthError>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    if cancellation.is_cancelled() {
        return Err(LifecycleFailure::Cancelled);
    }
    Ok(())
}

/// Emits `token_loaded` for a versioned record.
pub(super) fn record_loaded(loaded: &LoadedCredential) {
    if let LoadedCredential::Versioned {
        status, metadata, ..
    } = loaded
    {
        let slug = match status {
            CredentialStatus::Ready => "ready",
            CredentialStatus::Refreshing => "refreshing",
            CredentialStatus::NeedsDeviceFlow => "needs_device_flow",
        };
        events::token_loaded(metadata.generation, slug);
    }
}
