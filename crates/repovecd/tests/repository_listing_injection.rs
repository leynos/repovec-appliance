//! Injection seam tests for the listing command's lifecycle-backed source.
//!
//! The production source builds its adapters once and injects them into the
//! same acquisition path. These tests replace every adapter with a fake so a
//! refresh and its generation prove the composition uses the supplied seams
//! instead of constructing clocks, random sources, or HTTP clients internally.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    DeviceAuthorization,
    IssuedCredential,
    TokenPollOutcome,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        GenerationError,
        GenerationSource,
        ReadyCredential,
        RefreshToken,
        UnixSeconds,
        WallClock,
    },
};
use repovecd::{
    github_device_flow::{DeviceFlowApi, MonotonicClock, Sleeper, TokenStore},
    github_token_lifecycle::{
        Cancellation,
        CredentialHttp,
        HttpError,
        RefreshOutcome,
        SystemWallClock,
        ValidationOutcome,
        WitnessRegistry,
    },
    github_token_store::{CredentialEncryptor, EncryptedGitHubTokenStore},
    repository_listing_command::{
        EncryptedUserTokens,
        LifecycleCategory,
        UserCredentialSource,
        UserTokenAdapters,
    },
};

/// A reversible test encryptor that provides no cryptographic security.
#[derive(Clone, Copy)]
struct ReversibleEncryptor;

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

/// Builds a temporary store root.
fn store_root() -> Result<(tempfile::TempDir, Utf8PathBuf), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let root = Utf8PathBuf::try_from(directory.path().to_path_buf())?;
    Ok((directory, root))
}

/// Stores a prepared ready credential into the store under `root`.
fn commit_ready(
    root: &Utf8Path,
    credential: IssuedCredential,
    metadata: CredentialMetadata,
) -> Result<(), Box<dyn std::error::Error>> {
    let store = EncryptedGitHubTokenStore::open(root, ReversibleEncryptor)?;
    let lease = store.acquire_lease()?;
    lease.store(
        &ReadyCredential {
            credential,
            metadata,
        },
        std::time::Instant::now() + Duration::from_secs(30),
    )?;
    Ok(())
}

/// Stores an expired credential that still carries a refresh credential.
fn store_expired_refreshable_token(
    root: &Utf8Path,
    secret: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let now = SystemWallClock.now()?;
    let issued_at = UnixSeconds::new(now.get().saturating_sub(120));
    let lifetime = CredentialLifetime {
        access: Some(Duration::from_secs(60)),
        refresh: Some(Duration::from_secs(600)),
    };
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(2),
        issued_at,
        lifetime,
        true,
    );
    let credential = IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: Some(RefreshToken::new("ghr_old")),
        lifetime,
    };
    commit_ready(root, credential, metadata)
}

/// Stores a valid unexpired credential without an in-process witness.
fn store_valid_token_without_witness(
    root: &Utf8Path,
    secret: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let now = SystemWallClock.now()?;
    let lifetime = CredentialLifetime {
        access: Some(Duration::from_secs(3_600)),
        refresh: None,
    };
    let metadata =
        CredentialMetadata::new(CredentialGeneration::from_u128(1), now, lifetime, false);
    let credential = IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: None,
        lifetime,
    };
    commit_ready(root, credential, metadata)
}

/// Counters shared with a fake HTTP boundary after it is moved into adapters.
#[derive(Clone, Default)]
struct HttpCalls {
    /// Refresh calls observed.
    refreshes: Arc<AtomicUsize>,
    /// Validation calls observed.
    validations: Arc<AtomicUsize>,
}

impl HttpCalls {
    /// Returns the refresh count.
    fn refreshes(&self) -> usize { self.refreshes.load(Ordering::SeqCst) }

    /// Returns the validation count.
    fn validations(&self) -> usize { self.validations.load(Ordering::SeqCst) }
}

/// HTTP boundary that records calls and issues a fixed replacement token.
struct RecordingHttp {
    /// Shared call counters.
    calls: HttpCalls,
}

impl CredentialHttp for RecordingHttp {
    fn refresh(
        &self,
        _client_id: &ClientId,
        _refresh_token: &RefreshToken,
        _timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        self.calls.refreshes.fetch_add(1, Ordering::SeqCst);
        Ok(RefreshOutcome::Refreshed(IssuedCredential {
            access_token: AccessToken::new("gho_injected", ["repo"]),
            refresh_token: Some(RefreshToken::new("ghr_injected")),
            lifetime: CredentialLifetime {
                access: Some(Duration::from_secs(3_600)),
                refresh: Some(Duration::from_secs(600)),
            },
        }))
    }

