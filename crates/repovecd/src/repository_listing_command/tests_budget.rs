//! Composition-root budget cases for the listing command's credential source.
//!
//! These tests exercise the production adapter assembly and prove that one
//! budget starts before opening the store and acquiring its lease, so a
//! stalled filesystem or an exhausted budget fails before any network or
//! credential step starts.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use camino::Utf8PathBuf;
use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    DeviceAuthorization,
    IssuedCredential,
    TokenPollOutcome,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        GenerationError,
        GenerationSource,
        RefreshToken,
    },
};

use super::{
    CredentialError,
    EncryptedUserTokens,
    LifecycleCategory,
    UserCredentialSource,
    UserTokenAdapters,
    production::{lease_category, store_open_category},
};
use crate::{
    github_device_flow::DeviceFlowApi,
    github_token_lifecycle::{
        Cancellation,
        CredentialHttp,
        HttpError,
        RefreshOutcome,
        SystemWallClock,
        ValidationOutcome,
        WitnessRegistry,
    },
    github_token_store::{
        CredentialEncryptor,
        EncryptedGitHubTokenStore,
        LeaseError,
        StorageTimeout,
    },
};

/// A reversible test encryptor that provides no cryptographic security.
#[derive(Clone, Copy)]
struct ReversibleEncryptor;

impl CredentialEncryptor for ReversibleEncryptor {
    type Error = io::Error;

    fn encrypt(&self, plaintext: &[u8], _deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = plaintext.to_vec();
        ciphertext.reverse();
        Ok(ciphertext)
    }

    fn decrypt(&self, ciphertext: &[u8], _deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        let mut plaintext = ciphertext.to_vec();
        plaintext.reverse();
        Ok(plaintext)
    }
}

/// A monotonic clock frozen at one instant.
struct FrozenClock {
    /// Instant returned by every read.
    now: Instant,
}

impl MonotonicClock for FrozenClock {
    fn now(&self) -> Instant { self.now }
}

/// A generation source that the composition must not call before a grant.
struct UnusedGenerations;

impl GenerationSource for UnusedGenerations {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        Err(GenerationError::Unavailable)
    }
}

/// An HTTP boundary that counts every call without performing one.
#[derive(Clone, Default)]
struct CountingHttp {
    /// Refresh calls observed.
    refreshes: Arc<AtomicUsize>,
    /// Validation calls observed.
    validations: Arc<AtomicUsize>,
}

impl CredentialHttp for CountingHttp {
    fn refresh(
        &self,
        _client_id: &ClientId,
        _refresh_token: &RefreshToken,
        _timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        Ok(RefreshOutcome::Refreshed(IssuedCredential {
            access_token: AccessToken::new("gho_unexpected", ["repo"]),
            refresh_token: None,
            lifetime: CredentialLifetime::default(),
        }))
    }

    fn validate(
        &self,
        _token: &AccessToken,
        _timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        self.validations.fetch_add(1, Ordering::SeqCst);
        Ok(ValidationOutcome::Accepted)
    }
}

/// Builds the error for a device-flow call that a budget case must not reach.
fn unused_device_call(operation: &str) -> io::Error {
    io::Error::other(format!("device flow must not {operation} in a budget case"))
}

/// A device-flow boundary that must not be reached before a grant.
struct UnusedDeviceApi;

impl DeviceFlowApi for UnusedDeviceApi {
    type Error = io::Error;

    fn request_device_code(
        &self,
        _client_id: &ClientId,
        _scopes: &[String],
        _timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        Err(unused_device_call("start"))
    }

    fn poll_token(
        &self,
        _client_id: &ClientId,
        _authorization: &DeviceAuthorization,
        _timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        Err(unused_device_call("poll"))
    }
}

/// A sleeper that returns immediately.
struct NoSleep;

impl crate::github_device_flow::Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// A cancellation source that never fires.
struct NeverCancel;

impl Cancellation for NeverCancel {
    fn is_cancelled(&self) -> bool { false }
}

