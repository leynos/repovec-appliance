//! Classification of a loaded record into a policy candidate or recovery.

use repovec_core::github_oauth::lifecycle::{
    CredentialGeneration,
    CredentialStatus,
    LifecycleDecision,
    TimeEvidence,
    ValidationEvidence,
};

use super::{
    super::{failure::LifecycleFailure, session::LoadedCredential},
    Candidate,
    Retirement,
    legacy_candidate,
    request::LifecycleRuntime,
};
use crate::github_device_flow::DeviceFlowApi;

/// What a loaded record asks the invocation to do next.
pub(super) enum Classified {
    /// A candidate the policy may release after its checks.
    Ready(Candidate),
    /// A record that must recover through one device authorization.
    Recovery(Recovery),
}

/// The retirement and generation a recovery path needs.
pub(super) struct Recovery {
    /// Pair and metadata to retire, when a record exists.
    pub(super) retirement: Option<Retirement>,
    /// Generation to quote when the credential must be retired.
    pub(super) generation: Option<CredentialGeneration>,
}

/// One decision's inputs and evidence.
#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    /// Decision the policy selected.
    pub(super) decision: LifecycleDecision,
    /// Validation evidence that produced the decision.
    pub(super) evidence: ValidationEvidence,
    /// Clock evidence used by the decision.
    pub(super) time: TimeEvidence,
}

/// A candidate and the recovery-family decision it must act on.
///
/// Grouping these keeps the shared recovery dispatch to one argument beyond
/// the session, and names the retire reason the evidence path supplies.
pub(super) struct RecoveryStep {
    /// Candidate the decision concerns.
    pub(super) candidate: Candidate,
    /// Recovery-family decision to perform.
    pub(super) decision: LifecycleDecision,
    /// Journal reason recorded when the credential is retired.
    pub(super) retire_reason: &'static str,
}

/// Classifies a loaded record into a candidate or a recovery action.
pub(super) fn classify_loaded<H, A, S, StoreError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    loaded: &LoadedCredential,
) -> Result<Classified, LifecycleFailure<StoreError, A::Error>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    A: DeviceFlowApi,
{
    Ok(match loaded {
        LoadedCredential::Missing => Classified::Recovery(Recovery {
            retirement: None,
            generation: None,
        }),
        LoadedCredential::Legacy(token) => Classified::Ready(legacy_candidate(runtime, token)?),
        LoadedCredential::Versioned {
            status: CredentialStatus::Ready,
            credential,
            metadata,
        } => Classified::Ready(Candidate {
            credential: credential.clone(),
            metadata: metadata.clone(),
            legacy: false,
        }),
        LoadedCredential::Versioned {
            status: CredentialStatus::Refreshing,
            credential,
            metadata,
        } => Classified::Recovery(Recovery {
            retirement: Some(Retirement {
                credential: credential.clone(),
                metadata: metadata.clone(),
            }),
            generation: Some(metadata.generation),
        }),
        LoadedCredential::Versioned {
            status: CredentialStatus::NeedsDeviceFlow,
            metadata,
            ..
        } => Classified::Recovery(Recovery {
            retirement: None,
            generation: Some(metadata.generation),
        }),
    })
}

/// Returns whether a decision starts recovery instead of releasing.
pub(super) const fn is_recovery(decision: LifecycleDecision) -> bool {
    matches!(
        decision,
        LifecycleDecision::Refresh
            | LifecycleDecision::BeginDeviceFlow
            | LifecycleDecision::ReauthenticationRequired
    )
}
