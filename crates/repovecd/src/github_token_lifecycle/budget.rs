//! One monotonic budget for a lifecycle invocation.
//!
//! Every step draws its limit from the remaining budget, and a step that
//! cannot start in the remaining time returns budget-exceeded without
//! starting. The budget is the maximum time the exclusive lease may be held,
//! apart from the bounded reap allowance of a killed credential command.

use std::time::{Duration, Instant};

use monotony::MonotonicClock;

/// Budget of a non-interactive invocation, in seconds.
pub const NON_INTERACTIVE_BUDGET: Duration = Duration::from_secs(120);

/// Largest extension granted once an interactive invocation reaches device
/// authorization.
pub const DEVICE_FLOW_EXTENSION_LIMIT: Duration = Duration::from_mins(15);

/// Smallest remaining budget a step may start with.
const MINIMUM_STEP: Duration = Duration::from_secs(1);

/// The remaining time of one invocation.
pub struct OperationBudget<'a> {
    /// Monotonic clock all measurements use.
    clock: &'a dyn MonotonicClock,
    /// Instant after which no new step may start.
    deadline: Instant,
}

impl<'a> OperationBudget<'a> {
    /// Starts a budget of `budget` from the current monotonic instant.
    #[must_use]
    pub fn new(clock: &'a dyn MonotonicClock, budget: Duration) -> Self {
        let now = clock.now();
        let deadline = now
            .checked_add(budget)
            .unwrap_or_else(|| now.checked_add(Duration::from_hours(24)).unwrap_or(now));
        Self { clock, deadline }
    }

    /// Returns the remaining time, or `None` once the deadline is reached.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let now = self.clock.now();
        (now < self.deadline).then(|| self.deadline.saturating_duration_since(now))
    }

    /// Extends the deadline by at most `extension`.
    pub fn extend(&mut self, extension: Duration) {
        let capped = extension.min(DEVICE_FLOW_EXTENSION_LIMIT);
        self.deadline = self.deadline.checked_add(capped).unwrap_or(self.deadline);
    }

    /// Returns the instant after which no new step may start.
    #[must_use]
    pub const fn deadline(&self) -> Instant { self.deadline }

    /// Returns the limit for one step: the smaller of its fixed limit and the
    /// remaining budget.
    ///
    /// Returns `None` when too little budget remains for the step to start, so
    /// the caller can report budget-exceeded without starting it.
    #[must_use]
    pub fn step_limit(&self, fixed: Duration) -> Option<Duration> {
        self.remaining()
            .filter(|remaining| *remaining >= MINIMUM_STEP)
            .map(|remaining| remaining.min(fixed))
    }
}
