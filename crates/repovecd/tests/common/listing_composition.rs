//! Fixtures for driving the one-shot listing composition offline.
//!
//! The composition is the same function the runnable example calls. These
//! helpers supply its injectable parts: a lifecycle-backed credential source
//! over the real encrypted store with a reversible test encryptor, and a
//! runner that binds a loopback server and buffers both streams.

use std::{
    error::Error,
    io::{self, Read},
    time::Duration,
};

use camino::Utf8Path;
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        ReadyCredential,
        WallClock,
    },
};
use repovec_test_helpers::recording_http::RecordingServer;
use repovecd::{
    github_device_flow::{ThreadSleeper, TokenStore},
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient},
    github_repository_client::{GitHubApiEndpoint, ListingLimits},
    github_token_lifecycle::{
        EnsureMode,
        GitHubCredentialHttp,
        GitHubIdentityClient,
        IssuedUserToken,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        OsGenerationSource,
        SystemWallClock,
        WitnessRegistry,
        ensure_usable_token,
        report_rejection_for_store,
    },
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
    repository_listing_command::{
        CredentialError,
        LifecycleCategory,
        ListingMode,
        ListingRun,
        RunStatus,
        UserCredentialSource,
        run_listing,
    },
};

/// Lifetime granted to a valid stored test credential, in seconds.
const TEST_CREDENTIAL_LIFETIME: Duration = Duration::from_secs(3_600);

/// OAuth endpoint that always refuses a connection, used where no request
/// must run.
const UNUSED_ENDPOINT: &str = "http://127.0.0.1:9/oauth";
/// API origin that always refuses a connection, used where no request must run.
const UNUSED_IDENTITY: &str = "http://127.0.0.1:9";

/// A reversible test encryptor that provides no cryptographic security.
#[derive(Clone, Copy, Debug)]
pub struct ReversibleEncryptor;

impl CredentialEncryptor for ReversibleEncryptor {
    type Error = io::Error;

    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = plaintext.to_vec();
        ciphertext.reverse();
        Ok(ciphertext)
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        let mut plaintext = ciphertext.to_vec();
        plaintext.reverse();
        Ok(plaintext)
    }
}

/// Obtains the user credential through the lifecycle operation.
pub struct EncryptedUserTokens<'a> {
    /// Shared in-process witnesses; the fixtures seed the committed generation.
    witnesses: &'a WitnessRegistry,
    /// Client identifier for a refresh exchange, when the scenario scripts one.
    client_id: Option<ClientId>,
    /// Scripted OAuth endpoints, when the scenario exercises a refresh.
    oauth: Option<DeviceFlowEndpoints>,
    /// Scripted API origin, when the scenario exercises a validation request.
    identity: Option<GitHubApiEndpoint>,
}

impl<'a> EncryptedUserTokens<'a> {
    /// Creates a source over the supplied witness registry and scripted parts.
    #[must_use]
    pub const fn new(
        witnesses: &'a WitnessRegistry,
        client_id: Option<ClientId>,
        oauth: Option<DeviceFlowEndpoints>,
        identity: Option<GitHubApiEndpoint>,
    ) -> Self {
        Self {
            witnesses,
            client_id,
            oauth,
            identity,
        }
    }
}

