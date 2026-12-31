//! Cancellation checkpoints for the lifecycle operation and device flow.
//!
//! Cancellation must stop before loading or recovery, after retirement but
//! before device authorization, during polling through the control bridge, and
//! after authorization but before the pending record is published.

use std::cell::Cell;

use repovec_core::github_oauth::{
    DeviceAuthorization,
    IssuedCredential,
    TokenPollOutcome,
    lifecycle::CredentialMetadata,
};

use super::*;
use crate::{
    github_device_flow::DeviceFlowApi,
    github_token_lifecycle::{Cancellation, IssuedUserToken},
};

/// Cancellation flag a test can flip at a chosen checkpoint.
struct ToggleCancel {
    /// Current cancellation state.
    cancelled: Cell<bool>,
}

impl Cancellation for ToggleCancel {
    fn is_cancelled(&self) -> bool { self.cancelled.get() }
}

/// Session wrapper that raises cancellation during a successful load.
struct CancelOnLoad<'a> {
    /// Wrapped session.
    inner: &'a FakeSession,
    /// Cancellation flag to set.
    cancel: &'a ToggleCancel,
}

impl CredentialSession for CancelOnLoad<'_> {
    type Error = FakeStoreError;

    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        let loaded = self.inner.load(deadline)?;
        self.cancel.cancelled.set(true);
        Ok(loaded)
    }

    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error> {
        self.inner.commit(record, deadline)
    }

    fn preserve_corrupt(&self, deadline: Instant) -> Result<(), Self::Error> {
        self.inner.preserve_corrupt(deadline)
    }
}

/// Device adapter that raises cancellation after a successful poll response.
struct CancelAfterPoll<'a> {
    /// Wrapped device adapter.
    inner: &'a FakeDeviceApi,
    /// Cancellation flag to set.
    cancel: &'a ToggleCancel,
}

impl DeviceFlowApi for CancelAfterPoll<'_> {
    type Error = FakeDeviceError;

    fn request_device_code(
        &self,
        client_id: &ClientId,
        scopes: &[String],
        timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        self.inner.request_device_code(client_id, scopes, timeout)
    }

    fn poll_token(
        &self,
        client_id: &ClientId,
        authorization: &DeviceAuthorization,
        timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        let outcome = self.inner.poll_token(client_id, authorization, timeout)?;
        self.cancel.cancelled.set(true);
        Ok(outcome)
    }
}

/// Builds the request used by these cases.
fn request() -> LifecycleRequest {
    LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: Vec::new(),
    }
}

/// Builds the lifecycle runtime over the harness and a cancellation source.
fn runtime_with<'a, D: DeviceFlowApi>(
    harness: &'a Harness,
    device_api: &'a D,
    cancellation: &'a dyn Cancellation,
) -> LifecycleRuntime<'a, FakeHttp, D, NoSleep> {
    LifecycleRuntime {
        http: &harness.http,
        device_api,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation,
    }
}

/// Asserts a cancelled invocation failed closed with no side effects.
fn assert_cancelled_without_side_effects(
    result: &Result<IssuedUserToken, Failure>,
    harness: &Harness,
    prompted: bool,
    context: &str,
) {
    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "{context} must return Cancelled, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "{context} must commit nothing"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "{context} must send no HTTP request"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "{context} must not request a device code"
    );
    assert!(!prompted, "{context} must not prompt");
}

/// Asserts cancellation stopped polling after the expected request counts and
/// left the durable record retired.
fn assert_cancelled_polling(
    result: &Result<IssuedUserToken, Failure>,
    harness: &Harness,
    (requests, polls): (u32, u32),
    context: &str,
) {
    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "{context} must return Cancelled, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "{context} must leave only the retirement commit"
    );
    assert_eq!(
        harness.device.requests.get(),
        requests,
        "{context} must report the expected authorization requests"
    );
    assert_eq!(
        harness.device.polls.get(),
        polls,
        "{context} must report the expected token polls"
    );
    assert!(
        matches!(
            &*harness.session.state.borrow(),
            LoadedCredential::Versioned {
                status: CredentialStatus::NeedsDeviceFlow,
                ..
            }
        ),
        "{context} must leave the durable record retired"
    );
}

