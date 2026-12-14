//! Local test binary for the GitHub OAuth device-flow client.
//!
//! The example runs the device flow against a loopback OAuth server, commits
//! the issued credential through the encrypted store's exclusive lease, and
//! reloads it through the temporary ready-token reader. It exercises the same
//! adapters the daemon uses without reaching GitHub.

use std::{error::Error, io};

use oauth2_test_server::OAuthTestServer;
use repovec_core::github_oauth::{
    ClientId,
    TokenPollOutcome,
    lifecycle::{
        CredentialMetadata,
        CredentialStatus,
        GenerationSource,
        ReadyCredential,
        WallClock,
    },
};
use repovecd::{
    github_device_flow::TokenStore,
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient},
    github_token_lifecycle::{
        CredentialSession,
        LoadedCredential,
        OsGenerationSource,
        SystemWallClock,
    },
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
};
use serde_json::json;

/// Reversible example token transform for local tests; provides no cryptographic security.
#[derive(Clone, Debug)]
struct ExampleEncryptor;

impl CredentialEncryptor for ExampleEncryptor {
    type Error = io::Error;

    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = b"example-encrypted:".to_vec();
        ciphertext.extend(plaintext.iter().rev());
        Ok(ciphertext)
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, Self::Error> {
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
    let runtime = tokio::runtime::Runtime::new()?;
    let server = runtime.block_on(OAuthTestServer::start());
    let registered_client = runtime.block_on(server.register_client(json!({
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

    runtime.block_on(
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
    let store = EncryptedGitHubTokenStore::open(root, ExampleEncryptor)?;
    let generation = OsGenerationSource.next_generation()?;
    let metadata = CredentialMetadata::new(
        generation,
        issued_at,
        issued.lifetime,
        issued.refresh_token.is_some(),
    );
    let lease = store.acquire_lease()?;
    lease.store(&ReadyCredential {
        credential: issued.clone(),
        metadata,
    })?;
    drop(lease);

    let reloaded = store.acquire_lease()?;
    let stored_token = match reloaded.load()? {
        LoadedCredential::Versioned {
            status: CredentialStatus::Ready,
            credential,
            ..
        } => credential.access_token,
        other => {
            return Err(io::Error::other(format!(
                "stored credential was not released as ready: {other:?}"
            ))
            .into());
        }
    };
    if stored_token.secret() != issued.access_token.secret() {
        return Err(io::Error::other("stored token did not match the issued token").into());
    }

    Ok(())
}
