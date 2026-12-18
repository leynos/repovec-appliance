//! Production composition root for the listing command's user credential.
//!
//! The listing command never reads the store or the environment itself. This
//! module wires the encrypted store, the OAuth and identity clients, the
//! lifecycle runtime, and the one process-environment read into a
//! [`UserCredentialSource`] the command can drive. The runnable example and a
//! future `repovectl` command supply only their process boundary.
//!
//! The store, clients, clocks, and generation source are the same adapters the
//! lifecycle operation documents; nothing here makes a policy decision. A
//! refresh is attempted only when an OAuth client identifier was configured,
//! because the token endpoint requires it.

use camino::Utf8Path;
use repovec_core::github_oauth::{ClientId, lifecycle::CredentialGeneration};
use tracing::error;

use crate::{
    github_device_flow::{StdMonotonicClock, ThreadSleeper},
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient},
    github_repository_client::GitHubApiEndpoint,
    github_token_lifecycle::{
        EnsureMode,
        GitHubCredentialHttp,
        GitHubIdentityClient,
        IssuedUserToken,
        LifecycleCategory,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        OsGenerationSource,
        SystemWallClock,
        WitnessRegistry,
        ensure_usable_token,
        report_rejection_for_store,
    },
    github_token_store::{
        CredentialEncryptor,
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
/// Tests and embedding callers supply these instead of the production
/// defaults, driving the same composition path rather than a reimplementation.
pub struct UserTokenAdapters<E> {
    /// OAuth endpoints used for refresh and device authorization.
    pub endpoints: DeviceFlowEndpoints,
    /// Identity endpoint used to validate an unwitnessed credential.
    pub identity: GitHubApiEndpoint,
    /// Encryptor applied to the stored credential record.
    pub encryptor: E,
}

/// Obtains the stored user credential through the lifecycle operation.
///
/// The default source wires the production adapters. [`Self::with_adapters`]
/// replaces the encryptor and endpoints so tests and embedding callers drive
/// this same composition path rather than a reimplementation.
pub struct EncryptedUserTokens<E = ProductionEncryptor> {
    /// In-process witnesses for this run.
    witnesses: WitnessRegistry,
    /// OAuth client identifier, when the operator configured one.
    client_id: Option<ClientId>,
    /// OAuth endpoints used for refresh and device authorization.
    endpoints: DeviceFlowEndpoints,
    /// Identity endpoint used to validate an unwitnessed credential.
    identity: GitHubApiEndpoint,
    /// Encryptor applied to the stored credential record.
    encryptor: E,
}

impl EncryptedUserTokens<ProductionEncryptor> {
    /// Creates the production source.
    ///
    /// `client_id` comes from `REPOVEC_GITHUB_CLIENT_ID` at the process
    /// boundary. Without it a stored credential is still validated and an
    /// unrefreshable expired one reports reauthentication required; a
    /// refreshable expired one reports a configuration failure and keeps its
    /// refresh record intact for a corrected retry.
    #[must_use]
    pub fn new(witnesses: WitnessRegistry, client_id: Option<ClientId>) -> Self {
        Self::with_adapters(
            witnesses,
            client_id,
            UserTokenAdapters {
                endpoints: DeviceFlowEndpoints::github(),
                identity: GitHubApiEndpoint::github(),
                encryptor: SystemdCredsEncryptor::new(SystemCommandRunner),
            },
        )
    }
}

impl<E> EncryptedUserTokens<E>
where
    E: CredentialEncryptor + Clone,
{
    /// Creates a source with explicitly injected adapters.
    ///
    /// This is the same composition the production constructor uses; only the
    /// adapter boundaries differ, so tests exercise the shipped wiring.
    #[must_use]
    pub fn with_adapters(
        witnesses: WitnessRegistry,
        client_id: Option<ClientId>,
        adapters: UserTokenAdapters<E>,
    ) -> Self {
        Self {
            witnesses,
            client_id,
            endpoints: adapters.endpoints,
            identity: adapters.identity,
            encryptor: adapters.encryptor,
        }
    }
}

impl<E> UserCredentialSource for EncryptedUserTokens<E>
where
    E: CredentialEncryptor + Clone,
{
    fn acquire(&self, root: &Utf8Path) -> Result<IssuedUserToken, CredentialError> {
        let store = EncryptedGitHubTokenStore::open(root, self.encryptor.clone())
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Storage))?;
        let lease = store
            .acquire_lease()
            .map_err(|error| user_store(error.to_string(), lease_category(&error)))?;
        let oauth = GitHubOAuthClient::new(self.endpoints.clone())
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Configuration))?;
        let device_api = GitHubOAuthClient::new(self.endpoints.clone())
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Configuration))?;
        let identity = GitHubIdentityClient::new(self.identity.clone())
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Configuration))?;
        let http = GitHubCredentialHttp::new(oauth, identity);
        let clock = StdMonotonicClock;
        let wall = SystemWallClock;
        let generations = OsGenerationSource;
        let sleeper = ThreadSleeper;
        let cancellation = NeverCancelled;
        let runtime = LifecycleRuntime {
            http: &http,
            device_api: &device_api,
            sleeper: &sleeper,
            clock: &clock,
            wall: &wall,
            generations: &generations,
            witnesses: &self.witnesses,
            cancellation: &cancellation,
        };
        let request = LifecycleRequest {
            client_id: self.client_id.clone(),
            scopes: Vec::new(),
        };
        ensure_usable_token(&runtime, &lease, &request, &EnsureMode::NonInteractive)
            .map_err(|failure| user_store(failure.to_string(), failure.category()))
    }

    fn report_rejection(
        &self,
        root: &Utf8Path,
        generation: CredentialGeneration,
    ) -> Result<(), LifecycleCategory> {
        let store = EncryptedGitHubTokenStore::open(root, self.encryptor.clone())
            .map_err(|_| LifecycleCategory::Storage)?;
        report_rejection_for_store(&store, &self.witnesses, generation)
            .map(|_decision| ())
            .map_err(|failure| failure.category())
    }
}

/// Maps a lease failure onto its user-visible category.
///
/// Only contention is busy; a lock file that cannot be opened or locked is a
/// storage failure.
const fn lease_category(error: &LeaseError) -> LifecycleCategory {
    match error {
        LeaseError::Busy => LifecycleCategory::Busy,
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
