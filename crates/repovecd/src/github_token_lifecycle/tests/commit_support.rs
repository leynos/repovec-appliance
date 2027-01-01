//! Shared wrappers for post-commit freshness and cancellation tests.
//!
//! The wrappers inject clock advances, cancellation, or observation around one
//! selected durable commit or HTTP response without changing the operation's
//! production paths.

use std::cell::Cell;

use repovec_core::github_oauth::{
    AccessToken,
    lifecycle::{RefreshToken, UnixSeconds},
};

use super::*;
use crate::{
    github_device_flow::DeviceFlowApi,
    github_token_lifecycle::{Cancellation, CredentialHttp, IssuedUserToken},
};

/// A cancellation flag a wrapper can raise.
pub(super) struct CancelFlag {
    /// Whether cancellation has been raised.
    pub(super) cancelled: Cell<bool>,
}

impl CancelFlag {
    /// Creates a cancellation source that has not fired.
    pub(super) const fn new() -> Self {
        Self {
            cancelled: Cell::new(false),
        }
    }
}

impl Cancellation for CancelFlag {
    fn is_cancelled(&self) -> bool { self.cancelled.get() }
}

/// A session wrapper that advances clocks or raises cancellation after one
/// successful commit with the selected status.
pub(super) struct CommitHook<'a> {
    /// Wrapped session.
    pub(super) inner: &'a FakeSession,
    /// Monotonic clock to advance, when selected.
    pub(super) clock: Option<&'a TestClock>,
    /// Wall clock to advance, when selected.
    pub(super) wall: Option<&'a TestWall>,
    /// Cancellation flag to raise, when selected.
    pub(super) cancel: Option<&'a CancelFlag>,
    /// Status whose successful commit triggers the side effect.
    pub(super) trigger: CredentialStatus,
    /// Time by which selected clocks advance.
    pub(super) advance: Duration,
}

impl CredentialSession for CommitHook<'_> {
    type Error = FakeStoreError;

    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        self.inner.load(deadline)
    }

    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error> {
        let result = self.inner.commit(record, deadline);
        if result.is_ok() && record.status == self.trigger {
            if let Some(clock) = self.clock {
                clock.advance(self.advance);
            }
            if let Some(wall) = self.wall {
                let seconds = i64::try_from(self.advance.as_secs()).unwrap_or(i64::MAX);
                wall.now.set(UnixSeconds::new(
                    wall.now.get().get().saturating_add(seconds),
                ));
            }
            if let Some(cancel) = self.cancel {
                cancel.cancelled.set(true);
            }
        }
        result
    }

    fn preserve_corrupt(&self, deadline: Instant) -> Result<(), Self::Error> {
        self.inner.preserve_corrupt(deadline)
    }
}

/// Which HTTP response raises cancellation after it returns.
#[derive(Clone, Copy)]
pub(super) enum CancelPoint {
    /// Raise cancellation after a refresh response.
    Refresh,
    /// Raise cancellation after a validation response.
    Validate,
}

/// An HTTP wrapper that raises cancellation after the selected boundary call.
pub(super) struct CancelAfterHttp<'a> {
    /// Wrapped HTTP boundary.
    pub(super) inner: &'a FakeHttp,
    /// Cancellation flag to raise.
    pub(super) cancel: &'a CancelFlag,
    /// Boundary that raises cancellation.
    pub(super) point: CancelPoint,
}

impl CancelAfterHttp<'_> {
    /// Raises cancellation when the completed call matches the selected point.
    fn maybe_cancel(&self, point: CancelPoint) {
        if matches!(
            (self.point, point),
            (CancelPoint::Refresh, CancelPoint::Refresh)
                | (CancelPoint::Validate, CancelPoint::Validate)
        ) {
            self.cancel.cancelled.set(true);
        }
    }
}

impl CredentialHttp for CancelAfterHttp<'_> {
    fn refresh(
        &self,
        client_id: &ClientId,
        refresh_token: &RefreshToken,
        timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        let outcome = self.inner.refresh(client_id, refresh_token, timeout);
        self.maybe_cancel(CancelPoint::Refresh);
        outcome
    }

    fn validate(
        &self,
        token: &AccessToken,
        timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        let outcome = self.inner.validate(token, timeout);
        self.maybe_cancel(CancelPoint::Validate);
        outcome
    }
}

/// Builds the request used by these cases.
pub(super) fn request() -> LifecycleRequest {
    LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: Vec::new(),
    }
}

/// Builds a runtime over the harness with the supplied HTTP, device, and
/// cancellation boundaries.
pub(super) fn runtime_with<'a, H, D>(
    harness: &'a Harness,
    http: &'a H,
    device: &'a D,
    cancellation: &'a dyn Cancellation,
) -> LifecycleRuntime<'a, H, D, NoSleep>
where
    H: CredentialHttp,
    D: DeviceFlowApi,
{
    LifecycleRuntime {
        http,
        device_api: device,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation,
    }
}

/// Queues one successful refresh replacement.
pub(super) fn queue_refresh(harness: &Harness) {
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(issued_with_refresh(
            "gho_new",
        ))));
}

/// Returns whether `logs` contains the named lifecycle event.
pub(super) fn has_event(logs: &str, event: &str) -> bool {
    logs.contains(&format!("event=\"{event}\""))
}

/// Runs one interactive flow with no prompt side effect.
pub(super) fn run_interactive<St>(
    harness: &Harness,
    session: &St,
) -> Result<IssuedUserToken, Failure>
where
    St: CredentialSession<Error = FakeStoreError>,
{
    let present = |_prompt: &DeviceLoginPrompt| {};
    run_credential_lifecycle(
        &harness.runtime(),
        session,
        &request(),
        &EnsureMode::Interactive(&present),
    )
}
