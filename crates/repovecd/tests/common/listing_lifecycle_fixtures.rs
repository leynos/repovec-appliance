//! Fixture setup and request assertions for the lifecycle listing tests.
//!
//! These helpers keep the test bodies focused on observable composition
//! outcomes: stored credentials, temporary store roots, credential bytes, and
//! the refresh-then-listing request sequence.

use std::{
    error::Error,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use camino::{Utf8Path, Utf8PathBuf};
use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        ReadyCredential,
        RefreshToken,
        UnixSeconds,
        WallClock,
    },
};
use repovec_test_helpers::recording_http::RecordedRequest;
use repovecd::{
    github_device_flow::TokenStore,
    github_token_lifecycle::SystemWallClock,
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
};

use crate::listing_composition::ReversibleEncryptor;

/// Access lifetime used by the expired fixtures; short enough that an
/// issuance time two minutes in the past is already past the deadline.
const EXPIRED_ACCESS_LIFETIME: std::time::Duration = std::time::Duration::from_secs(60);
/// Refresh lifetime used by the expired refreshable fixture; long enough that
/// the refresh credential outlives the access credential it accompanies.
const TEST_REFRESH_LIFETIME: std::time::Duration = std::time::Duration::from_secs(600);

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
    refresh_lifetime: Option<std::time::Duration>,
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
    lease.store(
        &ReadyCredential {
            credential: fixture.credential(secret),
            metadata,
        },
        std::time::Instant::now() + std::time::Duration::from_secs(30),
    )?;
    Ok(())
}

/// Builds a temporary store root.
///
/// # Errors
///
/// Returns the temporary-directory or UTF-8 path conversion failure.
pub fn store_root() -> Result<(tempfile::TempDir, Utf8PathBuf), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let root = Utf8PathBuf::try_from(directory.path().to_path_buf())?;
    Ok((directory, root))
}

/// Asserts the refresh and listing requests the fixture recorded.
pub fn assert_refresh_then_listing(requests: &[RecordedRequest]) {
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

/// Reads the raw encrypted credential file below `root` with a capability.
///
/// # Errors
///
/// Returns the capability open or read failure.
pub fn read_credential_bytes(root: &Utf8Path) -> Result<Vec<u8>, Box<dyn Error>> {
    let directory = cap_std::fs_utf8::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    Ok(directory.read(repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE)?)
}

/// Commits one `Ready` user credential without a witness and returns the
/// encrypted record bytes for an unchanged-store comparison.
///
/// # Errors
///
/// Returns the store, lease, clock, or read failure.
pub fn store_user_credential_without_witness(
    root: &Utf8Path,
    secret: &str,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let now = SystemWallClock.now()?;
    let lifetime = CredentialLifetime {
        access: Some(std::time::Duration::from_secs(3_600)),
        refresh: None,
    };
    let metadata =
        CredentialMetadata::new(CredentialGeneration::from_u128(1), now, lifetime, false);
    let lease = store.acquire_lease()?;
    lease.store(
        &ReadyCredential {
            credential: IssuedCredential {
                access_token: AccessToken::new(secret, ["repo"]),
                refresh_token: None,
                lifetime,
            },
            metadata,
        },
        std::time::Instant::now() + std::time::Duration::from_secs(30),
    )?;
    drop(lease);
    read_credential_bytes(root)
}

/// A reversible encryptor that counts how often the composition encrypts or
/// decrypts the stored record.
#[derive(Clone, Debug)]
pub struct CountingEncryptor {
    /// Encrypt attempts observed so far.
    encrypts: Arc<AtomicUsize>,
    /// Decrypt attempts observed so far.
    decrypts: Arc<AtomicUsize>,
}

impl CountingEncryptor {
    /// Creates a counting encryptor with fresh counters.
    #[must_use]
    pub fn new() -> Self {
        Self {
            encrypts: Arc::new(AtomicUsize::new(0)),
            decrypts: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Returns the number of encrypt attempts observed.
    #[must_use]
    pub fn encrypts(&self) -> usize { self.encrypts.load(Ordering::SeqCst) }

    /// Returns the number of decrypt attempts observed.
    #[must_use]
    pub fn decrypts(&self) -> usize { self.decrypts.load(Ordering::SeqCst) }
}

impl CredentialEncryptor for CountingEncryptor {
    type Error = io::Error;

    fn encrypt(
        &self,
        plaintext: &[u8],
        deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        self.encrypts.fetch_add(1, Ordering::SeqCst);
        ReversibleEncryptor.encrypt(plaintext, deadline)
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        self.decrypts.fetch_add(1, Ordering::SeqCst);
        ReversibleEncryptor.decrypt(ciphertext, deadline)
    }
}
