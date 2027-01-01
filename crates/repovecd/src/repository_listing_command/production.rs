//! Production composition root for the listing command's user credential.
//!
//! The listing command never reads the store or the environment itself. This
//! module wires the encrypted store, the OAuth and identity clients, the
//! lifecycle runtime, and the one process-environment read into a
//! [`UserCredentialSource`] the command can drive. The runnable example and a
//! future `repovectl` command supply only their process boundary.
//!
//! All lifecycle adapters are supplied through [`UserTokenAdapters`] once, at
//! construction, so the acquisition path neither builds clients nor reads the
//! clock or environment. The store, clients, clocks, cancellation, and
//! generation source are the same adapters the lifecycle operation documents;
//! nothing here makes a policy decision.

use camino::{Utf8Path, Utf8PathBuf};
use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{CredentialGeneration, GenerationSource, WallClock},
};
use tracing::error;

use crate::{
    github_device_flow::{DeviceFlowApi, Sleeper, StdMonotonicClock, ThreadSleeper},
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient},
    github_repository_client::GitHubApiEndpoint,
    github_token_lifecycle::{
        Cancellation,
        CredentialHttp,
        EnsureMode,
        GitHubCredentialHttp,
        GitHubIdentityClient,
        IssuedUserToken,
        LifecycleCategory,
        LifecycleInvocation,
        LifecycleRequest,
        LifecycleRuntime,
        NON_INTERACTIVE_BUDGET,
        NeverCancelled,
        OperationBudget,
        OsGenerationSource,
        STORAGE_TIMEOUT,
        SystemWallClock,
        WitnessRegistry,
        report_rejection_for_store_with_budget,
        run_stored_credential_lifecycle_with_budget,
    },
    github_token_store::{
        CredentialEncryptor,
        CredentialLease,
        EncryptedGitHubTokenStore,
        LeaseError,
        SystemCommandRunner,
        SystemdCredsEncryptor,
    },
    repository_listing_command::{CredentialError, UserCredentialSource},
};

/// Encryptor the production source uses when none is injected.
pub type ProductionEncryptor = SystemdCredsEncryptor<SystemCommandRunner>;

/// Adapter boundaries injected into [`EncryptedUserTokens`].
///
/// Production builds every boundary once through [`Self::production`]. Tests
/// and embedding callers supply their own clocks, generation source, sleeper,
/// cancellation source, and HTTP/device adapters here, so the same acquisition
/// path runs without constructing dependencies inside it.
pub struct UserTokenAdapters<
    E,
    H = GitHubCredentialHttp,
    A = GitHubOAuthClient,
    C = StdMonotonicClock,
    W = SystemWallClock,
    G = OsGenerationSource,
    S = ThreadSleeper,
    K = NeverCancelled,
> {
    /// Encryptor applied to the stored credential record.
    pub encryptor: E,
    /// HTTP boundary for validation and refresh exchanges.
    pub http: H,
    /// Device-flow adapter used when a device authorization is required.
    pub device_api: A,
    /// Monotonic clock for the operation budget.
    pub clock: C,
    /// Wall clock for issuance and deadline evidence.
    pub wall: W,
    /// Random source for committed generations.
    pub generations: G,
    /// Sleeper used between device-flow polls.
    pub sleeper: S,
    /// Cancellation signal checked between steps.
    pub cancellation: K,
}

/// The adapter bundle used by production callers.
pub type ProductionUserTokenAdapters<E = ProductionEncryptor> = UserTokenAdapters<E>;

impl<E> UserTokenAdapters<E>
where
    E: CredentialEncryptor + Clone + Send + Sync + 'static,
{
    /// Builds the production adapter bundle from the supplied endpoints.
    ///
    /// # Errors
    ///
    /// Returns a sanitized configuration failure when an endpoint cannot build
    /// its HTTP client.
    pub fn production(
        encryptor: E,
        endpoints: DeviceFlowEndpoints,
        identity: GitHubApiEndpoint,
    ) -> Result<Self, CredentialError> {
        let oauth = GitHubOAuthClient::new(endpoints.clone())
            .map_err(|error| adapter_configuration(&error))?;
        let device_api =
            GitHubOAuthClient::new(endpoints).map_err(|error| adapter_configuration(&error))?;
        let identity_client =
            GitHubIdentityClient::new(identity).map_err(|error| adapter_configuration(&error))?;
        Ok(Self {
            encryptor,
            http: GitHubCredentialHttp::new(oauth, identity_client),
            device_api,
            clock: StdMonotonicClock,
            wall: SystemWallClock,
            generations: OsGenerationSource,
            sleeper: ThreadSleeper,
            cancellation: NeverCancelled,
        })
    }
}

