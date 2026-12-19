//! Unit tests for the lifecycle operation's order of checks and recovery.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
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
use thiserror::Error;

use super::{
    EnsureMode,
    LifecycleFailure,
    LifecycleRequest,
    LifecycleRuntime,
    NeverCancelled,
    WitnessRegistry,
    ensure_usable_token,
    report_rejection,
    session::{
        CommittedCredential,
        CredentialHttp,
        CredentialSession,
        HttpError,
        LoadedCredential,
        RefreshOutcome,
        ValidationOutcome,
    },
};
use crate::github_device_flow::{DeviceFlowApi, DeviceLoginPrompt, Sleeper};

/// A failure returned by the fake session.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("the fake session failed")]
struct FakeStoreError;

/// A failure returned by the fake device-flow adapter.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("the fake device flow failed")]
struct FakeDeviceError;

/// The session error and device-flow error types used by these tests.
type Failure = LifecycleFailure<FakeStoreError, FakeDeviceError>;

/// An in-memory credential session.
struct FakeSession {
    /// Current durable record.
    state: RefCell<LoadedCredential>,
    /// Records committed in order.
    commits: RefCell<Vec<CommittedCredential>>,
    /// Number of successful commits allowed before one fails.
    fail_after: Cell<Option<usize>>,
}

impl FakeSession {
    /// Creates a session holding one record.
    fn new(state: LoadedCredential) -> Self {
        Self {
            state: RefCell::new(state),
            commits: RefCell::new(Vec::new()),
            fail_after: Cell::new(None),
        }
    }

    /// Fails the commit after `successes` successful commits.
    fn fail_after(&self, successes: usize) { self.fail_after.set(Some(successes)); }

    /// Returns the statuses committed so far.
    fn committed_statuses(&self) -> Vec<CredentialStatus> {
        self.commits
            .borrow()
            .iter()
            .map(|record| record.status)
            .collect()
    }
}

impl CredentialSession for FakeSession {
    type Error = FakeStoreError;

    fn load(&self) -> Result<LoadedCredential, Self::Error> { Ok(self.state.borrow().clone()) }

    fn commit(&self, record: &CommittedCredential) -> Result<(), Self::Error> {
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

    fn preserve_corrupt(&self) -> Result<(), Self::Error> { Ok(()) }
}

/// An HTTP boundary that returns queued outcomes and records its calls.
#[derive(Default)]
struct FakeHttp {
    /// Queued validation outcomes.
    validations: RefCell<VecDeque<Result<ValidationOutcome, HttpError>>>,
    /// Queued refresh outcomes.
    refreshes: RefCell<VecDeque<Result<RefreshOutcome, HttpError>>>,
    /// Calls made, in order.
    calls: RefCell<Vec<&'static str>>,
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

/// A device-flow adapter that approves after one poll.
struct FakeDeviceApi {
    /// Authorization requests made.
    requests: Cell<u32>,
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
        Ok(TokenPollOutcome::Authorized(issued("gho_new")))
    }
}

/// A fixed monotonic clock.
struct TestClock {
    /// The instant every call returns.
    now: Instant,
}

impl MonotonicClock for TestClock {
    fn now(&self) -> Instant { self.now }
}

/// A fixed wall clock that can be made to fail.
struct TestWall {
    /// The instant every call returns.
    now: Cell<UnixSeconds>,
    /// Whether the wall clock is unusable.
    failing: bool,
}

impl WallClock for TestWall {
    fn now(&self) -> Result<UnixSeconds, ClockError> {
        if self.failing {
            return Err(ClockError::BeforeEpoch);
        }
        Ok(self.now.get())
    }
}

/// A generation source returning successive values, optionally failing.
struct CountingGenerations {
    /// Next value.
    next: Cell<u128>,
    /// Whether generation allocation fails.
    failing: bool,
}

impl GenerationSource for CountingGenerations {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        if self.failing {
            return Err(GenerationError::Unavailable);
        }
        let value = self.next.get();
        self.next.set(value.saturating_add(1));
        Ok(CredentialGeneration::from_u128(value))
    }
}

