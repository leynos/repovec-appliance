//! Public entry points for one lifecycle invocation.
//!
//! These thin wrappers construct an invocation with the caller's injected
//! runtime, session, request, and prompting mode and run it under one span.
//! The stored-store wrappers accept a held production lease and wrap it in a
//! crate-private session, so no public store type implements the token-bearing
//! load port.

use repovec_core::github_oauth::lifecycle::{
    LifecycleObservation,
    LifecycleState,
    Prompting,
    TimeEvidence,
    UnixSeconds,
    ValidationEvidence,
    decide_lifecycle,
};
use tracing::info_span;

use super::{
    super::{
        failure::LifecycleFailure,
        session::{CredentialHttp, CredentialSession},
    },
    EnsureMode,
    Invocation,
    IssuedUserToken,
    LifecycleRequest,
    LifecycleRuntime,
    Recovery,
};
use crate::{
    github_device_flow::{DeviceFlowApi, DeviceLoginPrompt, Sleeper},
    github_token_store::{CredentialEncryptor, CredentialLease, LeaseSession, TokenStoreError},
};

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
pub fn run_credential_lifecycle<H, A, S, St>(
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

/// Obtains a usable stored user credential from a held production lease.
///
/// This is the supported stored-credential entry point: [`CredentialLease`]
/// itself exposes no token-returning load method, so consumers cannot bypass
/// the lifecycle policy.
///
/// # Errors
///
/// Returns the same failures as [`run_credential_lifecycle`].
pub fn run_stored_credential_lifecycle<E, H, A, S>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    lease: &CredentialLease<'_, E>,
    request: &LifecycleRequest,
    mode: &EnsureMode<'_>,
) -> Result<IssuedUserToken, LifecycleFailure<TokenStoreError<E::Error>, A::Error>>
where
    E: CredentialEncryptor + Send + Sync + 'static,
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    let session = LeaseSession::new(lease);
    run_credential_lifecycle(runtime, &session, request, mode)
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
/// the same failures as [`run_credential_lifecycle`] for the device flow.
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
    let mode = EnsureMode::Interactive(present_prompt);
    let mut invocation = Invocation::new(runtime, request, &mode);
    invocation.preserve_corrupt(session)?;
    let decision = decide_lifecycle(
        &LifecycleState::Empty,
        &LifecycleObservation {
            time: TimeEvidence {
                now: UnixSeconds::new(0),
                elapsed_since_issue: None,
            },
            validation: ValidationEvidence::NotAttempted,
            prompting: Prompting::Interactive,
            client_configured: request.client_id.is_some(),
        },
    );
    invocation.recover(
        session,
        &Recovery {
            retirement: None,
            generation: None,
        },
        decision,
    )
}

/// Preserves a corrupt stored record and runs one explicit recovery login from
/// a held production lease.
///
/// # Errors
///
/// Returns the same failures as [`recover_credential`].
pub fn recover_stored_credential<'session, 'store, E, H, A, S>(
    runtime: &LifecycleRuntime<'_, H, A, S>,
    lease: &'session CredentialLease<'store, E>,
    request: &LifecycleRequest,
    present_prompt: &dyn Fn(&DeviceLoginPrompt),
) -> Result<IssuedUserToken, LifecycleFailure<TokenStoreError<E::Error>, A::Error>>
where
    E: CredentialEncryptor + Send + Sync + 'static,
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    let session = LeaseSession::new(lease);
    recover_credential(runtime, &session, request, present_prompt)
}