impl UserCredentialSource for EncryptedUserTokens<'_> {
    fn acquire(&self, root: &Utf8Path) -> Result<IssuedUserToken, CredentialError> {
        let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)
            .map_err(|error| user(error.to_string(), LifecycleCategory::Storage))?;
        let lease = store
            .acquire_lease()
            .map_err(|error| user(error.to_string(), LifecycleCategory::Busy))?;
        let endpoints = self
            .oauth
            .clone()
            .unwrap_or_else(|| DeviceFlowEndpoints::new(UNUSED_ENDPOINT, UNUSED_ENDPOINT));
        let oauth = GitHubOAuthClient::new(endpoints.clone())
            .map_err(|error| user(error.to_string(), LifecycleCategory::Configuration))?;
        let second_oauth = GitHubOAuthClient::new(endpoints)
            .map_err(|error| user(error.to_string(), LifecycleCategory::Configuration))?;
        let identity_endpoint = match self.identity.clone() {
            Some(endpoint) => endpoint,
            None => GitHubApiEndpoint::new(UNUSED_IDENTITY)
                .map_err(|error| user(error.to_string(), LifecycleCategory::Configuration))?,
        };
        let identity = GitHubIdentityClient::new(identity_endpoint)
            .map_err(|error| user(error.to_string(), LifecycleCategory::Configuration))?;
        let http = GitHubCredentialHttp::new(oauth, identity);
        let clock = repovecd::github_device_flow::StdMonotonicClock;
        let wall = SystemWallClock;
        let generations = OsGenerationSource;
        let sleeper = ThreadSleeper;
        let cancellation = NeverCancelled;
        let runtime = LifecycleRuntime {
            http: &http,
            device_api: &second_oauth,
            sleeper: &sleeper,
            clock: &clock,
            wall: &wall,
            generations: &generations,
            witnesses: self.witnesses,
            cancellation: &cancellation,
        };
        let request = LifecycleRequest {
            client_id: self.client_id.clone(),
            scopes: Vec::new(),
        };
        ensure_usable_token(&runtime, &lease, &request, &EnsureMode::NonInteractive)
            .map_err(|failure| user(failure.to_string(), failure.category()))
    }

    fn report_rejection(
        &self,
        root: &Utf8Path,
        generation: CredentialGeneration,
    ) -> Result<(), LifecycleCategory> {
        let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)
            .map_err(|_| LifecycleCategory::Storage)?;
        report_rejection_for_store(&store, self.witnesses, generation)
            .map(|_decision| ())
            .map_err(|failure| failure.category())
    }
}

/// Converts a failure message into the credential failure with its category.
const fn user(reason: String, category: LifecycleCategory) -> CredentialError {
    CredentialError::UserStore { reason, category }
}

/// Commits one `Ready` user credential below `root` and witnesses it.
///
/// # Errors
///
/// Returns the store, lease, or clock failure that prevented the commit.
pub fn store_user_token(
    root: &Utf8Path,
    secret: &str,
    witnesses: &WitnessRegistry,
) -> Result<CredentialGeneration, Box<dyn Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let now = SystemWallClock.now()?;
    let lifetime = CredentialLifetime {
        access: Some(TEST_CREDENTIAL_LIFETIME),
        refresh: None,
    };
    let credential = IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: None,
        lifetime,
    };
    let generation = CredentialGeneration::from_u128(1);
    let metadata = CredentialMetadata::new(generation, now, lifetime, false);
    let lease = store.acquire_lease()?;
    lease.store(&ReadyCredential {
        credential,
        metadata,
    })?;
    witnesses.mark(generation, std::time::Instant::now());
    Ok(generation)
}

/// Runs the composition against a loopback server with buffered streams.
///
/// Returns the status and both streams as text. The caller asserts on all
/// three, so a test observes exactly what an operator would.
///
/// # Errors
///
/// Returns the construction or decoding failure of the fixture rather than
/// panicking, so a broken fixture is reported as a failed test in this helper.
pub fn run_buffered(
    server: &RecordingServer,
    mode: ListingMode,
    stdin: &mut dyn Read,
    source: &dyn UserCredentialSource,
) -> Result<(RunStatus, String, String), Box<dyn Error>> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut run = ListingRun {
        mode,
        endpoint: GitHubApiEndpoint::new(server.origin())?,
        limits: ListingLimits::defaults(),
        credential_source: source,
        stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
    };
    let status = run_listing(&mut run);
    Ok((
        status,
        String::from_utf8(stdout)?,
        String::from_utf8(stderr)?,
    ))
}