/// A sleeper that returns immediately.
struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// Builds an issued credential, carrying a refresh token when asked.
fn issued_credential(secret: &str, refresh: bool) -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: refresh.then(|| RefreshToken::new("ghr_refresh")),
        lifetime: CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: refresh.then(|| Duration::from_secs(600)),
        },
    }
}

/// Builds an issued credential with a refresh token.
fn issued_with_refresh(secret: &str) -> IssuedCredential { issued_credential(secret, true) }

/// Builds an issued credential without a refresh token.
fn issued(secret: &str) -> IssuedCredential { issued_credential(secret, false) }

/// Builds metadata for a credential issued at `issued_at`.
fn metadata(generation: u128, issued_at: i64, refresh: bool) -> CredentialMetadata {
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

/// Builds a ready record.
fn ready(credential: IssuedCredential, metadata: CredentialMetadata) -> LoadedCredential {
    LoadedCredential::Versioned {
        status: CredentialStatus::Ready,
        credential,
        metadata,
    }
}

/// The harness bundling every fake adapter.
struct Harness {
    /// Durable session.
    session: FakeSession,
    /// HTTP boundary.
    http: FakeHttp,
    /// Device-flow adapter.
    device: FakeDeviceApi,
    /// Monotonic clock.
    clock: TestClock,
    /// Wall clock.
    wall: TestWall,
    /// Generation source.
    generations: CountingGenerations,
    /// Witness registry.
    witnesses: WitnessRegistry,
    /// Cancellation source.
    cancellation: NeverCancelled,
    /// Sleeper.
    sleeper: NoSleep,
}

impl Harness {
    /// Builds a harness over one durable record at wall time `now`.
    fn new(state: LoadedCredential, now: i64) -> Self {
        Self {
            session: FakeSession::new(state),
            http: FakeHttp::default(),
            device: FakeDeviceApi {
                requests: Cell::new(0),
            },
            clock: TestClock {
                now: Instant::now(),
            },
            wall: TestWall {
                now: Cell::new(UnixSeconds::new(now)),
                failing: false,
            },
            generations: CountingGenerations {
                next: Cell::new(1_000),
                failing: false,
            },
            witnesses: WitnessRegistry::new(),
            cancellation: NeverCancelled,
            sleeper: NoSleep,
        }
    }

    /// Returns a runtime borrowing the fake adapters.
    fn runtime(&self) -> LifecycleRuntime<'_, FakeHttp, FakeDeviceApi, NoSleep> {
        self.runtime_with_witnesses(&self.witnesses)
    }

    /// Returns a runtime using an independent witness registry.
    fn runtime_with_witnesses<'a>(
        &'a self,
        witnesses: &'a WitnessRegistry,
    ) -> LifecycleRuntime<'a, FakeHttp, FakeDeviceApi, NoSleep> {
        LifecycleRuntime {
            http: &self.http,
            device_api: &self.device,
            sleeper: &self.sleeper,
            clock: &self.clock,
            wall: &self.wall,
            generations: &self.generations,
            witnesses,
            cancellation: &self.cancellation,
        }
    }

    /// Runs one non-interactive invocation.
    fn run(&self) -> Result<super::IssuedUserToken, Failure> {
        self.run_mode(&EnsureMode::NonInteractive)
    }

    /// Runs one invocation in the supplied mode.
    fn run_mode(&self, mode: &EnsureMode<'_>) -> Result<super::IssuedUserToken, Failure> {
        self.run_request(mode, Some(ClientId::new("client")))
    }

    /// Runs one invocation with the supplied client identifier.
    fn run_request(
        &self,
        mode: &EnsureMode<'_>,
        client_id: Option<ClientId>,
    ) -> Result<super::IssuedUserToken, Failure> {
        let request = LifecycleRequest {
            client_id,
            scopes: vec!["repo".to_owned()],
        };
        ensure_usable_token(&self.runtime(), &self.session, &request, mode)
    }

    /// Makes the next generation allocation fail.
    fn fail_generation(&mut self) { self.generations.failing = true; }

    /// Makes the next wall-clock read fail.
    fn fail_wall(&mut self) { self.wall.failing = true; }
}

mod architecture_cases;
mod emission_cases;
mod event_cases;
mod operation_cases;
mod recovery_cases;
mod rejection_cases;
