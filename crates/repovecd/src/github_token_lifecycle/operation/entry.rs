//! Public entry points for one lifecycle invocation.
//!
//! These thin wrappers construct an invocation with the caller's injected
//! runtime, session, request, and prompting mode and run it under one span.

use repovec_core::github_oauth::lifecycle::LifecycleDecision;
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
use crate::github_device_flow::{DeviceFlowApi, DeviceLoginPrompt, Sleeper};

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
