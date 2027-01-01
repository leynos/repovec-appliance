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
    github_device_flow::TokenStore,
    github_oauth_client::DeviceFlowEndpoints,
    github_repository_client::{GitHubApiEndpoint, ListingLimits},
    github_token_lifecycle::{SystemWallClock, WitnessRegistry},
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
    repository_listing_command::{
        EncryptedUserTokens,
        ListingMode,
        ListingRun,
        RunStatus,
        UserCredentialSource,
        UserTokenAdapters,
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

    fn encrypt(
        &self,
        plaintext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = plaintext.to_vec();
        ciphertext.reverse();
        Ok(ciphertext)
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        let mut plaintext = ciphertext.to_vec();
        plaintext.reverse();
        Ok(plaintext)
    }
}

/// Wiring options for the lifecycle-backed test credential source.
#[derive(Default)]
pub struct SourceWiring {
    /// OAuth client identifier, when configured.
    pub client_id: Option<ClientId>,
    /// OAuth endpoints, or an unreachable fallback when no refresh is expected.
    pub oauth: Option<DeviceFlowEndpoints>,
    /// Identity endpoint, or an unreachable fallback when none is expected.
    pub identity: Option<GitHubApiEndpoint>,
}

/// Builds the production credential source with test adapters.
///
/// # Errors
///
/// Returns the endpoint construction failure for the fallback loopback API
/// origin.
pub fn user_tokens(
    witnesses: &WitnessRegistry,
    wiring: SourceWiring,
) -> Result<EncryptedUserTokens<UserTokenAdapters<ReversibleEncryptor>>, Box<dyn Error>> {
    user_tokens_with_encryptor(witnesses, wiring, ReversibleEncryptor)
}

/// Builds the production credential source with an explicit encryptor.
///
/// # Errors
///
/// Returns the endpoint construction failure for any fallback loopback origin.
pub fn user_tokens_with_encryptor<E>(
    witnesses: &WitnessRegistry,
    wiring: SourceWiring,
    encryptor: E,
) -> Result<EncryptedUserTokens<UserTokenAdapters<E>>, Box<dyn Error>>
where
    E: CredentialEncryptor + Clone + Send + Sync + 'static,
{
    let endpoints = wiring
        .oauth
        .unwrap_or_else(|| DeviceFlowEndpoints::new(UNUSED_ENDPOINT, UNUSED_ENDPOINT));
    let identity = match wiring.identity {
        Some(endpoint) => endpoint,
        None => GitHubApiEndpoint::new(UNUSED_IDENTITY)?,
    };
    Ok(EncryptedUserTokens::with_adapters(
        witnesses.clone(),
        wiring.client_id,
        UserTokenAdapters::production(encryptor, endpoints, identity)?,
    ))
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
    let generation = store_user_credential(root, secret)?;
    witnesses.mark(generation, std::time::Instant::now())?;
    Ok(generation)
}

/// Commits one `Ready` user credential below `root` and returns its generation.
fn store_user_credential(
    root: &Utf8Path,
    secret: &str,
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
    lease.store(
        &ReadyCredential {
            credential,
            metadata,
        },
        std::time::Instant::now() + std::time::Duration::from_secs(30),
    )?;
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
