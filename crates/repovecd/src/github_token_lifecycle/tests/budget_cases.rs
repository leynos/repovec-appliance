//! Operation-budget expiry before validation or refresh starts.
//!
//! The monotonic clock advances during the session load, so the invocation's
//! budget expires after it is created but before the first external request.

use super::*;
use crate::github_token_lifecycle::NON_INTERACTIVE_BUDGET;

/// Session wrapper that advances the monotonic clock during `load`.
struct SlowLoad<'a> {
    /// Wrapped session.
    inner: &'a FakeSession,
    /// Monotonic clock to advance.
    clock: &'a TestClock,
    /// Amount by which to advance the clock.
    advance: Duration,
}

impl CredentialSession for SlowLoad<'_> {
    type Error = FakeStoreError;

    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        let loaded = self.inner.load(deadline)?;
        self.clock.advance(self.advance);
        Ok(loaded)
    }

    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error> {
        self.inner.commit(record, deadline)
    }

    fn preserve_corrupt(&self, deadline: Instant) -> Result<(), Self::Error> {
        self.inner.preserve_corrupt(deadline)
    }
}

/// Builds the non-interactive test request with a configured client.
fn request() -> LifecycleRequest {
    LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: Vec::new(),
    }
}

#[test]
fn an_expired_budget_before_validation_sends_no_request() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        120,
    );
    let session = SlowLoad {
        inner: &harness.session,
        clock: &harness.clock,
        advance: NON_INTERACTIVE_BUDGET + Duration::from_secs(1),
    };

    let result = run_credential_lifecycle(
        &harness.runtime(),
        &session,
        &request(),
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::BudgetExceeded)),
        "a budget that expired after load must fail before validation, got {result:?}"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "an expired budget must not send a validation request"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "an expired budget must leave the record unchanged"
    );
}

#[test]
fn an_expired_budget_before_refresh_sends_no_request_or_intent() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_old"), metadata(7, 100, true)),
        200,
    );
    let session = SlowLoad {
        inner: &harness.session,
        clock: &harness.clock,
        advance: NON_INTERACTIVE_BUDGET + Duration::from_secs(1),
    };

    let result = run_credential_lifecycle(
        &harness.runtime(),
        &session,
        &request(),
        &EnsureMode::NonInteractive,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::BudgetExceeded)),
        "a budget that expired after load must fail before refresh, got {result:?}"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "an expired budget must not send a refresh request"
    );
    assert!(
        harness.session.commits.borrow().is_empty(),
        "the refresh intent must not be committed without a startable request"
    );
}
