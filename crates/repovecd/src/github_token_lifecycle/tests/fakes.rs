//! Test doubles shared by the lifecycle operation tests.
//!
//! They record timeouts, calls, and commits while supporting injected failures.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::Mutex,
    time::{Duration, Instant},
};

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    DeviceAuthorization,
    DeviceCode,
    TokenPollOutcome,
    UserCode,
    lifecycle::{
        ClockError,
        CredentialGeneration,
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
    super::{
        LifecycleFailure,
        session::{
            CommittedCredential,
            CredentialHttp,
            CredentialSession,
            HttpError,
            LoadedCredential,
            RefreshOutcome,
            ValidationOutcome,
        },
    },
    harness::issued,
};
use crate::github_device_flow::{DeviceFlowApi, Sleeper};

/// A failure returned by the fake session.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("the fake session failed")]
pub(crate) struct FakeStoreError;

/// A failure returned by the fake device-flow adapter.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("the fake device flow failed")]
pub(crate) struct FakeDeviceError;

/// The session error and device-flow error types used by these tests.
pub(crate) type Failure = LifecycleFailure<FakeStoreError, FakeDeviceError>;

/// An in-memory credential session.
pub(crate) struct FakeSession {
    /// Current durable record.
    pub(crate) state: RefCell<LoadedCredential>,
    /// Records committed in order.
    pub(crate) commits: RefCell<Vec<CommittedCredential>>,
    /// Number of successful commits allowed before one fails.
    pub(crate) fail_after: Cell<Option<usize>>,
    /// Current durable status shared with observers.
    pub(crate) current_status: Rc<Cell<Option<CredentialStatus>>>,
    /// Deadlines passed to each load call.
    pub(crate) load_deadlines: RefCell<Vec<Instant>>,
    /// Deadlines passed to each commit call.
    pub(crate) commit_deadlines: RefCell<Vec<Instant>>,
}

impl FakeSession {
    /// Creates a session holding one record.
    pub(crate) fn new(state: LoadedCredential) -> Self {
        let status = match &state {
            LoadedCredential::Versioned { status, .. } => Some(*status),
            LoadedCredential::Legacy(_) | LoadedCredential::Missing => None,
        };
        Self {
            state: RefCell::new(state),
            commits: RefCell::new(Vec::new()),
            fail_after: Cell::new(None),
            current_status: Rc::new(Cell::new(status)),
            load_deadlines: RefCell::new(Vec::new()),
            commit_deadlines: RefCell::new(Vec::new()),
        }
    }

    /// Returns a handle that observes the latest committed status.
    pub(crate) fn status_handle(&self) -> Rc<Cell<Option<CredentialStatus>>> {
        Rc::clone(&self.current_status)
    }

    /// Fails the commit after `successes` successful commits.
    pub(crate) fn fail_after(&self, successes: usize) { self.fail_after.set(Some(successes)); }

    /// Returns the statuses committed so far.
    pub(crate) fn committed_statuses(&self) -> Vec<CredentialStatus> {
        self.commits
            .borrow()
            .iter()
            .map(|record| record.status)
            .collect()
    }
}

impl CredentialSession for FakeSession {
    type Error = FakeStoreError;

    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        self.load_deadlines.borrow_mut().push(deadline);
        Ok(self.state.borrow().clone())
    }

    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error> {
        self.commit_deadlines.borrow_mut().push(deadline);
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
        self.current_status.set(Some(record.status));
        Ok(())
    }

    fn preserve_corrupt(&self, _deadline: Instant) -> Result<(), Self::Error> { Ok(()) }
}

/// An HTTP boundary that returns queued outcomes and records its calls.
pub(crate) struct FakeHttp {
    /// Queued validation outcomes.
    pub(crate) validations: RefCell<VecDeque<Result<ValidationOutcome, HttpError>>>,
    /// Queued refresh outcomes.
    pub(crate) refreshes: RefCell<VecDeque<Result<RefreshOutcome, HttpError>>>,
    /// Calls made, in order.
    pub(crate) calls: RefCell<Vec<&'static str>>,
    /// Latest durable status, observed when a refresh starts.
    pub(crate) session_status: Rc<Cell<Option<CredentialStatus>>>,
    /// Durable status observed at the last refresh request, if any.
    pub(crate) refresh_start_status: Cell<Option<CredentialStatus>>,
    /// Time limits passed to each refresh call.
    pub(crate) refresh_timeouts: RefCell<Vec<Duration>>,
    /// Time limits passed to each validate call.
    pub(crate) validate_timeouts: RefCell<Vec<Duration>>,
}

impl FakeHttp {
    /// Creates an HTTP fake observing the supplied durable status handle.
    pub(crate) fn new(session_status: Rc<Cell<Option<CredentialStatus>>>) -> Self {
        Self {
            validations: RefCell::new(VecDeque::new()),
            refreshes: RefCell::new(VecDeque::new()),
            calls: RefCell::new(Vec::new()),
            session_status,
            refresh_start_status: Cell::new(None),
            refresh_timeouts: RefCell::new(Vec::new()),
            validate_timeouts: RefCell::new(Vec::new()),
        }
    }
}

impl CredentialHttp for FakeHttp {
    fn refresh(
        &self,
        _client_id: &ClientId,
        _refresh_token: &RefreshToken,
        timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        self.refresh_timeouts.borrow_mut().push(timeout);
        self.refresh_start_status.set(self.session_status.get());
        dequeue(&self.calls, &self.refreshes, "refresh")
    }

    fn validate(
        &self,
        _token: &AccessToken,
        timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        self.validate_timeouts.borrow_mut().push(timeout);
        dequeue(&self.calls, &self.validations, "validate")
    }
}

/// Records one call and returns the next queued outcome, or uncertainty.
pub(crate) fn dequeue<T>(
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
pub(crate) struct FakeDeviceApi {
    /// Authorization requests made.
    pub(crate) requests: Cell<u32>,
    /// Token polls made.
    pub(crate) polls: Cell<u32>,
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
        self.polls.set(self.polls.get().saturating_add(1));
        Ok(TokenPollOutcome::Authorized(issued("gho_new")))
    }
}

/// A controllable monotonic clock.
pub(crate) struct TestClock {
    /// The instant every call returns.
    pub(crate) now: Mutex<Instant>,
}

impl MonotonicClock for TestClock {
    fn now(&self) -> Instant {
        *self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl TestClock {
    /// Advances the clock by `duration`.
    pub(crate) fn advance(&self, duration: Duration) {
        let mut now = self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *now += duration;
    }
}

/// A fixed wall clock that can be made to fail.
pub(crate) struct TestWall {
    /// The instant every call returns.
    pub(crate) now: Cell<UnixSeconds>,
    /// Whether the wall clock is unusable.
    pub(crate) failing: bool,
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
pub(crate) struct CountingGenerations {
    /// Next value.
    pub(crate) next: Cell<u128>,
    /// Whether generation allocation fails.
    pub(crate) failing: bool,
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
pub(crate) struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}
