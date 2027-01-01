//! In-memory adapters for the lifecycle behavioural tests.
//!
//! They record calls, timeouts, and commits and can inject scripted failures.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    DeviceAuthorization,
    DeviceCode,
    IssuedCredential,
    TokenPollOutcome,
    UserCode,
    lifecycle::{
        ClockError,
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        GenerationError,
        GenerationSource,
        RefreshToken,
        UnixSeconds,
        WallClock,
    },
};
use repovecd::{
    github_device_flow::{DeviceFlowApi, Sleeper},
    github_token_lifecycle::{
        CommittedCredential,
        CredentialHttp,
        CredentialSession,
        HttpError,
        LifecycleFailure,
        LoadedCredential,
        RefreshOutcome,
        ValidationOutcome,
    },
};

/// A failure returned by the fake session.
#[derive(Clone, Copy, Debug, Eq, thiserror::Error, PartialEq)]
#[error("the fake session failed")]
pub struct FakeStoreError;

/// A failure returned by the fake device-flow adapter.
#[derive(Clone, Copy, Debug, Eq, thiserror::Error, PartialEq)]
#[error("the fake device flow failed")]
pub struct FakeDeviceError;

/// The failure type the world observes.
pub type Failure = LifecycleFailure<FakeStoreError, FakeDeviceError>;

/// The sentinel secret a secret-bearing source error carries.
pub const SENTINEL_SECRET: &str = "gho_sentinel_store_key";

/// A store failure whose own text carries a sentinel secret.
///
/// The operation's `Display` must not forward a source's message, so a
/// diagnostic built from this error proves that by construction: the text
/// would appear if the failure ever concatenated its source.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the backend rejected gho_sentinel_store_key")]
pub struct SentinelStoreError;

/// The failure type carrying a secret-bearing source for diagnostics tests.
pub type SentinelFailure = LifecycleFailure<SentinelStoreError, FakeDeviceError>;

/// An in-memory session.
pub(super) struct FakeSession {
    /// Current record.
    pub(super) state: RefCell<LoadedCredential>,
    /// Commits made, in order.
    pub(super) commits: RefCell<Vec<CommittedCredential>>,
    /// Successful commits allowed before one fails.
    pub(super) fail_after: Cell<Option<usize>>,
}

impl FakeSession {
    /// Creates a session over one record.
    pub(super) const fn new(state: LoadedCredential, fail_after: Option<usize>) -> Self {
        Self {
            state: RefCell::new(state),
            commits: RefCell::new(Vec::new()),
            fail_after: Cell::new(fail_after),
        }
    }

    /// Returns the committed statuses.
    pub(super) fn committed_statuses(&self) -> Vec<CredentialStatus> {
        self.commits
            .borrow()
            .iter()
            .map(|record| record.status)
            .collect()
    }

    /// Returns the current durable status.
    pub(super) fn status(&self) -> Option<CredentialStatus> {
        match &*self.state.borrow() {
            LoadedCredential::Versioned { status, .. } => Some(*status),
            LoadedCredential::Legacy(_) | LoadedCredential::Missing => None,
        }
    }

    /// Returns the current committed generation.
    pub(super) fn generation(&self) -> Option<u128> {
        match &*self.state.borrow() {
            LoadedCredential::Versioned { metadata, .. } => Some(metadata.generation.to_u128()),
            LoadedCredential::Legacy(_) | LoadedCredential::Missing => None,
        }
    }
}

impl CredentialSession for FakeSession {
    type Error = FakeStoreError;

    fn load(&self, _deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        Ok(self.state.borrow().clone())
    }

    fn commit(&self, record: &CommittedCredential, _deadline: Instant) -> Result<(), Self::Error> {
        if let Some(remaining) = self.fail_after.get() {
            if remaining == 0 {
                return Err(FakeStoreError);
            }
            self.fail_after.set(Some(remaining.saturating_sub(1)));
        }
        self.commits.borrow_mut().push(record.clone());
        *self.state.borrow_mut() = LoadedCredential::Versioned {
            status: record.status,
            credential: record.credential.clone(),
            metadata: record.metadata.clone(),
        };
        Ok(())
    }

    fn preserve_corrupt(&self, _deadline: Instant) -> Result<(), Self::Error> { Ok(()) }
}

/// A scripted HTTP boundary.
pub(super) struct FakeHttp {
    /// Queued validation outcomes.
    pub(super) validations: RefCell<VecDeque<Result<ValidationOutcome, HttpError>>>,
    /// Queued refresh outcomes.
    pub(super) refreshes: RefCell<VecDeque<Result<RefreshOutcome, HttpError>>>,
    /// Calls made, in order.
    pub(super) calls: RefCell<Vec<&'static str>>,
}

