//! One monotonic budget for a lifecycle invocation.
//!
//! Every step draws its limit from the remaining budget, and a step that
//! cannot start in the remaining time returns budget-exceeded without
//! starting. The budget is the maximum time the exclusive lease may be held,
//! apart from the bounded reap allowance of a killed credential command.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use monotony::MonotonicClock;

/// Budget of a non-interactive invocation, in seconds.
pub const NON_INTERACTIVE_BUDGET: Duration = Duration::from_secs(120);

/// Largest extension granted once an interactive invocation reaches device
/// authorization.
pub const DEVICE_FLOW_EXTENSION_LIMIT: Duration = Duration::from_mins(15);

/// Fixed limit for one storage step, including opening the store and
/// acquiring its lease, capped by the budget.
pub const STORAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Smallest remaining budget a step may start with.
const MINIMUM_STEP: Duration = Duration::from_secs(1);

/// The remaining time of one invocation.
pub struct OperationBudget<'a> {
    /// Monotonic clock all measurements use.
    clock: &'a dyn MonotonicClock,
    /// Instant after which no new step may start.
    deadline: Cell<Instant>,
    /// Whether the one interactive device-authorization extension was used.
    extended: Cell<bool>,
}

impl<'a> OperationBudget<'a> {
    /// Starts a budget of `budget` from the current monotonic instant.
    #[must_use]
    pub fn new(clock: &'a dyn MonotonicClock, budget: Duration) -> Self {
        let now = clock.now();
        let deadline = now
            .checked_add(budget)
            .unwrap_or_else(|| now.checked_add(Duration::from_hours(24)).unwrap_or(now));
        Self {
            clock,
            deadline: Cell::new(deadline),
            extended: Cell::new(false),
        }
    }

    /// Returns the remaining time, or `None` once the deadline is reached.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let deadline = self.deadline.get();
        let now = self.clock.now();
        (now < deadline).then(|| deadline.saturating_duration_since(now))
    }

    /// Extends the deadline once by at most `extension`.
    ///
    /// A second call changes nothing, so an invocation reaches device
    /// authorization at most once and cannot accumulate extensions.
    pub fn extend(&self, extension: Duration) {
        if self.extended.replace(true) {
            return;
        }
        let deadline = self.deadline.get();
        let capped = extension.min(DEVICE_FLOW_EXTENSION_LIMIT);
        self.deadline
            .set(deadline.checked_add(capped).unwrap_or(deadline));
    }

    /// Returns the instant after which no new step may start.
    #[cfg(test)]
    #[must_use]
    pub const fn deadline(&self) -> Instant { self.deadline.get() }

    /// Returns the exclusive instant by which a storage step of fixed limit
    /// `fixed` must finish.
    ///
    /// The deadline is the earlier of the operation budget's deadline and the
    /// fixed step limit from the current instant. Returning an absolute instant
    /// lets one storage worker, its storage continuations, and the credential
    /// command share one expiry, even when first waking the worker after part
    /// of the step was consumed. A worker that resumes past this deadline must
    /// stop without starting a new effect.
    #[must_use]
    pub fn step_deadline(&self, fixed: Duration) -> Instant {
        let now = self.clock.now();
        let budget_deadline = self.deadline.get();
        // An overflowing fixed limit is later than any representable instant,
        // so the operation budget deadline is the bounded result.
        now.checked_add(fixed)
            .map_or(budget_deadline, |step_deadline| {
                budget_deadline.min(step_deadline)
            })
    }

    /// Returns the exclusive deadline for a step with fixed limit `fixed`, or
    /// `None` when too little budget remains for the step to start.
    ///
    /// The returned instant is the earlier of the operation budget deadline
    /// and the fixed step limit measured from the current monotonic instant.
    /// Returning `None` lets the caller report budget-exceeded without
    /// starting the step.
    #[must_use]
    pub fn step_deadline_limit(&self, fixed: Duration) -> Option<Instant> {
        self.remaining()
            .filter(|remaining| *remaining >= MINIMUM_STEP)?;
        Some(self.step_deadline(fixed))
    }

    /// Returns the limit for one step: the smaller of its fixed limit and the
    /// remaining budget.
    ///
    /// Returns `None` when too little budget remains for the step to start, so
    /// the caller can report budget-exceeded without starting it.
    #[must_use]
    pub fn step_limit(&self, fixed: Duration) -> Option<Duration> {
        self.step_deadline_limit(fixed)
            .map(|deadline| deadline.saturating_duration_since(self.clock.now()))
    }
}

#[cfg(test)]
mod tests {
    //! Unit tests for budget extension limits and step filters.

    use std::{
        sync::{Mutex, PoisonError},
        time::{Duration, Instant},
    };

    use monotony::MonotonicClock;

    use super::{DEVICE_FLOW_EXTENSION_LIMIT, OperationBudget};

    /// A manually advanced monotonic clock.
    struct ManualClock {
        /// Current instant returned by the clock.
        now: Mutex<Instant>,
    }

    impl MonotonicClock for ManualClock {
        fn now(&self) -> Instant { *self.now.lock().unwrap_or_else(PoisonError::into_inner) }
    }

    impl ManualClock {
        /// Creates a clock starting at `now`.
        fn at(now: Instant) -> Self {
            Self {
                now: Mutex::new(now),
            }
        }

