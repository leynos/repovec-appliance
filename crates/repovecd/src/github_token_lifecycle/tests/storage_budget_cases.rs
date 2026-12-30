//! Storage-budget propagation and device-flow extension cases.
//!
//! These cases record the step limits passed to storage, HTTP, and device-flow
//! boundaries. They prove storage calls receive the smaller of the fixed
//! storage limit and remaining budget, an exhausted budget never starts a
//! load, and a device authorization extends the budget by its advertised
//! lifetime rather than the full extension cap.

use std::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    AccessToken,
    DeviceAuthorization,
    DeviceCode,
    IssuedCredential,
    TokenPollOutcome,
    UserCode,
    lifecycle::CredentialLifetime,
};

use super::*;
use crate::{github_device_flow::DeviceFlowApi, github_token_lifecycle::budget::STORAGE_TIMEOUT};

/// A session wrapper that advances the monotonic clock during load.
struct DelayedLoad<'a> {
    /// Wrapped session.
    inner: &'a FakeSession,
    /// Clock to advance.
    clock: &'a TestClock,
    /// Amount by which to advance after load returns.
    advance: Duration,
}

impl CredentialSession for DelayedLoad<'_> {
    type Error = FakeStoreError;

    fn load(&self, timeout: Duration) -> Result<LoadedCredential, Self::Error> {
        let loaded = self.inner.load(timeout)?;
        self.clock.advance(self.advance);
        Ok(loaded)
    }

    fn commit(&self, record: &CommittedCredential, timeout: Duration) -> Result<(), Self::Error> {
        self.inner.commit(record, timeout)
    }

    fn preserve_corrupt(&self, timeout: Duration) -> Result<(), Self::Error> {
        self.inner.preserve_corrupt(timeout)
    }
}

/// A monotonic clock that jumps 120 seconds on every call after the first.
struct JumpingClock {
    /// Base instant.
    base: Instant,
    /// Number of reads performed.
    reads: AtomicU64,
}

impl MonotonicClock for JumpingClock {
    fn now(&self) -> Instant {
        let read = self.reads.fetch_add(1, Ordering::SeqCst);
        self.base + Duration::from_secs(read.saturating_mul(120))
    }
}

/// A device adapter whose authorization advertises a short lifetime and whose
/// request consumes most of the initial budget.
struct AdvertisingDevice<'a> {
    /// Clock advanced by the device request.
    clock: &'a TestClock,
    /// Time limits received by device-code requests.
    request_timeouts: RefCell<Vec<Duration>>,
    /// Time limits received by token polls.
    poll_timeouts: RefCell<Vec<Duration>>,
}

impl DeviceFlowApi for AdvertisingDevice<'_> {
    type Error = FakeDeviceError;

    fn request_device_code(
        &self,
        _client_id: &ClientId,
        _scopes: &[String],
        timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        self.request_timeouts.borrow_mut().push(timeout);
        self.clock.advance(Duration::from_secs(110));
        Ok(DeviceAuthorization {
            device_code: DeviceCode::new("device"),
            user_code: UserCode::new("ABCD-1234"),
            verification_uri: "https://github.com/login/device".to_owned(),
            expires_in: Duration::from_secs(30),
            interval: Duration::from_secs(5),
        })
    }

    fn poll_token(
        &self,
        _client_id: &ClientId,
        _authorization: &DeviceAuthorization,
        timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        self.poll_timeouts.borrow_mut().push(timeout);
        Ok(TokenPollOutcome::Authorized(IssuedCredential {
            access_token: AccessToken::new("gho_new", ["repo"]),
            refresh_token: None,
            lifetime: CredentialLifetime {
                access: Some(Duration::from_secs(3_600)),
                refresh: None,
            },
        }))
    }
}

/// Builds the request used by these cases.
fn request() -> LifecycleRequest {
    LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: Vec::new(),
    }
}

#[test]
fn storage_operations_receive_storage_timeout_capped_by_remaining_budget() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(issued_with_refresh(
            "gho_new",
        ))));
    let session = DelayedLoad {
        inner: &harness.session,
        clock: &harness.clock,
        advance: Duration::from_secs(100),
    };

    let result = run_credential_lifecycle(
        &harness.runtime(),
        &session,
        &request(),
        &EnsureMode::NonInteractive,
    );

    result.expect("the refresh should still finish within the remaining budget");
    assert_eq!(
        harness.session.load_timeouts.borrow().as_slice(),
        [STORAGE_TIMEOUT],
        "the first load must receive the fixed storage limit"
    );
    assert_eq!(
        harness.session.commit_timeouts.borrow().as_slice(),
        [Duration::from_secs(20), Duration::from_secs(20),],
        "later commits must be capped by the remaining budget"
    );
    assert_eq!(
        harness.http.refresh_timeouts.borrow().as_slice(),
        [Duration::from_secs(20)],
        "the refresh request must receive the remaining budget"
    );
    assert!(
        harness
            .session
            .commit_timeouts
            .borrow()
            .iter()
            .all(|timeout| *timeout <= STORAGE_TIMEOUT),
        "no storage call may receive more than the fixed storage limit"
    );
}

#[test]
fn an_exhausted_budget_before_load_never_starts_storage() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let clock = JumpingClock {
        base: Instant::now(),
        reads: AtomicU64::new(0),
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &harness.device,
        sleeper: &harness.sleeper,
        clock: &clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &harness.cancellation,
    };

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::BudgetExceeded)),
        "a budget that expires before load must fail without starting storage, got {result:?}"
    );
    assert!(
        harness.session.load_timeouts.borrow().is_empty(),
        "the session load must not start after the budget expired"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "no HTTP call may start after the budget expired"
    );
}

#[test]
fn device_authorization_extends_by_its_advertised_lifetime_not_the_cap() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let device = AdvertisingDevice {
        clock: &harness.clock,
        request_timeouts: RefCell::new(Vec::new()),
        poll_timeouts: RefCell::new(Vec::new()),
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &device,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &harness.cancellation,
    };
    let present = |_prompt: &DeviceLoginPrompt| {
        harness.clock.advance(Duration::from_secs(20));
    };

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::Interactive(&present),
    );

    result.expect("the extended budget must allow the poll and publication");
    assert_eq!(
        device.request_timeouts.borrow().as_slice(),
        [Duration::from_secs(30)],
        "the device-code request must receive the device step limit"
    );
    assert_eq!(
        device.poll_timeouts.borrow().as_slice(),
        [Duration::from_secs(20)],
        "the poll must see 30 seconds advertised minus 20 seconds spent, not the 15-minute cap"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow, CredentialStatus::Ready],
        "the device path must retire then publish the replacement"
    );
}
