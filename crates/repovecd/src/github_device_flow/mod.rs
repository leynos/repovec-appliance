//! Application orchestration for GitHub OAuth device-flow login.

use std::time::Duration;

use repovec_core::github_oauth::{
    ClientId,
    DeviceAuthorization,
    IssuedCredential,
    TerminalDeviceFlowError,
    TokenPollOutcome,
    UserCode,
    lifecycle::{
        ClockError,
        CredentialGeneration,
        CredentialMetadata,
        GenerationError,
        GenerationSource,
        ReadyCredential,
        UnixSeconds,
        WallClock,
    },
};
use thiserror::Error;
use tracing::info;

mod observability;
mod polling;
mod runtime_debug;

pub use monotony::{MonotonicClock, StdMonotonicClock};
use observability::{device_flow_span, info_device_flow_result, info_device_flow_started};
use polling::poll_until_token;

pub use crate::github_token_lifecycle::{OsGenerationSource, SystemWallClock};

/// OAuth API operations required by the device-flow use case.
#[doc = include_str!("examples/device_flow_api.rsdoc")]
pub trait DeviceFlowApi {
    /// Error returned by the adapter.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Requests a device authorization from GitHub.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the request cannot be completed or
    /// interpreted.
    fn request_device_code(
        &self,
        client_id: &ClientId,
        scopes: &[String],
        timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error>;

    /// Polls the token endpoint once.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the request cannot be completed or
    /// interpreted.
    fn poll_token(
        &self,
        client_id: &ClientId,
        authorization: &DeviceAuthorization,
        timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error>;
}

/// Encrypted persistence required by the device-flow use case.
#[doc = include_str!("examples/token_store.rsdoc")]
pub trait TokenStore {
    /// Error returned by the storage adapter.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Stores the completed credential as a `Ready` record.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the record cannot be encoded, encrypted,
    /// or written.
    fn store(&self, credential: &ReadyCredential) -> Result<(), Self::Error>;
}

/// Sleep boundary used to make polling tests deterministic.
#[doc = include_str!("examples/sleeper.rsdoc")]
pub trait Sleeper {
    /// Waits for the supplied duration.
    fn sleep(&self, duration: Duration);
}

/// Cooperative abort signal checked between device-flow polling steps.
#[doc = include_str!("examples/flow_control.rsdoc")]
pub trait FlowControl {
    /// Returns whether polling should stop before its next step.
    fn should_abort(&self) -> bool;

    /// Returns the limit for the next blocking request, or `None` when the
    /// operation budget is exhausted and no request may start.
    fn step_limit(&self) -> Option<Duration>;

    /// Returns how long the caller may wait before the budget deadline, or
    /// `None` when the budget is already exhausted.
    ///
    /// Polling uses this to refuse a wait that would end after the deadline.
    fn sleep_limit(&self) -> Option<Duration>;
}

/// Abort signal that never fires.
#[derive(Clone, Copy, Debug, Default)]
pub struct NeverAbort;

impl FlowControl for NeverAbort {
    fn should_abort(&self) -> bool { false }

    fn step_limit(&self) -> Option<Duration> { Some(Duration::from_secs(30)) }

    fn sleep_limit(&self) -> Option<Duration> { Some(Duration::MAX) }
}

/// Shared abort signal used when a runtime does not inject its own.
static NEVER_ABORT: NeverAbort = NeverAbort;

/// Shared monotonic clock used when a runtime does not inject its own clock.
static STD_MONOTONIC_CLOCK: StdMonotonicClock = StdMonotonicClock;
/// Shared wall clock used when a runtime does not inject its own clock.
static STD_WALL_CLOCK: SystemWallClock = SystemWallClock;
/// Shared generation source used when a runtime does not inject its own.
static OS_GENERATIONS: OsGenerationSource = OsGenerationSource;

/// Production sleeper backed by the current thread.
#[derive(Clone, Debug)]
pub struct ThreadSleeper;

impl ThreadSleeper {
    /// Creates a sleeper backed by the current thread.
    #[must_use]
    pub const fn new() -> Self { Self }
}

impl Default for ThreadSleeper {
    fn default() -> Self { Self::new() }
}

impl Sleeper for ThreadSleeper {
    fn sleep(&self, duration: Duration) { std::thread::sleep(duration); }
}

/// User-facing information that should be shown before polling starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceLoginPrompt {
    /// URL where the operator enters the user code.
    pub verification_uri: String,
    /// Operator-visible user code.
    pub user_code: UserCode,
}

/// Completed device-flow login result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletedDeviceFlow {
    /// Prompt shown to the operator before polling started.
    pub prompt: DeviceLoginPrompt,
    /// Credential pair returned by GitHub and stored by the token store.
    pub credential: IssuedCredential,
    /// Generation assigned to the committed record.
    pub generation: CredentialGeneration,
    /// Metadata committed with the record, used for the publication recheck.
    pub metadata: CredentialMetadata,
}

/// Input required to start a GitHub OAuth device flow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceFlowLoginRequest {
    /// GitHub OAuth client identifier.
    pub client_id: ClientId,
    /// Requested OAuth scopes.
    pub scopes: Vec<String>,
}

/// Runtime adapters for one device-flow login attempt.
#[derive(Clone, Copy)]
pub struct DeviceFlowRuntime<'a, A, T, S>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
{
    /// OAuth protocol adapter.
    pub api: &'a A,
    /// Encrypted token persistence adapter.
    pub store: &'a T,
    /// Delay adapter used between token polling attempts.
    pub sleeper: &'a S,
    /// Monotonic time adapter used for device authorization expiry.
    pub clock: &'a dyn MonotonicClock,
    /// Wall-clock adapter used for the conservative issuance time.
    pub wall: &'a dyn WallClock,
    /// Random source assigning the committed generation.
    pub generations: &'a dyn GenerationSource,
    /// Cooperative abort signal checked between polling steps.
    pub control: &'a dyn FlowControl,
}

