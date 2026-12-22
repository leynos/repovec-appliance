//! Listing integration tests for the lifecycle-backed credential source.
//!
//! Each test drives the real listing composition over the real encrypted store
//! and a scripted loopback server, so the evidence covers credential
//! acquisition, refresh, rejection reporting, and output together.

#[path = "common/listing_composition.rs"]
mod listing_composition;
#[path = "common/listing_lifecycle_fixtures.rs"]
mod listing_lifecycle_fixtures;
#[path = "common/listing_observation.rs"]
mod listing_observation;

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use listing_composition::{
    ReversibleEncryptor,
    SourceWiring,
    store_user_token,
    user_tokens,
    user_tokens_with_encryptor,
};
use listing_lifecycle_fixtures::{
    assert_refresh_then_listing,
    read_credential_bytes,
    store_expired_refreshable_token,
    store_expired_unrefreshable_token,
    store_root,
};
use listing_observation::observe;
use repovec_core::github_oauth::{ClientId, lifecycle::CredentialStatus};
use repovec_test_helpers::{
    recording_http::{RecordingServer, ScriptedResponse},
    repository_listing_wire::{Repository, USER_TOKEN, bare_page, repository_json},
};
use repovecd::{
    github_oauth_client::DeviceFlowEndpoints,
    github_repository_client::GitHubApiEndpoint,
    github_token_lifecycle::{CredentialSession, LoadedCredential, WitnessRegistry},
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
    repository_listing_command::{ListingMode, RunStatus},
};

/// A reversible encryptor that counts how often the composition encrypts or
/// decrypts the stored record.
#[derive(Clone, Debug)]
struct CountingEncryptor {
    /// Encrypt attempts observed so far.
    encrypts: Arc<AtomicUsize>,
    /// Decrypt attempts observed so far.
    decrypts: Arc<AtomicUsize>,
}

impl CountingEncryptor {
    /// Creates a counting encryptor with fresh counters.
    fn new() -> Self {
        Self {
            encrypts: Arc::new(AtomicUsize::new(0)),
            decrypts: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Returns the number of encrypt attempts observed.
    #[must_use]
    fn encrypts(&self) -> usize { self.encrypts.load(Ordering::SeqCst) }

    /// Returns the number of decrypt attempts observed.
    #[must_use]
    fn decrypts(&self) -> usize { self.decrypts.load(Ordering::SeqCst) }
}

impl CredentialEncryptor for CountingEncryptor {
    type Error = io::Error;

    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        self.encrypts.fetch_add(1, Ordering::SeqCst);
        ReversibleEncryptor.encrypt(plaintext)
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        self.decrypts.fetch_add(1, Ordering::SeqCst);
        ReversibleEncryptor.decrypt(ciphertext)
    }
}

#[test]
fn an_expired_stored_credential_is_refreshed_before_listing()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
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
    let source = user_tokens(
        &witnesses,
        SourceWiring {
            client_id: Some(ClientId::new("client")),
            oauth: Some(DeviceFlowEndpoints::new(
                format!("{origin}/device"),
                format!("{origin}/oauth"),
            )),
            identity: Some(
                GitHubApiEndpoint::new(origin).expect("a loopback origin should be accepted"),
            ),
        },
    )
    .expect("the test source should build");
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
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn a_401_during_listing_retires_the_generation_used() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
    let witnesses = WitnessRegistry::new();
    store_user_token(&root, USER_TOKEN, &witnesses).expect("the token should be stored");
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(401).with_body(r#"{"message":"Bad credentials"}"#),
    ])
    .expect("the scripted server should start");
    let source =
        user_tokens(&witnesses, SourceWiring::default()).expect("the test source should build");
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
    let status = match loaded {
        LoadedCredential::Versioned { status, .. } => Some(status),
        _ => None,
    };
    assert_eq!(
        status,
        Some(CredentialStatus::NeedsDeviceFlow),
        "a rejected generation must be retired"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn an_uncertain_identity_check_leaves_the_record_ready_and_retires_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
    // Store the credential without an in-process witness so the next run must
    // validate it against the real `/user` endpoint.
    let stored =
        listing_lifecycle_fixtures::store_user_credential_without_witness(&root, USER_TOKEN)
            .expect("the token should be stored");
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(500).with_body(r#"{"message":"boom"}"#),
    ])
    .expect("the scripted server should start");
    let origin = server.origin();
    let witnesses = WitnessRegistry::new();
    let source = user_tokens(
        &witnesses,
        SourceWiring {
            identity: Some(
                GitHubApiEndpoint::new(origin).expect("a loopback origin should be accepted"),
            ),
            ..SourceWiring::default()
        },
    )
    .expect("the test source should build");
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root: root.clone() },
        &mut stdin,
        &source,
    )
    .expect("the composition fixture should run");

    observed.assert_refused(RunStatus::CredentialFailure, "retry later");
    let user_checks = server
        .requests()
        .into_iter()
        .filter(|request| request.path() == "/user")
        .count();
    assert_eq!(
        user_checks, 1,
        "an unwitnessed credential must be validated exactly once against /user"
    );
    let store = EncryptedGitHubTokenStore::open(&root, ReversibleEncryptor)
        .expect("the token store should open");
    let lease = store.acquire_lease().expect("the lease should be free");
    let loaded = lease.load().expect("the record should load");
    let status = match loaded {
        LoadedCredential::Versioned { status, .. } => Some(status),
        _ => None,
    };
    assert_eq!(
        status,
        Some(CredentialStatus::Ready),
        "an uncertain identity check must not retire or change the record"
    );
    let after =
        read_credential_bytes(&root).expect("the encrypted credential file should be readable");
    assert_eq!(
        after, stored,
        "an uncertain identity check must leave the encrypted record unchanged"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn a_store_needing_reauthentication_fails_without_a_request()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
    store_expired_unrefreshable_token(&root, "gho_old")
        .expect("the expired token should be stored");
    let server = RecordingServer::start(Vec::new()).expect("the scripted server should start");
    let witnesses = WitnessRegistry::new();
    let source =
        user_tokens(&witnesses, SourceWiring::default()).expect("the test source should build");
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
    Ok(())
}

