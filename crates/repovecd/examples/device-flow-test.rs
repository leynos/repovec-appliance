//! Local test binary for the GitHub OAuth device-flow client.
//!
//! The example runs the device flow against a loopback OAuth server, commits
//! the issued credential through the encrypted store's exclusive lease, and
//! reloads it through the lifecycle operation with an injected identity
//! acceptance. It exercises the same adapters the daemon uses without reaching
//! GitHub and never reads a stored token outside the lifecycle path.

use std::{error::Error, io, time::Duration};

use oauth2_test_server::OAuthTestServer;
use repovec_core::github_oauth::{
    ClientId,
    IssuedCredential,
    TokenPollOutcome,
    lifecycle::{CredentialMetadata, GenerationSource, ReadyCredential, UnixSeconds, WallClock},
};
use repovecd::{
    github_device_flow::{StdMonotonicClock, ThreadSleeper, TokenStore},
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient},
    github_token_lifecycle::{
        CredentialHttp,
        EnsureMode,
        HttpError,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        OsGenerationSource,
        RefreshOutcome,
        SystemWallClock,
        ValidationOutcome,
        WitnessRegistry,
        run_stored_credential_lifecycle,
    },
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
};
use serde_json::json;

/// Reversible example token transform for local tests; provides no cryptographic security.
#[derive(Clone, Debug)]
struct ExampleEncryptor;

impl CredentialEncryptor for ExampleEncryptor {
    type Error = io::Error;

    fn encrypt(
        &self,
        plaintext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = b"example-encrypted:".to_vec();
        ciphertext.extend(plaintext.iter().rev());
        Ok(ciphertext)
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        let encrypted = ciphertext
            .strip_prefix(b"example-encrypted:")
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing example encryption prefix",
                )
            })?;
        Ok(encrypted.iter().rev().copied().collect())
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let tokio_runtime = tokio::runtime::Runtime::new()?;
    let server = tokio_runtime.block_on(OAuthTestServer::start());
    let registered_client = tokio_runtime.block_on(server.register_client(json!({
        "scope": "openid profile",
        "grant_types": ["urn:ietf:params:oauth:grant-type:device_code"],
        "client_name": "repovec-device-flow-test"
    })));
    let oauth_client = GitHubOAuthClient::new(DeviceFlowEndpoints::new(
        server.endpoints.device_code.clone(),
        server.endpoints.device_token.clone(),
    ))?;
    let client_id = ClientId::new(registered_client.client_id);
    let issued_at = SystemWallClock.now()?;
    let authorization = oauth_client.request_device_code(
        &client_id,
        ["openid", "profile"],
        std::time::Duration::from_secs(30),
    )?;

    tokio_runtime.block_on(
        server.approve_device_code(authorization.device_code.secret(), "repovec-test-user"),
    );
    let outcome = oauth_client.poll_token(
        &client_id,
        &authorization.device_code,
        std::time::Duration::from_secs(30),
    )?;
    let TokenPollOutcome::Authorized(issued) = outcome else {
        return Err(io::Error::other("mock OAuth server did not return an access token").into());
    };

    let tempdir = tempfile::tempdir()?;
    let root = camino::Utf8Path::from_path(tempdir.path())
        .ok_or_else(|| io::Error::other("temporary path was not UTF-8"))?;
    commit_issued(root, issued_at, &issued)?;

    let validation = AcceptingIdentity;
    let sleeper = ThreadSleeper::new();
    let witnesses = WitnessRegistry::new();
    let cancellation = NeverCancelled;
    let store = EncryptedGitHubTokenStore::open(root, ExampleEncryptor)?;
    let reloaded = store.acquire_lease()?;
    let runtime = LifecycleRuntime {
        http: &validation,
        device_api: &oauth_client,
        sleeper: &sleeper,
        clock: &StdMonotonicClock,
        wall: &SystemWallClock,
        generations: &OsGenerationSource,
        witnesses: &witnesses,
        cancellation: &cancellation,
    };
    let request = LifecycleRequest {
        client_id: Some(client_id),
        scopes: Vec::new(),
    };
    let stored = run_stored_credential_lifecycle(
        &runtime,
        &reloaded,
        &request,
        &EnsureMode::NonInteractive,
    )?;
    if stored.token.secret() != issued.access_token.secret() {
        return Err(io::Error::other("stored token did not match the issued token").into());
    }

    Ok(())
}

/// Commits the issued credential through one exclusive lease.
fn commit_issued(
    root: &camino::Utf8Path,
    issued_at: UnixSeconds,
    issued: &IssuedCredential,
) -> Result<(), Box<dyn Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ExampleEncryptor)?;
    let generation = OsGenerationSource.next_generation()?;
    let metadata = CredentialMetadata::new(
        generation,
        issued_at,
        issued.lifetime,
        issued.refresh_token.is_some(),
    );
    let lease = store.acquire_lease()?;
    lease.store(
        &ReadyCredential {
            credential: issued.clone(),
            metadata,
        },
        std::time::Instant::now() + Duration::from_secs(30),
    )?;
    Ok(())
}

/// Identity adapter that accepts the freshly stored credential for this local
/// example; it never reaches GitHub.
struct AcceptingIdentity;

impl CredentialHttp for AcceptingIdentity {
    fn refresh(
        &self,
        _client_id: &ClientId,
        _refresh_token: &repovec_core::github_oauth::lifecycle::RefreshToken,
        _timeout: std::time::Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        Err(HttpError::Uncertain)
    }

    fn validate(
        &self,
        _token: &repovec_core::github_oauth::AccessToken,
        _timeout: std::time::Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        Ok(ValidationOutcome::Accepted)
    }
}
