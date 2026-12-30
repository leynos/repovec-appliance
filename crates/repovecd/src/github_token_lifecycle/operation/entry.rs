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
        budget::OperationBudget,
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
    let budget = OperationBudget::new(runtime.clock, super::super::budget::NON_INTERACTIVE_BUDGET);
    let mut invocation = Invocation::with_budget(runtime, request, mode, budget);
    invocation.ensure(session)
}

/// Runs an invocation with an owned `LifecycleInvocation` bundle.
fn run_invocation_with_budget<H, A, S, St>(
    parts: LifecycleInvocation<'_, H, A, S>,
    session: &St,
) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
    St: CredentialSession,
{
    let span = info_span!("github_token_lifecycle.ensure");
    let _entered = span.enter();
    let mut invocation =
        Invocation::with_budget(parts.runtime, parts.request, parts.mode, parts.budget);
    invocation.ensure(session)
}

/// Groups the runtime, request, prompting mode, and caller-owned budget of a
/// lifecycle invocation.
///
/// # Examples
///
/// ```
/// # use repovecd::github_token_lifecycle::{EnsureMode, LifecycleInvocation};
/// # fn example<
/// #     H: repovecd::github_token_lifecycle::CredentialHttp,
/// #     A: repovecd::github_device_flow::DeviceFlowApi,
/// #     S: repovecd::github_device_flow::Sleeper,
/// # >(
/// #     runtime: &repovecd::github_token_lifecycle::LifecycleRuntime<'_, H, A, S>,
/// #     request: &repovecd::github_token_lifecycle::LifecycleRequest,
/// #     mode: &EnsureMode<'_>,
/// #     budget: repovecd::github_token_lifecycle::OperationBudget<'_>,
/// # ) {
/// let invocation = LifecycleInvocation {
///     runtime,
///     request,
///     mode,
///     budget,
/// };
/// let _ = invocation;
/// # }
/// ```
pub struct LifecycleInvocation<'a, H, A, S> {
    /// Injected runtime adapters.
    pub runtime: &'a LifecycleRuntime<'a, H, A, S>,
    /// Request naming the client and scopes.
    pub request: &'a LifecycleRequest,
    /// Prompting permission.
    pub mode: &'a EnsureMode<'a>,
    /// Caller-owned operation budget.
    pub budget: OperationBudget<'a>,
}

/// Obtains a usable stored user credential under a caller-owned operation
/// budget.
///
/// Callers that bound steps before the lease is held, such as opening the
/// store and acquiring the lease, create the budget once and pass it here so
/// those steps and the lifecycle share one deadline. Every step still draws
/// its limit from the remaining budget.
///
/// # Errors
///
/// Returns the same failures as [`run_credential_lifecycle`].
pub fn run_credential_lifecycle_with_budget<H, A, S, St>(
    invocation: LifecycleInvocation<'_, H, A, S>,
    session: &St,
) -> Result<IssuedUserToken, LifecycleFailure<St::Error, A::Error>>
where
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
    St: CredentialSession,
{
    run_invocation_with_budget(invocation, session)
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
    let budget = OperationBudget::new(runtime.clock, super::super::budget::NON_INTERACTIVE_BUDGET);
    let invocation = LifecycleInvocation {
        runtime,
        request,
        mode,
        budget,
    };
    run_stored_credential_lifecycle_with_budget(invocation, lease)
}

/// Obtains a usable stored user credential from a held production lease
/// under a caller-owned operation budget.
///
/// This lets a composition root that opened the store and acquired the lease
/// within the same budget continue the lifecycle without resetting the
/// deadline.
///
/// # Errors
///
/// Returns the same failures as [`run_stored_credential_lifecycle`].
pub fn run_stored_credential_lifecycle_with_budget<E, H, A, S>(
    invocation: LifecycleInvocation<'_, H, A, S>,
    lease: &CredentialLease<'_, E>,
) -> Result<IssuedUserToken, LifecycleFailure<TokenStoreError<E::Error>, A::Error>>
where
    E: CredentialEncryptor + Send + Sync + 'static,
    H: CredentialHttp,
    A: DeviceFlowApi,
    S: Sleeper,
{
    let session = LeaseSession::new(lease);
    run_invocation_with_budget(invocation, &session)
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