impl<'a, A, T, S> DeviceFlowRuntime<'a, A, T, S>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
{
    /// Creates a runtime adapter bundle.
    #[doc = include_str!("examples/runtime_new.rsdoc")]
    #[must_use]
    pub const fn new(api: &'a A, store: &'a T, sleeper: &'a S) -> Self {
        Self {
            api,
            store,
            sleeper,
            clock: &STD_MONOTONIC_CLOCK,
            wall: &STD_WALL_CLOCK,
            generations: &OS_GENERATIONS,
            control: &NEVER_ABORT,
        }
    }

    /// Creates a runtime adapter bundle with an explicit clock.
    #[doc = include_str!("examples/runtime_with_clock.rsdoc")]
    #[must_use]
    pub const fn with_clock(
        api: &'a A,
        store: &'a T,
        sleeper: &'a S,
        clock: &'a dyn MonotonicClock,
    ) -> Self {
        Self {
            api,
            store,
            sleeper,
            clock,
            wall: &STD_WALL_CLOCK,
            generations: &OS_GENERATIONS,
            control: &NEVER_ABORT,
        }
    }
}

/// Runs the device flow until it succeeds or reaches a terminal outcome.
#[doc = include_str!("examples/complete_device_flow.rsdoc")]
///
/// # Errors
///
/// Returns an adapter error for OAuth or storage failures, a terminal
/// device-flow error when the operator denies access or the code expires, or a
/// configuration error when the wall clock or random source is unusable.
pub fn complete_device_flow<A, T, S, P>(
    runtime: &DeviceFlowRuntime<'_, A, T, S>,
    request: &DeviceFlowLoginRequest,
    present_prompt: P,
) -> Result<CompletedDeviceFlow, DeviceFlowRunError<A::Error, T::Error>>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
    P: FnOnce(&DeviceLoginPrompt),
{
    let flow_span = device_flow_span(request);
    let _entered = flow_span.enter();
    info_device_flow_started();
    let result = complete_device_flow_in_span(runtime, request, present_prompt);
    info_device_flow_result(&result);
    result
}

/// Completes the protocol steps while the caller's tracing span is entered.
///
/// For a successful request, this obtains authorization, polls until a token
/// is returned, and stores that token before constructing the result.
fn complete_device_flow_in_span<A, T, S, P>(
    runtime: &DeviceFlowRuntime<'_, A, T, S>,
    request: &DeviceFlowLoginRequest,
    present_prompt: P,
) -> Result<CompletedDeviceFlow, DeviceFlowRunError<A::Error, T::Error>>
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
    let metadata = store_completed_credential(runtime, &credential, generation, issued_at)?;
    Ok(CompletedDeviceFlow {
        prompt,
        credential,
        generation,
        metadata,
    })
}

/// Requests device authorization and presents the resulting verification prompt.
///
/// For a request containing `repo` and `read:user` scopes, the callback receives
/// GitHub's verification URI and user code before the function returns the
/// authorization data and the same prompt.
fn begin_device_flow<A, T, S, P>(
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
    let prompt = DeviceLoginPrompt {
        verification_uri: authorization.verification_uri.clone(),
        user_code: authorization.user_code.clone(),
    };
    present_prompt(&prompt);
    Ok((authorization, prompt))
}

/// Persists a completed credential pair without logging its secrets.
///
/// Given the pair returned by polling, success commits a `Ready` record with a
/// fresh generation and the conservative issuance time, then emits the
/// storage-success metric; adapter errors are propagated.
fn store_completed_credential<A, T, S>(
    runtime: &DeviceFlowRuntime<'_, A, T, S>,
    credential: &IssuedCredential,
    generation: CredentialGeneration,
    issued_at: UnixSeconds,
) -> Result<CredentialMetadata, DeviceFlowRunError<A::Error, T::Error>>
where
    A: DeviceFlowApi,
    T: TokenStore,
    S: Sleeper,
{
    let metadata = CredentialMetadata::new(
        generation,
        issued_at,
        credential.lifetime,
        credential.refresh_token.is_some(),
    );
    runtime
        .store
        .store(&ReadyCredential {
            credential: credential.clone(),
            metadata: metadata.clone(),
        })
        .map_err(DeviceFlowRunError::Storage)?;
    info!("metric.github_device_flow_storage_success_total");
    Ok(metadata)
}

/// Errors returned while running the device flow.
#[derive(Debug, Error)]
pub enum DeviceFlowRunError<O, S>
where
    O: std::error::Error + Send + Sync + 'static,
    S: std::error::Error + Send + Sync + 'static,
{
    /// The OAuth adapter failed.
    #[error("GitHub OAuth device-flow request failed")]
    OAuth(#[source] O),
    /// The encrypted token store failed.
    #[error("GitHub OAuth token storage failed")]
    Storage(#[source] S),
    /// The wall clock could not supply a representable instant.
    #[error("the system clock is unusable for GitHub authentication")]
    Clock(#[source] ClockError),
    /// A credential generation could not be drawn.
    #[error("a credential generation could not be generated")]
    Generation(#[source] GenerationError),
    /// The caller's abort signal stopped the polling loop.
    #[error("the GitHub device flow was aborted")]
    Aborted,
    /// The OAuth flow reached a terminal response before returning a token.
    #[error("GitHub OAuth device flow ended without a token")]
    Terminal(#[source] TerminalDeviceFlowError),
}

#[cfg(test)]
mod tests;
