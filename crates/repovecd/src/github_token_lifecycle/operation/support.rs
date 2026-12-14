//! Shared helpers for the lifecycle operation and its recovery paths.

use std::time::Duration;

use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        LifecycleState,
        TimeEvidence,
        UnixSeconds,
        WallClock,
        Witness,
    },
};

use super::{
    super::{
        events,
        failure::{ConfigurationError, LifecycleFailure},
        session::{Cancellation, LoadedCredential},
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
    let generation = runtime
        .generations
        .next_generation()
        .map_err(|error| LifecycleFailure::Configuration(ConfigurationError::Generation(error)))?;
    let issued_at = runtime
        .wall
        .now()
        .map_err(|error| LifecycleFailure::Configuration(ConfigurationError::Clock(error)))?;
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

/// Returns the witness this process holds for the metadata's generation.
pub(super) fn witness_for<H, A, S>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    metadata: &CredentialMetadata,
) -> Witness {
    if runtime
        .witnesses
        .witnessed_at(metadata.generation)
        .is_some()
    {
        Witness::Witnessed
    } else {
        Witness::Unwitnessed
    }
}

/// Builds the time evidence for one decision, including the monotonic bound
/// when this process witnessed the generation.
pub(super) fn evidence_for<H, A, S>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    metadata: &CredentialMetadata,
    now: UnixSeconds,
) -> TimeEvidence {
    let elapsed = runtime
        .witnesses
        .witnessed_at(metadata.generation)
        .map(|start| runtime.clock.now().saturating_duration_since(start));
    TimeEvidence {
        now,
        elapsed_since_issue: elapsed,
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
    wall.now()
        .map_err(|error| LifecycleFailure::Configuration(ConfigurationError::Clock(error)))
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