/// Asserts the witnessed listing issued only its traversal request.
fn assert_single_listing_request(
    requests: &[repovec_test_helpers::recording_http::RecordedRequest],
) {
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
}

/// Asserts the witnessed path left the encrypted record and status unchanged.
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a helper that propagates store errors"
)]
fn assert_witnessed_record_preserved(
    root: &camino::Utf8Path,
    before: &[u8],
    encryptor: &CountingEncryptor,
) -> Result<(), Box<dyn std::error::Error>> {
    let after = read_credential_bytes(root)?;
    assert_eq!(
        after, before,
        "a witnessed release must leave the encrypted record byte-for-byte unchanged"
    );
    assert_eq!(
        encryptor.decrypts(),
        1,
        "a witnessed release must decrypt the stored record once"
    );
    assert_eq!(
        encryptor.encrypts(),
        0,
        "a witnessed release must not write the credential store"
    );
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let lease = store.acquire_lease()?;
    let loaded = lease.load()?;
    let status = match loaded {
        LoadedCredential::Versioned { status, .. } => Some(status),
        _ => None,
    };
    assert_eq!(
        status,
        Some(CredentialStatus::Ready),
        "the witnessed record must remain Ready after listing"
    );
    Ok(())
}

#[test]
fn a_witnessed_credential_lists_without_a_refresh_or_a_store_write()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
    let witnesses = WitnessRegistry::new();
    store_user_token(&root, USER_TOKEN, &witnesses).expect("the token should be stored");
    let before =
        read_credential_bytes(&root).expect("the encrypted credential file should be readable");
    let server = RecordingServer::start(vec![ScriptedResponse::new(200).with_body(bare_page(&[
        repository_json(Repository {
            id: 1,
            owner: "octocat",
            name: "hello-world",
        }),
    ]))])
    .expect("the scripted server should start");
    let origin = server.origin();
    let encryptor = CountingEncryptor::new();
    let source = user_tokens_with_encryptor(
        &witnesses,
        SourceWiring {
            // An OAuth endpoint that would fail if a refresh were attempted.
            oauth: Some(DeviceFlowEndpoints::new(
                format!("{origin}/device"),
                format!("{origin}/oauth"),
            )),
            ..SourceWiring::default()
        },
        encryptor.clone(),
    )
    .expect("the test source should build");
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root: root.clone() },
        &mut stdin,
        &source,
    )
    .expect("the composition fixture should run");

    observed.assert_succeeded("octocat/hello-world\n");
    assert_single_listing_request(&server.requests());
    assert_witnessed_record_preserved(&root, &before, &encryptor)?;
    Ok(())
}
