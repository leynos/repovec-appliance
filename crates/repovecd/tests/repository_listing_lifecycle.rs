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
    store_expired(root, secret, ExpiredFixture::refreshable())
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
    store_expired(root, secret, ExpiredFixture::unrefreshable())
}

/// The distinguishing values of the two expired-credential fixtures.
#[derive(Clone, Copy)]
struct ExpiredFixture {
    /// Generation the fixture commits.
    generation: u128,
    /// Refresh lifetime, or `None` when the credential cannot refresh.
    refresh_lifetime: Option<Duration>,
    /// Refresh secret, or `None` when the credential cannot refresh.
    refresh_secret: Option<&'static str>,
}

impl ExpiredFixture {
    /// A fixture whose credential can still refresh.
    const fn refreshable() -> Self {
        Self {
            generation: 2,
            refresh_lifetime: Some(TEST_REFRESH_LIFETIME),
            refresh_secret: Some("ghr_old"),
        }
    }

    /// A fixture whose credential cannot refresh.
    const fn unrefreshable() -> Self {
        Self {
            generation: 3,
            refresh_lifetime: None,
            refresh_secret: None,
        }
    }

    /// Builds the fixture's issued credential.
    fn credential(&self, secret: &str) -> IssuedCredential {
        IssuedCredential {
            access_token: AccessToken::new(secret, ["repo"]),
            refresh_token: self.refresh_secret.map(RefreshToken::new),
            lifetime: self.lifetime(),
        }
    }

    /// Returns the fixture's advertised lifetimes.
    const fn lifetime(&self) -> CredentialLifetime {
        CredentialLifetime {
            access: Some(EXPIRED_ACCESS_LIFETIME),
            refresh: self.refresh_lifetime,
        }
    }
}

/// Commits one expired fixture and its matching metadata.
///
/// # Errors
///
/// Returns the store, lease, or clock failure that prevented the commit.
fn store_expired(
    root: &Utf8Path,
    secret: &str,
    fixture: ExpiredFixture,
) -> Result<(), Box<dyn Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let now = SystemWallClock.now()?;
    let issued_at = UnixSeconds::new(now.get().saturating_sub(120));
    let lifetime = fixture.lifetime();
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(fixture.generation),
        issued_at,
        lifetime,
        fixture.refresh_secret.is_some(),
    );
    let lease = store.acquire_lease()?;
    lease.store(&ReadyCredential {
        credential: fixture.credential(secret),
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

#[test]
fn a_witnessed_credential_lists_without_a_refresh_or_a_store_write() {
    let (_directory, root) = store_root();
    let witnesses = WitnessRegistry::new();
    store_user_token(&root, USER_TOKEN, &witnesses).expect("the token should be stored");
    let server = RecordingServer::start(vec![ScriptedResponse::new(200).with_body(bare_page(&[
        repository_json(Repository {
            id: 1,
            owner: "octocat",
            name: "hello-world",
        }),
    ]))])
    .expect("the scripted server should start");
    let origin = server.origin();
    let source = EncryptedUserTokens::new(
        &witnesses,
        None,
        // An OAuth endpoint that would fail if a refresh were attempted.
        Some(DeviceFlowEndpoints::new(
            format!("{origin}/device"),
            format!("{origin}/oauth"),
        )),
        None,
    );
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root: root.clone() },
        &mut stdin,
        &source,
    )
    .expect("the composition fixture should run");

    observed.assert_succeeded("octocat/hello-world\n");
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        1,
        "a witnessed credential must send only the listing request"
    );
    let Some(listing) = requests.first() else {
        panic!("the listing request should be recorded");
    };
    assert_eq!(
        listing.path(),
        "/user/repos",
        "the only request must be the listing traversal"
    );
    let store = EncryptedGitHubTokenStore::open(&root, ReversibleEncryptor)
        .expect("the token store should open");
    let lease = store.acquire_lease().expect("the lease should be free");
    let loaded = lease.load().expect("the record should load");
    match loaded {
        LoadedCredential::Versioned { status, .. } => assert_eq!(
            status,
            CredentialStatus::Ready,
            "a successful listing must not change the stored status"
        ),
        other => panic!("the record should stay versioned, got {other:?}"),
    }
}
