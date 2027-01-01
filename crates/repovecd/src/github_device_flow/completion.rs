//! Protocol completion and persistence helpers for device-flow login.
//!
//! Completion obtains authorization, polls until a token is returned, assigns
//! a fresh generation, and builds the credential metadata before any durable
//! `Ready` write. The lifecycle operation uses the pending value so it can
//! recheck publication before committing; the standalone helper persists it
//! through the injected token store.

use repovec_core::github_oauth::{
    DeviceAuthorization,
    IssuedCredential,
    lifecycle::{CredentialGeneration, CredentialMetadata, ReadyCredential},
};
use tracing::info;

use super::{
    DeviceFlowApi,
    DeviceFlowLoginRequest,
    DeviceFlowRunError,
    DeviceFlowRuntime,
    DeviceLoginPrompt,
    Sleeper,
    TokenStore,
    polling::poll_until_token,
};

/// A completed device authorization that has not yet been persisted.
pub(crate) struct PendingDeviceFlow {
    /// Prompt shown to the operator before polling started.
    pub(crate) prompt: DeviceLoginPrompt,
    /// Credential pair returned by GitHub.
    pub(crate) credential: IssuedCredential,
    /// Generation assigned to the prospective record.
    pub(crate) generation: CredentialGeneration,
    /// Metadata built from the issuance time and advertised lifetimes.
    pub(crate) metadata: CredentialMetadata,
}

/// Completes the protocol steps without storing the credential.
pub(super) fn complete_pending_in_span<A, T, S, P>(
    runtime: &DeviceFlowRuntime<'_, A, T, S>,
    request: &DeviceFlowLoginRequest,
    present_prompt: P,
) -> Result<PendingDeviceFlow, DeviceFlowRunError<A::Error, T::Error>>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
    P: FnOnce(&DeviceLoginPrompt),
{
    let issued_at = runtime.wall.now().map_err(DeviceFlowRunError::Clock)?;
    let (authorization, prompt) = begin_device_flow(runtime, request, present_prompt)?;
    let credential = poll_until_token(runtime, request, &authorization)?;
    let generation = runtime
        .generations
        .next_generation()
        .map_err(DeviceFlowRunError::Generation)?;
    let metadata = CredentialMetadata::new(
        generation,
        issued_at,
        credential.lifetime,
        credential.refresh_token.is_some(),
    );
    Ok(PendingDeviceFlow {
        prompt,
        credential,
        generation,
        metadata,
    })
}

/// Stores a completed pending credential and emits the storage-success metric.
pub(super) fn store_completed<A, T, S>(
    runtime: &DeviceFlowRuntime<'_, A, T, S>,
    pending: PendingDeviceFlow,
) -> Result<super::CompletedDeviceFlow, DeviceFlowRunError<A::Error, T::Error>>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
{
    let deadline = runtime
        .control
        .step_deadline()
        .ok_or(DeviceFlowRunError::Aborted)?;
    runtime
        .store
        .store(
            &ReadyCredential {
                credential: pending.credential.clone(),
                metadata: pending.metadata.clone(),
            },
            deadline,
        )
        .map_err(DeviceFlowRunError::Storage)?;
    record_storage_success();
    Ok(super::CompletedDeviceFlow {
        prompt: pending.prompt,
        credential: pending.credential,
        generation: pending.generation,
        metadata: pending.metadata,
    })
}

/// Emits the device-flow storage-success metric after a durable commit.
pub(crate) fn record_storage_success() {
    info!("metric.github_device_flow_storage_success_total");
}

/// Requests device authorization and presents the verification prompt.
pub(super) fn begin_device_flow<A, T, S, P>(
    runtime: &DeviceFlowRuntime<'_, A, T, S>,
    request: &DeviceFlowLoginRequest,
    present_prompt: P,
) -> Result<(DeviceAuthorization, DeviceLoginPrompt), DeviceFlowRunError<A::Error, T::Error>>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
    P: FnOnce(&DeviceLoginPrompt),
{
    info!(
        scope_count = request.scopes.len(),
        "requesting GitHub device code"
    );
    let timeout = runtime
        .control
        .step_limit()
        .ok_or(DeviceFlowRunError::Aborted)?;
    let authorization = runtime
        .api
        .request_device_code(&request.client_id, &request.scopes, timeout)
        .map_err(DeviceFlowRunError::OAuth)?;
    runtime.control.on_authorization(authorization.expires_in);
    let prompt = DeviceLoginPrompt {
        verification_uri: authorization.verification_uri.clone(),
        user_code: authorization.user_code.clone(),
    };
    present_prompt(&prompt);
    Ok((authorization, prompt))
}
