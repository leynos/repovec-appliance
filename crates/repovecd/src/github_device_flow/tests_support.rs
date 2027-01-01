//! Test doubles shared by the device-flow orchestration tests.
//!
//! They provide deterministic clocks, sleepers, APIs, and credential stores.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    DeviceCode,
    IssuedCredential,
    TokenPollOutcome,
    UserCode,
    lifecycle::{
        ClockError,
        CredentialGeneration,
        CredentialLifetime,
        GenerationError,
        GenerationSource,
        ReadyCredential,
        UnixSeconds,
        WallClock,
    },
};
use thiserror::Error;

use super::super::{DeviceAuthorization, DeviceFlowApi, Sleeper, TokenStore};

/// Builds an issued credential with one access token and no refresh token.
pub(super) fn issued(secret: &str) -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: None,
        lifetime: CredentialLifetime::default(),
    }
}

pub(super) struct FakeApi {
    outcomes: RefCell<Vec<TokenPollOutcome>>,
    expires_in: Duration,
    events: Option<Rc<RefCell<Vec<&'static str>>>>,
    request_error: Option<FakeApiError>,
    poll_error: Option<FakeApiError>,
    device_code_requests: Cell<u32>,
    poll_requests: Cell<u32>,
}

impl FakeApi {
    pub(super) fn new(outcomes: Vec<TokenPollOutcome>) -> Self {
        Self {
            outcomes: RefCell::new(outcomes),
            expires_in: Duration::from_mins(15),
            events: None,
            request_error: None,
            poll_error: None,
            device_code_requests: Cell::new(0),
            poll_requests: Cell::new(0),
        }
    }

    /// Returns how many device-code requests this fake has received.
    pub(super) fn device_code_requests(&self) -> u32 { self.device_code_requests.get() }

    /// Returns how many token-poll requests this fake has received.
    pub(super) fn poll_requests(&self) -> u32 { self.poll_requests.get() }

    pub(super) fn with_expires_in(mut self, expires_in: Duration) -> Self {
        self.expires_in = expires_in;
        self
    }

    pub(super) fn with_events(mut self, events: Rc<RefCell<Vec<&'static str>>>) -> Self {
        self.events = Some(events);
        self
    }

    pub(super) fn request_fails(error: FakeApiError) -> Self {
        Self {
            request_error: Some(error),
            ..Self::new(Vec::new())
        }
    }

    pub(super) fn poll_fails(error: FakeApiError) -> Self {
        Self {
            poll_error: Some(error),
            ..Self::new(Vec::new())
        }
    }
}

impl DeviceFlowApi for FakeApi {
    type Error = FakeApiError;

    fn request_device_code(
        &self,
        _client_id: &ClientId,
        _scopes: &[String],
        _timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        self.device_code_requests
            .set(self.device_code_requests.get().saturating_add(1));
        if let Some(error) = self.request_error {
            return Err(error);
        }
        Ok(DeviceAuthorization {
            device_code: DeviceCode::new("device"),
            user_code: UserCode::new("ABCD-1234"),
            verification_uri: "https://github.com/login/device".to_owned(),
            expires_in: self.expires_in,
            interval: Duration::from_secs(5),
        })
    }

    fn poll_token(
        &self,
        _client_id: &ClientId,
        _authorization: &DeviceAuthorization,
        _timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        self.poll_requests
            .set(self.poll_requests.get().saturating_add(1));
        if let Some(events) = &self.events {
            events.borrow_mut().push("poll");
        }
        if let Some(error) = self.poll_error {
            return Err(error);
        }
        Ok(self.outcomes.borrow_mut().remove(0))
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub(super) enum FakeApiError {
    #[error("request failed")]
    Request,
    #[error("poll failed")]
    Poll,
}

pub(super) struct FakeStore {
    pub(super) credentials: RefCell<Vec<ReadyCredential>>,
    error: Option<FakeStoreError>,
}

impl FakeStore {
    pub(super) fn new() -> Self {
        Self {
            credentials: RefCell::new(Vec::new()),
            error: None,
        }
    }

    pub(super) fn failing(error: FakeStoreError) -> Self {
        Self {
            credentials: RefCell::new(Vec::new()),
            error: Some(error),
        }
    }
}

impl TokenStore for FakeStore {
    type Error = FakeStoreError;

    fn store(
        &self,
        credential: &ReadyCredential,
        _deadline: std::time::Instant,
    ) -> Result<(), Self::Error> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.credentials.borrow_mut().push(credential.clone());
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub(super) enum FakeStoreError {
    #[error("store failed")]
    Store,
}

/// Wall clock fixed at one instant.
pub(super) struct FixedWallClock {
    pub(super) now: UnixSeconds,
}

impl WallClock for FixedWallClock {
    fn now(&self) -> Result<UnixSeconds, ClockError> { Ok(self.now) }
}

/// Wall clock that fails, as an unusable system clock would.
pub(super) struct FailingWallClock;

impl WallClock for FailingWallClock {
    fn now(&self) -> Result<UnixSeconds, ClockError> { Err(ClockError::BeforeEpoch) }
}

/// Generation source returning successive values from a starting point.
pub(super) struct CountingGenerations {
    next: std::cell::Cell<u128>,
}

impl CountingGenerations {
    pub(super) fn starting_at(start: u128) -> Self {
        Self {
            next: std::cell::Cell::new(start),
        }
    }
}

impl GenerationSource for CountingGenerations {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        let value = self.next.get();
        self.next.set(value.saturating_add(1));
        Ok(CredentialGeneration::from_u128(value))
    }
}

/// Generation source that fails, as an unavailable random source would.
pub(super) struct FailingGenerations;

impl GenerationSource for FailingGenerations {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        Err(GenerationError::Unavailable)
    }
}

pub(super) struct RecordingSleeper {
    pub(super) sleeps: RefCell<Vec<Duration>>,
    pub(super) events: Option<Rc<RefCell<Vec<&'static str>>>>,
}

impl Sleeper for RecordingSleeper {
    fn sleep(&self, duration: Duration) {
        if let Some(events) = &self.events {
            events.borrow_mut().push("sleep");
        }
        self.sleeps.borrow_mut().push(duration);
    }
}