        /// Moves the clock forward by `duration`.
        fn advance(&self, duration: Duration) {
            let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
            *now += duration;
        }
    }

    #[test]
    fn extend_caps_at_the_device_flow_extension_limit() {
        let base = Instant::now();
        let clock = ManualClock::at(base);
        let budget = OperationBudget::new(&clock, Duration::from_secs(120));

        budget.extend(Duration::from_hours(2));

        assert_eq!(
            budget.deadline(),
            base + Duration::from_secs(120) + DEVICE_FLOW_EXTENSION_LIMIT,
            "an oversized extension must be capped at the device-flow limit"
        );
        assert_eq!(
            budget.remaining(),
            Some(Duration::from_secs(120) + DEVICE_FLOW_EXTENSION_LIMIT),
            "the cap must be visible in the remaining budget"
        );
    }

    #[test]
    fn new_overflow_falls_back_to_one_day() {
        let base = Instant::now();
        let clock = ManualClock::at(base);

        let budget = OperationBudget::new(&clock, Duration::MAX);

        assert_eq!(
            budget.deadline(),
            base + Duration::from_hours(24),
            "an overflowing budget must fall back to a bounded one-day deadline"
        );
    }

    #[test]
    fn extend_overflow_keeps_the_existing_deadline() {
        let now = Instant::now();
        let mut low = 0_u64;
        let mut high = i64::MAX.unsigned_abs();
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            if now.checked_add(Duration::from_secs(mid)).is_some() {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        let near_max = now
            .checked_add(Duration::from_secs(low))
            .expect("the binary search must find a representable instant");
        assert!(
            near_max.checked_add(DEVICE_FLOW_EXTENSION_LIMIT).is_none(),
            "the instant must be close enough to the platform ceiling to overflow"
        );
        let clock = ManualClock::at(near_max);
        let budget = OperationBudget::new(&clock, Duration::ZERO);

        budget.extend(DEVICE_FLOW_EXTENSION_LIMIT);

        assert_eq!(
            budget.deadline(),
            near_max,
            "an overflowing extension must leave the deadline unchanged"
        );
    }

    #[test]
    fn extend_changes_the_deadline_only_once() {
        let base = Instant::now();
        let clock = ManualClock::at(base);
        let budget = OperationBudget::new(&clock, Duration::from_secs(120));

        budget.extend(Duration::from_secs(60));
        let after_first = budget.deadline();
        budget.extend(Duration::from_secs(60));

        assert_eq!(
            budget.deadline(),
            after_first,
            "a second extension must not extend the deadline again"
        );
        assert_eq!(
            after_first,
            base + Duration::from_secs(180),
            "the first extension must add the advertised lifetime"
        );
    }

    #[test]
    fn extend_uses_a_shorter_advertised_lifetime() {
        let base = Instant::now();
        let clock = ManualClock::at(base);
        let budget = OperationBudget::new(&clock, Duration::from_secs(120));

        budget.extend(Duration::from_secs(30));

        assert_eq!(
            budget.deadline(),
            base + Duration::from_secs(150),
            "an advertised lifetime below the cap must set the extension exactly"
        );
    }

    #[test]
    fn step_deadline_is_the_earlier_of_the_budget_and_the_fixed_limit() {
        let base = Instant::now();
        let clock = ManualClock::at(base);
        let budget = OperationBudget::new(&clock, Duration::from_secs(120));

        assert_eq!(
            budget.step_deadline_limit(Duration::from_secs(30)),
            Some(base + Duration::from_secs(30)),
            "a step deadline must use the fixed limit when the budget is larger"
        );
        clock.advance(Duration::from_secs(100));
        assert_eq!(
            budget.step_deadline_limit(Duration::from_secs(30)),
            Some(base + Duration::from_secs(120)),
            "a step deadline must use the remaining budget when it is smaller than the fixed limit"
        );
    }

    #[test]
    fn step_deadline_overflow_keeps_the_budget_deadline() {
        let base = Instant::now();
        let mut low = 0_u64;
        let mut high = i64::MAX.unsigned_abs();
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            if base.checked_add(Duration::from_secs(mid)).is_some() {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        let near_max = base
            .checked_add(Duration::from_secs(low))
            .expect("the binary search must find a representable instant");
        let clock = ManualClock::at(near_max);
        let budget = OperationBudget::new(&clock, Duration::MAX);

        assert_eq!(
            budget.step_deadline(Duration::MAX),
            near_max,
            "an overflowing step limit must fall back to the bounded budget deadline"
        );
    }

    #[test]
    fn step_limit_returns_none_below_the_minimum_step() {
        let base = Instant::now();
        let clock = ManualClock::at(base);
        let budget = OperationBudget::new(&clock, Duration::from_secs(2));
        clock.advance(Duration::from_millis(1_500));

        assert_eq!(
            budget.remaining(),
            Some(Duration::from_millis(500)),
            "the test clock must leave half a second"
        );
        assert_eq!(
            budget.step_limit(Duration::from_secs(30)),
            None,
            "a step cannot start with less than one second remaining"
        );
        assert_eq!(
            budget.step_deadline_limit(Duration::from_secs(30)),
            None,
            "a step cannot receive a deadline with less than one second remaining"
        );
    }
}
