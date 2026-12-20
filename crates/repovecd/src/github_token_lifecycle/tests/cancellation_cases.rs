//! Cancellation checkpoints for the lifecycle operation and device flow.
//!
//! Cancellation must stop before loading or recovery, after retirement but
//! before device authorization, during polling through the control bridge, and
//! after authorization but before the pending record is published.

use std::cell::Cell;

use repovec_core::github_oauth::{DeviceAuthorization, TokenPollOutcome};

use super::*;
use crate::{github_device_flow::DeviceFlowApi, github_token_lifecycle::Cancellation};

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

    fn load(&self) -> Result<LoadedCredential, Self::Error> {
        let loaded = self.inner.load()?;
        self.cancel.cancelled.set(true);
        Ok(loaded)
    }

    fn commit(&self, record: &CommittedCredential) -> Result<(), Self::Error> {
        self.inner.commit(record)
    }

    fn preserve_corrupt(&self) -> Result<(), Self::Error> { self.inner.preserve_corrupt() }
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

#[test]
fn cancellation_before_recovery_returns_cancelled_without_side_effects() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let cancel = ToggleCancel {
        cancelled: Cell::new(true),
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &harness.device,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &cancel,
    };
    let prompted = Cell::new(false);
    let present = |_prompt: &DeviceLoginPrompt| prompted.set(true);

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::Interactive(&present),
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation before recovery must return Cancelled, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a cancelled invocation must commit nothing"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "a cancelled invocation must send no HTTP request"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "a cancelled invocation must not request a device code"
    );
    assert!(!prompted.get(), "a cancelled invocation must not prompt");
}

#[test]
fn cancellation_before_device_flow_commits_nothing() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let cancel = ToggleCancel {
        cancelled: Cell::new(false),
    };
    let session = CancelOnLoad {
        inner: &harness.session,
        cancel: &cancel,
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &harness.device,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &cancel,
    };
    let prompted = Cell::new(false);
    let present = |_prompt: &DeviceLoginPrompt| prompted.set(true);

    let result = run_credential_lifecycle(
        &runtime,
        &session,
        &request(),
        &EnsureMode::Interactive(&present),
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation before device flow must return Cancelled, got {result:?}"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "a cancellation before device flow must commit nothing"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "cancellation must prevent device authorization"
    );
    assert!(!prompted.get(), "cancellation must prevent the prompt");
}

#[test]
fn cancellation_during_device_polling_aborts_through_the_control_bridge() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let cancel = ToggleCancel {
        cancelled: Cell::new(false),
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &harness.device,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &cancel,
    };
    let prompt = |_prompt: &DeviceLoginPrompt| cancel.cancelled.set(true);

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::Interactive(&prompt),
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "the polling control bridge must report Cancelled, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "only the retirement commit must occur before polling stops"
    );
    assert_eq!(
        harness.device.requests.get(),
        1,
        "the device authorization was requested before polling stopped"
    );
    assert_eq!(
        harness.device.polls.get(),
        0,
        "cancellation must stop before the first token poll"
    );
}

#[test]
fn cancellation_after_device_authorization_prevents_publication() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let cancel = ToggleCancel {
        cancelled: Cell::new(false),
    };
    let device = CancelAfterPoll {
        inner: &harness.device,
        cancel: &cancel,
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &device,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &cancel,
    };
    let present = |_prompt: &DeviceLoginPrompt| {};

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request(),
        &EnsureMode::Interactive(&present),
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Cancelled)),
        "cancellation after authorization must prevent publication, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "the pending credential must not be committed as Ready"
    );
    assert_eq!(
        harness.device.polls.get(),
        1,
        "the authorized poll must have completed before cancellation was checked"
    );
    assert!(
        matches!(
            &*harness.session.state.borrow(),
            LoadedCredential::Versioned {
                status: CredentialStatus::NeedsDeviceFlow,
                ..
            }
        ),
        "the durable record must remain retired"
    );
}
