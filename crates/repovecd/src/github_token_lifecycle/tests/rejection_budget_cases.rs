//! Rejection budget-exhaustion cases.
//!
//! A report that cannot start its storage load within the shared budget must
//! fail budget-exceeded without touching the session.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use super::*;
use crate::github_token_lifecycle::RejectionReportError;

/// Clock whose current instant is later than every previously sampled one.
struct StepClock {
    /// Base instant.
    base: Instant,
    /// Number of reads performed.
    reads: AtomicU64,
    /// Seconds added for every read after the first.
    jump: u64,
}

impl StepClock {
    /// Creates a clock that jumps `jump` seconds on each read after the first.
    fn new(jump: u64) -> Self {
        Self {
            base: Instant::now(),
            reads: AtomicU64::new(0),
            jump,
        }
    }
}

impl MonotonicClock for StepClock {
    fn now(&self) -> Instant {
        let read = self.reads.fetch_add(1, Ordering::SeqCst);
        self.base + Duration::from_secs(read.saturating_mul(self.jump))
    }
}
#[test]
fn a_rejection_budget_expired_before_storage_never_loads() {
    let harness = Harness::new(
        ready(issued_with_refresh("gho_current"), metadata(8, 100, true)),
        120,
    );
    let clock = StepClock::new(120);

    let result = report_rejection(
        &harness.session,
        &harness.witnesses,
        CredentialGeneration::from_u128(8),
        &clock,
    );

    assert!(
        matches!(result, Err(RejectionReportError::BudgetExceeded)),
        "a budget that cannot start the load must fail budget-exceeded, got {result:?}"
    );
    assert!(
        harness.session.load_deadlines.borrow().is_empty(),
        "no load may start once the rejection budget is exhausted"
    );
}
