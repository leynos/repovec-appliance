//! Listing integration tests for the lifecycle-backed credential source.
//!
//! Each test drives the real listing composition over the real encrypted store
//! and a scripted loopback server, so the evidence covers credential
//! acquisition, refresh, rejection reporting, and output together.

#[path = "common/listing_composition.rs"]
mod listing_composition;
#[path = "common/listing_observation.rs"]
mod listing_observation;

use std::{error::Error, io, time::Duration};

use camino::{Utf8Path, Utf8PathBuf};
use listing_composition::{EncryptedUserTokens, ReversibleEncryptor, store_user_token};
use listing_observation::observe;
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        ReadyCredential,
        RefreshToken,
        UnixSeconds,
        WallClock,
    },
};
use repovec_test_helpers::{
    recording_http::{RecordedRequest, RecordingServer, ScriptedResponse},
    repository_listing_wire::{Repository, USER_TOKEN, bare_page, repository_json},
};
use repovecd::{
    github_device_flow::TokenStore,
    github_oauth_client::DeviceFlowEndpoints,
    github_repository_client::GitHubApiEndpoint,
    github_token_lifecycle::{
        CredentialSession,
        LoadedCredential,
        SystemWallClock,
        WitnessRegistry,
    },
    github_token_store::EncryptedGitHubTokenStore,
    repository_listing_command::{ListingMode, RunStatus},
};

/// Access lifetime used by the expired fixtures; short enough that an
/// issuance time two minutes in the past is already past the deadline.
const EXPIRED_ACCESS_LIFETIME: Duration = Duration::from_secs(60);
/// Refresh lifetime used by the expired refreshable fixture; long enough that
/// the refresh credential outlives the access credential it accompanies.
const TEST_REFRESH_LIFETIME: Duration = Duration::from_secs(600);

/// Commits an expired credential that still carries a refresh credential.
///
/// # Errors
///
/// Returns the store, lease, or clock failure that prevented the commit.
pub fn store_expired_refreshable_token(
    root: &Utf8Path,
    secret: &str,
) -> Result<(), Box<dyn Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let now = SystemWallClock.now()?;
    let issued_at = UnixSeconds::new(now.get().saturating_sub(120));
    let lifetime = CredentialLifetime {
        access: Some(EXPIRED_ACCESS_LIFETIME),
        refresh: Some(TEST_REFRESH_LIFETIME),
    };
    let credential = IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: Some(RefreshToken::new("ghr_old")),
        lifetime,
    };
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(2),
        issued_at,
        lifetime,
        true,
    );
    let lease = store.acquire_lease()?;
    lease.store(&ReadyCredential {
        credential,
        metadata,
    })?;
    Ok(())
}

/// Commits an expired credential with no refresh capability.
///
/// # Errors
///
/// Returns the store, lease, or clock failure that prevented the commit.
pub fn store_expired_unrefreshable_token(
    root: &Utf8Path,
    secret: &str,
) -> Result<(), Box<dyn Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let now = SystemWallClock.now()?;
    let issued_at = UnixSeconds::new(now.get().saturating_sub(120));
    let lifetime = CredentialLifetime {
        access: Some(EXPIRED_ACCESS_LIFETIME),
        refresh: None,
    };
    let credential = IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: None,
        lifetime,
    };
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(3),
        issued_at,
        lifetime,
        false,
    );
    let lease = store.acquire_lease()?;
    lease.store(&ReadyCredential {
        credential,
        metadata,
    })?;
    Ok(())
}

/// Builds a temporary store root.
fn store_root() -> (tempfile::TempDir, Utf8PathBuf) {
    let directory = match tempfile::tempdir() {
        Ok(directory) => directory,
        Err(error) => panic!("a temporary directory should be created: {error}"),
    };
    let root = match Utf8PathBuf::from_path_buf(directory.path().to_path_buf()) {
        Ok(root) => root,
        Err(path) => panic!("the temporary path should be UTF-8: {}", path.display()),
    };
    (directory, root)
}