    fn validate(
        &self,
        _token: &AccessToken,
        _timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        self.calls.validations.fetch_add(1, Ordering::SeqCst);
        Ok(ValidationOutcome::Accepted)
    }
}

/// Builds the error for a device-flow call that must not happen.
fn unexpected_device_flow(action: &str) -> std::io::Error {
    std::io::Error::other(format!(
        "device flow must not {action} in an injected refresh test"
    ))
}

/// Device-flow boundary that fails if an unexpected login runs.
struct UnusedDeviceApi;

impl DeviceFlowApi for UnusedDeviceApi {
    type Error = std::io::Error;

    fn request_device_code(
        &self,
        _client_id: &ClientId,
        _scopes: &[String],
        _timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        Err(unexpected_device_flow("run"))
    }

    fn poll_token(
        &self,
        _client_id: &ClientId,
        _authorization: &DeviceAuthorization,
        _timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        Err(unexpected_device_flow("poll"))
    }
}

/// Monotonic clock frozen at a fixed instant.
struct FixedMonotonicClock {
    /// Instant returned by every read.
    now: Instant,
}

impl MonotonicClock for FixedMonotonicClock {
    fn now(&self) -> Instant { self.now }
}

/// Random source returning one known generation.
struct FixedGeneration;

impl GenerationSource for FixedGeneration {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        Ok(CredentialGeneration::from_u128(42))
    }
}

/// Sleeper that never waits.
struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// Cancellation source that never fires for this deterministic test.
struct NeverCancel;

impl Cancellation for NeverCancel {
    fn is_cancelled(&self) -> bool { false }
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn acquisition_uses_every_injected_adapter_and_commits_its_generation()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
    store_expired_refreshable_token(&root, "gho_old")?;
    let calls = HttpCalls::default();
    let source = EncryptedUserTokens::with_adapters(
        WitnessRegistry::new(),
        Some(ClientId::new("client")),
        UserTokenAdapters {
            encryptor: ReversibleEncryptor,
            http: RecordingHttp {
                calls: calls.clone(),
            },
            device_api: UnusedDeviceApi,
            clock: FixedMonotonicClock {
                now: Instant::now(),
            },
            wall: SystemWallClock,
            generations: FixedGeneration,
            sleeper: NoSleep,
            cancellation: NeverCancel,
        },
    );

    let issued = source.run_credential_lifecycle(&root)?;

    assert_eq!(
        issued.token.secret(),
        "gho_injected",
        "the composition must use the injected HTTP replacement token"
    );
    assert_eq!(
        issued.generation,
        CredentialGeneration::from_u128(42),
        "the refreshed record must carry the injected generation"
    );
    assert_eq!(
        calls.refreshes(),
        1,
        "an expired refreshable credential must refresh once through the injected HTTP"
    );
    assert_eq!(
        calls.validations(),
        0,
        "an expired refreshable credential must not validate first"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn report_rejection_clears_a_witness_before_failing_to_open_the_store()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = store_root()?;
    store_valid_token_without_witness(&root, "gho_witness")?;
    let generation = CredentialGeneration::from_u128(1);
    let witnesses = WitnessRegistry::new();
    witnesses.mark(generation, Instant::now())?;
    let calls = HttpCalls::default();
    let source = EncryptedUserTokens::with_adapters(
        witnesses.clone(),
        None,
        UserTokenAdapters {
            encryptor: ReversibleEncryptor,
            http: RecordingHttp {
                calls: calls.clone(),
            },
            device_api: UnusedDeviceApi,
            clock: FixedMonotonicClock {
                now: Instant::now(),
            },
            wall: SystemWallClock,
            generations: FixedGeneration,
            sleeper: NoSleep,
            cancellation: NeverCancel,
        },
    );

    let failure = source
        .report_rejection(&root.join("missing-store"), generation)
        .expect_err("opening a missing store must fail");

    assert_eq!(
        failure,
        LifecycleCategory::Storage,
        "a failed store open must report storage"
    );
    assert!(
        witnesses.witnessed_at(generation)?.is_none(),
        "a failed store open must not leave the rejected witness in place"
    );
    let issued = source.run_credential_lifecycle(&root)?;

    assert_eq!(
        calls.validations(),
        1,
        "the cleared witness must force live validation before release"
    );
    assert_eq!(
        issued.token.secret(),
        "gho_witness",
        "the validated credential must still be released to the caller"
    );
    assert_eq!(
        issued.generation,
        CredentialGeneration::from_u128(1),
        "the stored generation must be retained without a refresh"
    );
    Ok(())
}
