//! Classification of a loaded record into a policy candidate or recovery.
//!
//! Missing, legacy, retired, and refreshing records map to explicit actions.

use repovec_core::github_oauth::lifecycle::{
    CredentialGeneration,
    CredentialStatus,
    LifecycleDecision,
    LifecycleObservation,
    LifecycleState,
    Prompting,
    TimeEvidence,
    UnixSeconds,
    ValidationEvidence,
    decide_lifecycle,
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
    /// A record the policy sends through one device authorization.
    Recovery(Recovery),
    /// A record the policy retires because a fresh login is required.
    Reauthenticate(Recovery),
    /// Recovery needs an OAuth client identifier that is not configured.
    Configuration,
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
///
/// A `Ready` record becomes a candidate the policy may release. A record with
/// no credential, or one durably marked `Refreshing` or `NeedsDeviceFlow`, is
/// classified by [`decide_lifecycle`]: core decides whether prompting starts
/// one device authorization or the run must require a fresh login, so the
/// adapter holds no prompting policy of its own.
pub(super) fn classify_loaded<H, A, S, StoreError>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    loaded: &LoadedCredential,
    prompting: Prompting,
    client_configured: bool,
) -> Result<Classified, LifecycleFailure<StoreError, A::Error>>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    A: DeviceFlowApi,
{
    let recovery = match loaded {
        LoadedCredential::Missing => {
            return Ok(classify_recovery(
                Recovery {
                    retirement: None,
                    generation: None,
                },
                &LifecycleState::Empty,
                prompting,
                client_configured,
            ));
        }
        LoadedCredential::Legacy(token) => {
            return Ok(Classified::Ready(legacy_candidate(runtime, token)?));
        }
        LoadedCredential::Versioned {
            status: CredentialStatus::Ready,
            credential,
            metadata,
        } => {
            return Ok(Classified::Ready(Candidate {
                credential: credential.clone(),
                metadata: metadata.clone(),
                legacy: false,
            }));
        }
        LoadedCredential::Versioned {
            status,
            credential,
            metadata,
        } => (
            // Only a `Refreshing` record retires a stored pair; a
            // `NeedsDeviceFlow` record has nothing fresh to retire.
            matches!(status, CredentialStatus::Refreshing).then(|| Retirement {
                credential: credential.clone(),
                metadata: metadata.clone(),
            }),
            Some(metadata.generation),
            *status,
        ),
    };
    let (retirement, generation, status) = recovery;
    let state = LifecycleState::from_status(status, None).unwrap_or(LifecycleState::Empty);
    Ok(classify_recovery(
        Recovery {
            retirement,
            generation,
        },
        &state,
        prompting,
        client_configured,
    ))
}

/// Lets core choose between one device authorization and a required login.
///
/// The observation carries no clock evidence: these states are durably
/// unreleasable, so only the prompting permission can change the decision.
fn classify_recovery(
    recovery: Recovery,
    state: &LifecycleState,
    prompting: Prompting,
    client_configured: bool,
) -> Classified {
    let observation = LifecycleObservation {
        time: TimeEvidence {
            now: UnixSeconds::new(0),
            elapsed_since_issue: None,
        },
        validation: ValidationEvidence::NotAttempted,
        prompting,
        client_configured,
    };
    match decide_lifecycle(state, &observation) {
        LifecycleDecision::BeginDeviceFlow => Classified::Recovery(recovery),
        LifecycleDecision::ConfigurationRequired => Classified::Configuration,
        // `ReauthenticationRequired`, and any decision that cannot arise from
        // `Empty`/`Refreshing`/`NeedsDeviceFlow`, require a fresh login.
        _ => Classified::Reauthenticate(recovery),
    }
}

/// Returns whether a decision starts recovery instead of releasing.
pub(super) const fn is_recovery(decision: LifecycleDecision) -> bool {
    matches!(
        decision,
        LifecycleDecision::Refresh
            | LifecycleDecision::BeginDeviceFlow
            | LifecycleDecision::ReauthenticationRequired
            | LifecycleDecision::ConfigurationRequired
    )
}
