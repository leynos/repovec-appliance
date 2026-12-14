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
    github_token_store::{EncryptedGitHubTokenStore, SystemCommandRunner, SystemdCredsEncryptor},
    repository_listing_command::{CredentialError, UserCredentialSource},
};

/// Obtains the stored user credential through the lifecycle operation.
pub struct EncryptedUserTokens {
    /// In-process witnesses for this run.
    witnesses: WitnessRegistry,
    /// OAuth client identifier, when the operator configured one.
    client_id: Option<ClientId>,
}

impl EncryptedUserTokens {
    /// Creates the production source.
    ///
    /// `client_id` comes from `REPOVEC_GITHUB_CLIENT_ID` at the process
    /// boundary. Without it a stored credential is still validated, but an
    /// expired one reports reauthentication required instead of refreshing.
    #[must_use]
    pub const fn new(witnesses: WitnessRegistry, client_id: Option<ClientId>) -> Self {
        Self {
            witnesses,
            client_id,
        }
    }
}

impl UserCredentialSource for EncryptedUserTokens {
    fn acquire(&self, root: &Utf8Path) -> Result<IssuedUserToken, CredentialError> {
        let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
        let store = EncryptedGitHubTokenStore::open(root, encryptor)
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Storage))?;
        let lease = store
            .acquire_lease()
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Busy))?;
        let oauth = GitHubOAuthClient::new(DeviceFlowEndpoints::github())
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Configuration))?;
        let device_api = GitHubOAuthClient::new(DeviceFlowEndpoints::github())
            .map_err(|error| user_store(error.to_string(), LifecycleCategory::Configuration))?;
        let identity = GitHubIdentityClient::new(GitHubApiEndpoint::github())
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
        let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
        let store = EncryptedGitHubTokenStore::open(root, encryptor)
            .map_err(|_| LifecycleCategory::Storage)?;
        report_rejection_for_store(&store, &self.witnesses, generation)
            .map(|_decision| ())
            .map_err(|failure| failure.category())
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