/// Returns the bounded category of a credential error.
fn category(error: &CredentialError) -> LifecycleCategory {
    match error {
        CredentialError::UserStore { category, .. } => *category,
        CredentialError::StandardInput { .. } => LifecycleCategory::Storage,
    }
}

/// Builds a temporary store root.
fn temp_root() -> Result<(tempfile::TempDir, Utf8PathBuf), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let root = Utf8PathBuf::try_from(directory.path().to_path_buf())?;
    Ok((directory, root))
}

/// Production-shaped credential source used by the budget tests.
type TestSource = EncryptedUserTokens<
    UserTokenAdapters<
        ReversibleEncryptor,
        CountingHttp,
        UnusedDeviceApi,
        FrozenClock,
        SystemWallClock,
        UnusedGenerations,
        NoSleep,
        NeverCancel,
    >,
>;

/// Builds a production-shaped source with the supplied clock and call counters.
fn source(now: Instant, http: CountingHttp, witnesses: WitnessRegistry) -> TestSource {
    EncryptedUserTokens::with_adapters(
        witnesses,
        Some(ClientId::new("client")),
        UserTokenAdapters {
            encryptor: ReversibleEncryptor,
            http,
            device_api: UnusedDeviceApi,
            clock: FrozenClock { now },
            wall: SystemWallClock,
            generations: UnusedGenerations,
            sleeper: NoSleep,
            cancellation: NeverCancel,
        },
    )
}

/// Runs the production source against `target` and asserts the bounded
/// failure category without any validation or refresh request.
fn assert_rejected_without_http(
    target: &camino::Utf8Path,
    http: &CountingHttp,
    expected: LifecycleCategory,
    context: &str,
) {
    let Err(failure) = source(Instant::now(), http.clone(), WitnessRegistry::new())
        .run_credential_lifecycle(target)
    else {
        panic!("{context}: the source returned a credential");
    };

    assert_eq!(category(&failure), expected, "{context}, got {failure:?}");
    assert_eq!(
        http.validations.load(Ordering::SeqCst) + http.refreshes.load(Ordering::SeqCst),
        0,
        "no HTTP request may start before a rejected storage precondition"
    );
}

#[test]
fn a_missing_store_reports_storage_without_validation() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = temp_root()?;
    let http = CountingHttp::default();

    assert_rejected_without_http(
        &root.join("missing"),
        &http,
        LifecycleCategory::Storage,
        "opening a missing store root must fail before any lifecycle step",
    );
    Ok(())
}

#[test]
fn a_busy_lease_rejects_before_validation() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, root) = temp_root()?;
    let store = EncryptedGitHubTokenStore::open(&root, ReversibleEncryptor)?;
    let held = store.acquire_lease()?;
    let http = CountingHttp::default();

    assert_rejected_without_http(
        &root,
        &http,
        LifecycleCategory::Busy,
        "a held lease must stop the production source before loading",
    );
    drop(held);
    Ok(())
}

#[test]
fn bounded_storage_failures_keep_their_public_categories() {
    assert_eq!(
        lease_category(&LeaseError::TimedOut(StorageTimeout)),
        LifecycleCategory::BudgetExceeded,
        "a bounded lease timeout must map to budget-exceeded"
    );
    assert_eq!(
        lease_category(&LeaseError::Busy),
        LifecycleCategory::Busy,
        "a busy lease must map to busy"
    );
    assert_eq!(
        lease_category(&LeaseError::Open(io::Error::other("open"))),
        LifecycleCategory::Storage,
        "a lock-open failure must map to storage"
    );
    assert_eq!(
        lease_category(&LeaseError::Lock(io::Error::other("lock"))),
        LifecycleCategory::Storage,
        "a lock failure must map to storage"
    );
    assert_eq!(
        category(&store_open_category("open failed")),
        LifecycleCategory::Storage,
        "a bounded store-open failure must map to storage"
    );
}
