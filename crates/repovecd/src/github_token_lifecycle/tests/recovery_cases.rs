//! Explicit corrupt-record recovery: preservation before any device flow.
//!
//! Recovery must rename the corrupt record before it starts a device login, so
//! the evidence survives and a failed preservation starts nothing. These cases
//! drive the real `recover_credential` entry point.

use super::*;
use crate::github_token_lifecycle::{NON_INTERACTIVE_BUDGET, recover_credential};

/// A session whose corrupt-record preservation always fails.
struct FailingPreservation {
    /// Number of times preservation was attempted.
    preserve_attempts: Cell<u32>,
    /// Number of times a device-flow record was committed.
    commits: Cell<u32>,
}

impl CredentialSession for FailingPreservation {
    type Error = FakeStoreError;

    fn load(&self, _deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        Err(FakeStoreError)
    }

    fn commit(&self, _record: &CommittedCredential, _deadline: Instant) -> Result<(), Self::Error> {
        self.commits.set(self.commits.get().saturating_add(1));
        Err(FakeStoreError)
    }

    fn preserve_corrupt(&self, _deadline: Instant) -> Result<(), Self::Error> {
        self.preserve_attempts
            .set(self.preserve_attempts.get().saturating_add(1));
        Err(FakeStoreError)
    }
}

#[test]
fn a_failed_preservation_starts_no_device_flow() {
    let session = FailingPreservation {
        preserve_attempts: Cell::new(0),
        commits: Cell::new(0),
    };
    let harness = Harness::new(LoadedCredential::Missing, 120);
    let prompted = Cell::new(false);
    let present = |_prompt: &DeviceLoginPrompt| prompted.set(true);
    let request = LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: vec!["repo".to_owned()],
    };
    let runtime = harness.runtime();

    let result = recover_credential(&runtime, &session, &request, &present);

    assert!(
        matches!(result, Err(LifecycleFailure::Storage(FakeStoreError))),
        "a failed preservation must be a storage failure, got {result:?}"
    );
    assert_eq!(
        session.preserve_attempts.get(),
        1,
        "recovery must attempt preservation exactly once"
    );
    assert_eq!(
        session.commits.get(),
        0,
        "a failed preservation must commit nothing, including no retirement"
    );
    assert_eq!(
        harness.device.requests.get(),
        0,
        "a failed preservation must start no device authorization"
    );
    assert!(!prompted.get(), "a failed preservation must not prompt");
}

/// The same fake session shape, but preservation succeeds and the flow runs.
struct RecordingPreservation {
    /// Whether the record was preserved.
    preserved: Cell<bool>,
}

impl CredentialSession for RecordingPreservation {
    type Error = FakeStoreError;

    fn load(&self, _deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        Ok(LoadedCredential::Missing)
    }

    fn commit(&self, _record: &CommittedCredential, _deadline: Instant) -> Result<(), Self::Error> {
        Ok(())
    }

    fn preserve_corrupt(&self, _deadline: Instant) -> Result<(), Self::Error> {
        self.preserved.set(true);
        Ok(())
    }
}

#[test]
fn a_successful_preservation_precedes_the_device_flow() {
    let session = RecordingPreservation {
        preserved: Cell::new(false),
    };
    let harness = Harness::new(LoadedCredential::Missing, 120);
    let present = |_prompt: &DeviceLoginPrompt| {};
    let request = LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: vec!["repo".to_owned()],
    };
    let runtime = harness.runtime();

    let result = recover_credential(&runtime, &session, &request, &present);

    result.expect("an approved recovery flow should release a credential");
    assert!(
        session.preserved.get(),
        "recovery must preserve the corrupt record before the flow"
    );
    assert_eq!(
        harness.device.requests.get(),
        1,
        "a successful recovery must start exactly one device authorization"
    );
}

/// Session wrapper that advances the monotonic clock after a refresh intent.
struct SlowRefreshCommit<'a> {
    /// Wrapped session.
    inner: &'a FakeSession,
    /// Clock to advance after the intent commit.
    clock: &'a TestClock,
    /// Amount by which to advance the clock.
    advance: Duration,
}

impl CredentialSession for SlowRefreshCommit<'_> {
    type Error = FakeStoreError;

    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        self.inner.load(deadline)
    }

    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error> {
        let result = self.inner.commit(record, deadline);
        if result.is_ok() && record.status == CredentialStatus::Refreshing {
            self.clock.advance(self.advance);
        }
        result
    }

    fn preserve_corrupt(&self, deadline: Instant) -> Result<(), Self::Error> {
        self.inner.preserve_corrupt(deadline)
    }
}

#[test]
fn a_refresh_intent_commit_that_exhausts_the_budget_sends_no_request() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let session = SlowRefreshCommit {
        inner: &harness.session,
        clock: &harness.clock,
        advance: NON_INTERACTIVE_BUDGET + Duration::from_secs(1),
    };
    let request = LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: vec!["repo".to_owned()],
    };

    let result = run_credential_lifecycle(
        &harness.runtime(),
        &session,
        &request,
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::BudgetExceeded)),
        "an exhausted budget after the intent commit must fail, got {result:?}"
    );
    assert_eq!(
        harness.session.committed_statuses(),
        [CredentialStatus::Refreshing],
        "an exhausted budget after intent must leave the durable Refreshing state"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "an exhausted budget must not start a refresh request"
    );
    assert!(
        matches!(
            &*harness.session.state.borrow(),
            LoadedCredential::Versioned {
                status: CredentialStatus::Refreshing,
                ..
            }
        ),
        "the durable intent must force a fresh login on the next invocation"
    );
}