/// Obtains the stored user credential through the lifecycle operation.
///
/// The default source wires the production adapters. [`Self::with_adapters`]
/// replaces the whole adapter bundle so tests and embedding callers drive this
/// same composition path rather than a reimplementation.
pub struct EncryptedUserTokens<A = ProductionUserTokenAdapters> {
    /// In-process witnesses for this run.
    witnesses: WitnessRegistry,
    /// OAuth client identifier, when the operator configured one.
    client_id: Option<ClientId>,
    /// Injected lifecycle and persistence adapters.
    adapters: A,
}

impl EncryptedUserTokens<ProductionUserTokenAdapters> {
    /// Creates the production source.
    ///
    /// `client_id` comes from `REPOVEC_GITHUB_CLIENT_ID` at the process
    /// boundary. Without it a stored credential is still validated and an
    /// unrefreshable expired one reports reauthentication required; a
    /// refreshable expired one reports a configuration failure and keeps its
    /// refresh record intact for a corrected retry.
    ///
    /// # Errors
    ///
    /// Returns a sanitized configuration failure when the production GitHub
    /// endpoints cannot build their HTTP clients.
    pub fn new(
        witnesses: WitnessRegistry,
        client_id: Option<ClientId>,
    ) -> Result<Self, CredentialError> {
        let adapters = UserTokenAdapters::production(
            SystemdCredsEncryptor::new(SystemCommandRunner),
            DeviceFlowEndpoints::github(),
            GitHubApiEndpoint::github(),
        )?;
        Ok(Self::with_adapters(witnesses, client_id, adapters))
    }
}

impl<A> EncryptedUserTokens<A> {
    /// Creates a source with explicitly injected adapters.
    ///
    /// This is the same composition the production constructor uses; only the
    /// adapter boundaries differ, so tests exercise the shipped wiring.
    #[must_use]
    pub const fn with_adapters(
        witnesses: WitnessRegistry,
        client_id: Option<ClientId>,
        adapters: A,
    ) -> Self {
        Self {
            witnesses,
            client_id,
            adapters,
        }
    }
}

impl<E, H, A, C, W, G, S, K> UserCredentialSource
    for EncryptedUserTokens<UserTokenAdapters<E, H, A, C, W, G, S, K>>
where
    E: CredentialEncryptor + Clone + Send + Sync + 'static,
    H: CredentialHttp,
    A: DeviceFlowApi,
    C: MonotonicClock,
    W: WallClock,
    G: GenerationSource,
    S: Sleeper,
    K: Cancellation,
{
    fn run_credential_lifecycle(
        &self,
        root: &Utf8Path,
    ) -> Result<IssuedUserToken, CredentialError> {
        let budget = OperationBudget::new(&self.adapters.clock, NON_INTERACTIVE_BUDGET);
        let open_deadline = budget
            .step_deadline_limit(STORAGE_TIMEOUT)
            .ok_or_else(budget_exceeded_store)?;
        let store = EncryptedGitHubTokenStore::open_by(
            Utf8PathBuf::from(root),
            self.adapters.encryptor.clone(),
            open_deadline,
        )
        .map_err(store_open_category)?;
        let lease = acquire_lease(&store, &budget)?;
        let runtime = LifecycleRuntime {
            http: &self.adapters.http,
            device_api: &self.adapters.device_api,
            sleeper: &self.adapters.sleeper,
            clock: &self.adapters.clock,
            wall: &self.adapters.wall,
            generations: &self.adapters.generations,
            witnesses: &self.witnesses,
            cancellation: &self.adapters.cancellation,
        };
        let request = LifecycleRequest {
            client_id: self.client_id.clone(),
            scopes: Vec::new(),
        };
        let mode = EnsureMode::NonInteractive;
        run_stored_credential_lifecycle_with_budget(
            LifecycleInvocation {
                runtime: &runtime,
                request: &request,
                mode: &mode,
                budget,
            },
            &lease,
        )
        .map_err(|failure| user_store(failure.to_string(), failure.category()))
    }

    fn report_rejection(
        &self,
        root: &Utf8Path,
        generation: CredentialGeneration,
    ) -> Result<(), LifecycleCategory> {
        // Clear the rejected generation's witness before any storage call can
        // fail, so a failed store open cannot leave it releasable without a
        // fresh live validation later in this process.
        self.witnesses
            .clear(generation)
            .map_err(|_| LifecycleCategory::Configuration)?;
        let budget = OperationBudget::new(&self.adapters.clock, NON_INTERACTIVE_BUDGET);
        let open_deadline = budget
            .step_deadline_limit(STORAGE_TIMEOUT)
            .ok_or(LifecycleCategory::BudgetExceeded)?;
        let store = EncryptedGitHubTokenStore::open_by(
            Utf8PathBuf::from(root),
            self.adapters.encryptor.clone(),
            open_deadline,
        )
        .map_err(|error| match store_open_category(error) {
            CredentialError::UserStore { category, .. } => category,
            CredentialError::StandardInput { .. } => LifecycleCategory::Storage,
        })?;
        report_rejection_for_store_with_budget(&store, &self.witnesses, generation, &budget)
            .map(|_decision| ())
            .map_err(|failure| failure.category())
    }
}

