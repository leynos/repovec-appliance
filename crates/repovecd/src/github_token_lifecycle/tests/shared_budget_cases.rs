//! Shared-budget propagation from store acquisition into the lifecycle.
//!
//! The composition root creates one operation budget before opening the
//! store, so lease acquisition and lifecycle steps share one deadline. These
//! cases prove that a budget exhausted before acquisition starts no storage
//! or network step, and that a later step receives only the remaining budget.

use super::*;
use crate::github_token_lifecycle::{LifecycleInvocation, OperationBudget};

/// Builds the non-interactive test request with a configured client.
fn request() -> LifecycleRequest {
    LifecycleRequest {
        client_id: Some(ClientId::new("client")),
        scopes: Vec::new(),
    }
}

#[test]
fn budget_spent_before_acquisition_leaves_no_time_for_the_lifecycle() {
    let harness = Harness::new(LoadedCredential::Missing, 100);
    let budget = OperationBudget::new(&harness.clock, Duration::from_secs(120));
    harness.clock.advance(Duration::from_secs(120));

    let request = request();
    let mode = EnsureMode::NonInteractive;
    let result = run_credential_lifecycle_with_budget(
        LifecycleInvocation {
            runtime: &harness.runtime(),
            request: &request,
            mode: &mode,
            budget,
        },
        &harness.session,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::BudgetExceeded)),
        "a budget exhausted before the lifecycle starts must fail budget-exceeded, got {result:?}"
    );
    assert!(
        harness.session.load_deadlines.borrow().is_empty(),
        "the load must not start when the shared budget cannot fund a step"
    );
    assert!(
        harness.http.calls.borrow().is_empty(),
        "no HTTP call may start when the shared budget is exhausted"
    );
}

#[test]
fn a_single_budget_caps_later_lifecycle_steps_after_acquisition() {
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
    let budget = OperationBudget::new(&harness.clock, Duration::from_secs(120));
    harness.clock.advance(Duration::from_secs(100));

    let request = request();
    let mode = EnsureMode::NonInteractive;
    let result = run_credential_lifecycle_with_budget(
        LifecycleInvocation {
            runtime: &harness.runtime(),
            request: &request,
            mode: &mode,
            budget,
        },
        &harness.session,
    );

    result.expect("the remaining shared budget should cover the refresh");
    assert_eq!(
        harness.http.refresh_timeouts.borrow().as_slice(),
        [Duration::from_secs(20)],
        "the refresh request must be capped by the budget left after acquisition"
    );
    assert_eq!(
        harness.session.commit_deadlines.borrow().as_slice(),
        [
            harness.clock.now() + Duration::from_secs(20),
            harness.clock.now() + Duration::from_secs(20),
        ],
        "storage commits must share the same capped budget"
    );
}