impl CredentialHttp for FakeHttp {
    fn refresh(
        &self,
        _client_id: &ClientId,
        _refresh_token: &RefreshToken,
        _timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        dequeue(&self.calls, &self.refreshes, "refresh")
    }

    fn validate(
        &self,
        _token: &AccessToken,
        _timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        dequeue(&self.calls, &self.validations, "validate")
    }
}

/// Records one call and returns the next queued outcome, or uncertainty.
fn dequeue<T>(
    calls: &RefCell<Vec<&'static str>>,
    queue: &RefCell<VecDeque<Result<T, HttpError>>>,
    label: &'static str,
) -> Result<T, HttpError> {
    calls.borrow_mut().push(label);
    queue
        .borrow_mut()
        .pop_front()
        .unwrap_or(Err(HttpError::Uncertain))
}

/// A device-flow adapter with a scripted approval.
pub(super) struct FakeDeviceApi {
    /// Whether polling is approved.
    pub(super) approved: bool,
    /// Authorization requests made.
    pub(super) requests: Cell<u32>,
    /// Ordered prompt and poll observations.
    pub(super) events: Rc<RefCell<Vec<&'static str>>>,
}

impl DeviceFlowApi for FakeDeviceApi {
    type Error = FakeDeviceError;

    fn request_device_code(
        &self,
        _client_id: &ClientId,
        _scopes: &[String],
        _timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        self.requests.set(self.requests.get().saturating_add(1));
        Ok(DeviceAuthorization {
            device_code: DeviceCode::new("device"),
            user_code: UserCode::new("ABCD-1234"),
            verification_uri: "https://github.com/login/device".to_owned(),
            expires_in: Duration::from_mins(15),
            interval: Duration::from_secs(5),
        })
    }

    fn poll_token(
        &self,
        _client_id: &ClientId,
        _authorization: &DeviceAuthorization,
        _timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        self.events.borrow_mut().push("poll");
        if self.approved {
            Ok(TokenPollOutcome::Authorized(IssuedCredential {
                access_token: AccessToken::new("gho_new", ["repo"]),
                refresh_token: None,
                lifetime: CredentialLifetime {
                    access: Some(Duration::from_secs(60)),
                    refresh: None,
                },
            }))
        } else {
            Ok(TokenPollOutcome::AccessDenied)
        }
    }
}

/// A fixed monotonic clock.
pub(super) struct TestClock {
    /// Instant every call returns.
    pub(super) now: Instant,
}

impl MonotonicClock for TestClock {
    fn now(&self) -> Instant { self.now }
}

/// A fixed wall clock.
pub(super) struct TestWall {
    /// Instant every call returns.
    pub(super) now: Cell<UnixSeconds>,
}

impl WallClock for TestWall {
    fn now(&self) -> Result<UnixSeconds, ClockError> { Ok(self.now.get()) }
}

/// A counting generation source.
pub(super) struct CountingGenerations {
    /// Next value.
    pub(super) next: Cell<u128>,
}

impl GenerationSource for CountingGenerations {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        let value = self.next.get();
        self.next.set(value.saturating_add(1));
        Ok(CredentialGeneration::from_u128(value))
    }
}

/// A sleeper that returns immediately.
pub(super) struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// Builds the issued credential a scenario stores.
pub(super) fn issued(refresh: bool) -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new("gho_old", ["repo"]),
        refresh_token: refresh.then(|| RefreshToken::new("ghr_old")),
        lifetime: CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: refresh.then(|| Duration::from_secs(600)),
        },
    }
}

/// Builds metadata for the stored credential.
pub(super) fn metadata(generation: u128, issued_at: i64, refresh: bool) -> CredentialMetadata {
    CredentialMetadata::new(
        CredentialGeneration::from_u128(generation),
        UnixSeconds::new(issued_at),
        CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: refresh.then(|| Duration::from_secs(600)),
        },
        refresh,
    )
}

/// Maps a failure onto its stable category.
pub(super) const fn category(failure: &Failure) -> &'static str {
    match failure {
        LifecycleFailure::Busy => "busy",
        LifecycleFailure::ReauthenticationRequired => "reauthentication_required",
        LifecycleFailure::Retryable => "retryable",
        LifecycleFailure::Storage(_) => "storage",
        LifecycleFailure::Policy(_) => "policy",
        LifecycleFailure::Terminal(_) => "terminal",
        LifecycleFailure::DeviceFlowOAuth(_) => "device_flow_oauth",
        LifecycleFailure::Configuration(_) => "configuration",
        LifecycleFailure::Cancelled => "cancelled",
        LifecycleFailure::BudgetExceeded => "budget_exceeded",
    }
}
