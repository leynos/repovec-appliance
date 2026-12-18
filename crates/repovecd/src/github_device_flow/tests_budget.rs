//! Tests for device-flow waits against the operation budget.

use std::{cell::RefCell, time::Duration};

use repovec_core::github_oauth::{TokenPollOutcome, lifecycle::UnixSeconds};
use rstest::rstest;

use super::{
    login_request,
    support::{CountingGenerations, FakeApi, FakeStore, FixedWallClock, RecordingSleeper, issued},
};
use crate::github_device_flow::{
    DeviceFlowLoginRequest,
    DeviceFlowRunError,
    DeviceFlowRuntime,
    FlowControl,
    StdMonotonicClock,
    complete_device_flow,
};

/// Control whose remaining budget is too short for one polling wait.
struct TightBudget {
    /// Time left before the operation deadline.
    remaining: Duration,
}

impl FlowControl for TightBudget {
    fn should_abort(&self) -> bool { false }

    fn step_limit(&self) -> Option<Duration> { Some(self.remaining) }

    fn sleep_limit(&self) -> Option<Duration> { Some(self.remaining) }
}

#[rstest]
fn a_wait_past_the_budget_aborts_before_sleeping(login_request: DeviceFlowLoginRequest) {
    let api = FakeApi::new(vec![TokenPollOutcome::Authorized(issued("gho_secret"))]);
    let store = FakeStore::new();
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let clock = StdMonotonicClock;
    let wall = FixedWallClock {
        now: UnixSeconds::new(1_000),
    };
    let generations = CountingGenerations::starting_at(1);
    let control = TightBudget {
        remaining: Duration::from_secs(4),
    };
    let runtime = DeviceFlowRuntime {
        api: &api,
        store: &store,
        sleeper: &sleeper,
        clock: &clock,
        wall: &wall,
        generations: &generations,
        control: &control,
    };

    let result = complete_device_flow(&runtime, &login_request, |_| {});

    assert!(
        matches!(result, Err(DeviceFlowRunError::Aborted)),
        "a wait longer than the remaining budget must abort, got {result:?}"
    );
    assert!(
        sleeper.sleeps.borrow().is_empty(),
        "the flow must not sleep past the operation deadline"
    );
    assert!(
        store.credentials.borrow().is_empty(),
        "an aborted wait must not commit a credential"
    );
}
