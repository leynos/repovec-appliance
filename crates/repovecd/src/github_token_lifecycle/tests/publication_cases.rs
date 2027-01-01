//! Publication checks that run before a recovered pair becomes durable `Ready`.
//!
//! They prove expired or elapsed replacements are neither committed nor released.

use repovec_core::github_oauth::{
    DeviceAuthorization,
    TokenPollOutcome,
    lifecycle::LifecycleError,
};

use super::*;
use crate::github_device_flow::DeviceFlowApi;

/// A device adapter that advances the monotonic clock while polling.
struct SlowDevice<'a> {
    /// Wrapped approving adapter.
    inner: &'a FakeDeviceApi,
    /// Clock advanced after a successful poll.
    clock: &'a TestClock,
    /// Time the authorization flow appears to take.
    delay: Duration,
}

impl DeviceFlowApi for SlowDevice<'_> {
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
        self.clock.advance(self.delay);
        Ok(outcome)
    }
}

#[test]
fn a_refresh_replacement_past_its_publication_deadline_is_not_committed() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let mut replacement = issued_with_refresh("gho_new");
    replacement.lifetime.access = Some(Duration::ZERO);
    harness
        .http
        .refreshes
        .borrow_mut()
        .push_back(Ok(RefreshOutcome::Refreshed(replacement)));

    let result = harness.run();

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Policy(
                LifecycleError::UnusableReplacement
            ))
        ),
        "an already-expired replacement must fail publication, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing],
        "the unusable replacement must never become durably Ready"
    );
}

#[test]
fn a_device_flow_replacement_past_its_elapsed_bound_is_not_committed() {
    let harness = Harness::new(ready(issued("gho_old"), metadata(7, 100, false)), 200);
    let slow = SlowDevice {
        inner: &harness.device,
        clock: &harness.clock,
        delay: Duration::from_secs(60),
    };
    let runtime = LifecycleRuntime {
        http: &harness.http,
        device_api: &slow,
        sleeper: &harness.sleeper,
        clock: &harness.clock,
        wall: &harness.wall,
        generations: &harness.generations,
        witnesses: &harness.witnesses,
        cancellation: &harness.cancellation,
    };
    let request = LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: Vec::new(),
    };
    let present = |_prompt: &DeviceLoginPrompt| {};

    let result = run_credential_lifecycle(
        &runtime,
        &harness.session,
        &request,
        &EnsureMode::Interactive(&present),
    );

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Policy(
                LifecycleError::UnusableReplacement
            ))
        ),
        "a device-flow result past its elapsed bound must fail publication, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::NeedsDeviceFlow],
        "the unusable device-flow result must never become durably Ready"
    );
    assert_eq!(
        harness.device.polls.get(),
        1,
        "the flow must poll once before publication rejects it"
    );
}