/// Shared arrangement for one cancellation checkpoint.
struct CancellationFixture {
    /// Adapter harness.
    harness: Harness,
    /// Cancellation flag raised at the chosen checkpoint.
    cancel: ToggleCancel,
    /// Whether the prompt callback fired.
    prompted: Cell<bool>,
}

impl CancellationFixture {
    /// Builds a fixture over a ready record with the given cancellation state.
    fn new(credential: IssuedCredential, metadata: CredentialMetadata, cancelled: bool) -> Self {
        Self {
            harness: Harness::new(ready(credential, metadata), 200),
            cancel: ToggleCancel {
                cancelled: Cell::new(cancelled),
            },
            prompted: Cell::new(false),
        }
    }

    /// Runs an interactive invocation with the supplied prompt callback.
    fn run_with<St, D>(
        &self,
        session: &St,
        device_api: &D,
        present: impl Fn(&DeviceLoginPrompt),
    ) -> Result<IssuedUserToken, Failure>
    where
        St: CredentialSession<Error = FakeStoreError>,
        D: DeviceFlowApi<Error = FakeDeviceError>,
    {
        let runtime = runtime_with(&self.harness, device_api, &self.cancel);
        run_credential_lifecycle(
            &runtime,
            session,
            &request(),
            &EnsureMode::Interactive(&present),
        )
    }

    /// Runs an interactive invocation recording whether the prompt fired.
    fn run_interactive<St, D>(
        &self,
        session: &St,
        device_api: &D,
    ) -> Result<IssuedUserToken, Failure>
    where
        St: CredentialSession<Error = FakeStoreError>,
        D: DeviceFlowApi<Error = FakeDeviceError>,
    {
        self.run_with(session, device_api, |_prompt| self.prompted.set(true))
    }
}

#[test]
fn cancellation_before_recovery_returns_cancelled_without_side_effects() {
    let fixture =
        CancellationFixture::new(issued_with_refresh("gho_old"), metadata(7, 100, true), true);
    let result = fixture.run_interactive(&fixture.harness.session, &fixture.harness.device);
    assert_cancelled_without_side_effects(
        &result,
        &fixture.harness,
        fixture.prompted.get(),
        "cancellation before recovery",
    );
}

#[test]
fn cancellation_before_device_flow_commits_nothing() {
    let fixture = CancellationFixture::new(issued("gho_old"), metadata(7, 100, false), false);
    let session = CancelOnLoad {
        inner: &fixture.harness.session,
        cancel: &fixture.cancel,
    };
    let result = fixture.run_interactive(&session, &fixture.harness.device);
    assert_cancelled_without_side_effects(
        &result,
        &fixture.harness,
        fixture.prompted.get(),
        "cancellation before device flow",
    );
}

#[test]
fn cancellation_during_device_polling_aborts_through_the_control_bridge() {
    let fixture = CancellationFixture::new(issued("gho_old"), metadata(7, 100, false), false);
    let result = fixture.run_with(
        &fixture.harness.session,
        &fixture.harness.device,
        |_prompt| {
            fixture.cancel.cancelled.set(true);
        },
    );
    assert_cancelled_polling(
        &result,
        &fixture.harness,
        (1, 0),
        "the polling control bridge",
    );
}

#[test]
fn cancellation_after_device_authorization_prevents_publication() {
    let fixture = CancellationFixture::new(issued("gho_old"), metadata(7, 100, false), false);
    let device = CancelAfterPoll {
        inner: &fixture.harness.device,
        cancel: &fixture.cancel,
    };
    let result = fixture.run_with(&fixture.harness.session, &device, |_prompt| {});
    assert_cancelled_polling(
        &result,
        &fixture.harness,
        (1, 1),
        "cancellation after authorization",
    );
}