/// Acquires the exclusive lease within the remaining operation budget.
///
/// Opening the lock file and taking the advisory lock share the caller's
/// deadline; a lease timeout is reported as budget-exceeded rather than as a
/// storage failure, so every budgeted step uses one category.
fn acquire_lease<'a, E>(
    store: &'a EncryptedGitHubTokenStore<E>,
    budget: &OperationBudget<'_>,
) -> Result<CredentialLease<'a, E>, CredentialError>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    let deadline = budget
        .step_deadline_limit(STORAGE_TIMEOUT)
        .ok_or_else(budget_exceeded_store)?;
    store
        .acquire_lease_by(deadline)
        .map_err(|error| user_store(error.to_string(), lease_category(&error)))
}

/// Maps a store-open failure onto its user-visible category.
pub(super) fn store_open_category(error: impl std::fmt::Display) -> CredentialError {
    user_store(error.to_string(), LifecycleCategory::Storage)
}

/// Builds the sanitized budget-exceeded credential failure.
fn budget_exceeded_store() -> CredentialError {
    user_store(
        "the GitHub credential operation budget was exhausted".to_owned(),
        LifecycleCategory::BudgetExceeded,
    )
}

/// Maps an adapter construction failure onto a sanitized configuration error.
fn adapter_configuration(error: &impl ToString) -> CredentialError {
    user_store(error.to_string(), LifecycleCategory::Configuration)
}

/// Maps a lease failure onto its user-visible category.
///
/// Only contention is busy; a lock file that cannot be opened or locked is a
/// storage failure.
pub(super) const fn lease_category(error: &LeaseError) -> LifecycleCategory {
    match error {
        LeaseError::Busy => LifecycleCategory::Busy,
        LeaseError::TimedOut(_) => LifecycleCategory::BudgetExceeded,
        LeaseError::Open(_) | LeaseError::Lock(_) => LifecycleCategory::Storage,
    }
}

/// Builds the sanitized user-store credential failure.
const fn user_store(reason: String, category: LifecycleCategory) -> CredentialError {
    CredentialError::UserStore { reason, category }
}

/// Reads the optional OAuth client identifier at the process boundary.
///
/// This is the only read of `REPOVEC_GITHUB_CLIENT_ID`; every library call
/// receives the resolved value, so no code under test reads the environment.
#[expect(
    clippy::disallowed_methods,
    reason = "composition root: the only read of REPOVEC_GITHUB_CLIENT_ID"
)]
#[must_use]
pub fn configured_client_id() -> Option<ClientId> {
    match std::env::var("REPOVEC_GITHUB_CLIENT_ID") {
        Ok(value) if !value.is_empty() => Some(ClientId::new(value)),
        Ok(_) | Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            error!(
                event = "github_client_id_unreadable",
                reason = "not_unicode",
                "REPOVEC_GITHUB_CLIENT_ID is not valid Unicode and is ignored"
            );
            None
        }
    }
}