/// Asserts the refresh and listing requests the fixture recorded.
fn assert_refresh_then_listing(requests: &[RecordedRequest]) {
    assert_eq!(
        requests.len(),
        2,
        "one refresh and one listing request should be sent"
    );
    let Some(refresh) = requests.first() else {
        panic!("the refresh request should be first");
    };
    assert_eq!(
        refresh.path(),
        "/oauth",
        "the refresh must use the token endpoint"
    );
    let body = refresh.body_text();
    assert!(
        body.contains("grant_type=refresh_token"),
        "the refresh request must name its grant type: {body}"
    );
    assert!(
        body.contains("refresh_token=ghr_old"),
        "the refresh request must present the stored refresh credential"
    );
    assert!(
        !body.contains("client_secret"),
        "a device-flow refresh must not send a client secret"
    );
    let Some(listing) = requests.get(1) else {
        panic!("the listing request should be second");
    };
    assert_eq!(
        listing.path(),
        "/user/repos",
        "the listing must page the documented endpoint"
    );
    assert_eq!(
        listing.header("authorization"),
        Some("Bearer gho_new"),
        "the listing must present the replacement access token"
    );
}

#[test]
fn an_expired_stored_credential_is_refreshed_before_listing() {
    let (_directory, root) = store_root();
    store_expired_refreshable_token(&root, "gho_old").expect("the expired token should be stored");
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(200).with_body(
            r#"{"access_token":"gho_new","token_type":"bearer","expires_in":3600,"refresh_token":"ghr_new","scope":"repo"}"#,
        ),
        ScriptedResponse::new(200).with_body(bare_page(&[repository_json(Repository {
            id: 1,
            owner: "octocat",
            name: "hello-world",
        })])),
    ])
    .expect("the scripted server should start");
    let origin = server.origin();
    let witnesses = WitnessRegistry::new();
    let source = EncryptedUserTokens::new(
        &witnesses,
        Some(ClientId::new("client")),
        Some(DeviceFlowEndpoints::new(
            format!("{origin}/device"),
            format!("{origin}/oauth"),
        )),
        Some(GitHubApiEndpoint::new(origin.clone()).expect("a loopback origin should be accepted")),
    );
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root },
        &mut stdin,
        &source,
    )
    .expect("the composition fixture should run");

    observed.assert_succeeded("octocat/hello-world\n");
    observed.assert_hides("gho_old");
    observed.assert_hides("ghr_old");
    observed.assert_hides("gho_new");
    assert_refresh_then_listing(&server.requests());
}

#[test]
fn a_401_during_listing_retires_the_generation_used() {
    let (_directory, root) = store_root();
    let witnesses = WitnessRegistry::new();
    store_user_token(&root, USER_TOKEN, &witnesses).expect("the token should be stored");
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(401).with_body(r#"{"message":"Bad credentials"}"#),
    ])
    .expect("the scripted server should start");
    let source = EncryptedUserTokens::new(&witnesses, None, None, None);
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root: root.clone() },
        &mut stdin,
        &source,
    )
    .expect("the composition fixture should run");

    observed.assert_refused(RunStatus::ListingFailure, "authentication_rejected");
    assert_eq!(
        server.request_count(),
        1,
        "one rejected listing request should be recorded"
    );
    let store = EncryptedGitHubTokenStore::open(&root, ReversibleEncryptor)
        .expect("the token store should open");
    let lease = store.acquire_lease().expect("the lease should be free");
    let loaded = lease.load().expect("the retired record should load");
    match loaded {
        LoadedCredential::Versioned { status, .. } => assert_eq!(
            status,
            CredentialStatus::NeedsDeviceFlow,
            "a rejected generation must be retired"
        ),
        other => panic!("the record should stay versioned, got {other:?}"),
    }
}

#[test]
fn a_store_needing_reauthentication_fails_without_a_request() {
    let (_directory, root) = store_root();
    store_expired_unrefreshable_token(&root, "gho_old")
        .expect("the expired token should be stored");
    let server = RecordingServer::start(Vec::new()).expect("the scripted server should start");
    let witnesses = WitnessRegistry::new();
    let source = EncryptedUserTokens::new(&witnesses, None, None, None);
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root },
        &mut stdin,
        &source,
    )
    .expect("the composition fixture should run");

    observed.assert_refused(RunStatus::CredentialFailure, "requires reauthentication");
    assert_eq!(
        server.request_count(),
        0,
        "no listing or device request may be attempted"
    );
}
