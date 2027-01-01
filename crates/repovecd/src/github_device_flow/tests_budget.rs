//! Tests for device-flow waits against the operation budget.
//!
//! They prove that sleeps, requests, and polls respect the shared deadline.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use repovec_core::github_oauth::{TokenPollOutcome, lifecycle::UnixSeconds};
use rstest::rstest;

use super::{
    super::polling::POLL_WAIT_SLICE,
    login_request,
    support::{
        CountingGenerations,
        FakeApi,
        FakeApiError,
        FakeStore,
        FakeStoreError,
        FixedWallClock,
        RecordingSleeper,
        issued,
    },
};
use crate::{
    github_device_flow::{
        CompletedDeviceFlow,
        DeviceFlowLoginRequest,
        DeviceFlowRunError,
        DeviceFlowRuntime,
        FlowControl,
        Sleeper,
        StdMonotonicClock,
        complete_device_flow,
    },
    tracing_test::capture_info_logs,
};

/// One device-flow run's outcome and its observable effects.
struct FlowRun {
    /// Result returned by the device flow.
    result: Result<CompletedDeviceFlow, DeviceFlowRunError<FakeApiError, FakeStoreError>>,
    /// OAuth fake recording request counts.
    api: FakeApi,
    /// Store fake holding committed credentials.
    store: FakeStore,
    /// Wait slices recorded by a recording sleeper.
    sleeps: Vec<Duration>,
}

/// Runs one device flow with `control` and `sleeper`.
fn execute<S: Sleeper>(
    request: &DeviceFlowLoginRequest,
    control: &dyn FlowControl,
    sleeper: &S,
) -> FlowRun {
    let api = FakeApi::new(vec![TokenPollOutcome::Authorized(issued("gho_secret"))]);
    let store = FakeStore::new();
    let clock = StdMonotonicClock;
    let wall = FixedWallClock {
        now: UnixSeconds::new(1_000),
    };
    let generations = CountingGenerations::starting_at(1);
    let runtime = DeviceFlowRuntime {
        api: &api,
        store: &store,
        sleeper,
        clock: &clock,
        wall: &wall,
        generations: &generations,
        control,
    };
    let result = complete_device_flow(&runtime, request, |_| {});
    FlowRun {
        result,
        api,
        store,
        sleeps: Vec::new(),
    }
}

/// Runs one device flow with a recording sleeper and returns its slices too.
fn run_recorded(request: &DeviceFlowLoginRequest, control: &dyn FlowControl) -> FlowRun {
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let mut run = execute(request, control, &sleeper);
    run.sleeps = sleeper.sleeps.borrow().clone();
    run
}

/// Control whose remaining budget is too short for one polling wait.
struct TightBudget {
    /// Time left before the operation deadline.
    remaining: Duration,
}

impl FlowControl for TightBudget {
    fn should_abort(&self) -> bool { false }

    fn step_limit(&self) -> Option<Duration> { Some(self.remaining) }

    fn step_deadline(&self) -> Option<Instant> {
        (!self.remaining.is_zero()).then(|| Instant::now() + self.remaining)
    }

    fn sleep_limit(&self) -> Option<Duration> { Some(self.remaining) }
}

#[rstest]
fn a_wait_past_the_budget_aborts_before_sleeping(login_request: DeviceFlowLoginRequest) {
    let run = run_recorded(
        &login_request,
        &TightBudget {
            remaining: Duration::from_secs(4),
        },
    );

    assert!(
        matches!(&run.result, Err(DeviceFlowRunError::Aborted)),
        "a wait longer than the remaining budget must abort, got {:?}",
        run.result
    );
    assert!(
        run.sleeps.is_empty(),
        "the flow must not sleep past the operation deadline"
    );
    assert!(
        run.store.credentials.borrow().is_empty(),
        "an aborted wait must not commit a credential"
    );
}

/// Control that takes one ample budget sample and then reports expiry.
///
/// This models a scheduling pause after the budget sample: the sampled value
/// is stale by the time the wait would begin.
struct ExpireAfterSample {
    /// Whether the stale budget sample has been taken.
    sampled: Cell<bool>,
    /// Whether the operation deadline has since arrived.
    expired: Cell<bool>,
}

impl ExpireAfterSample {
    /// Creates a control that has not yet sampled its budget.
    const fn new() -> Self {
        Self {
            sampled: Cell::new(false),
            expired: Cell::new(false),
        }
    }
}

impl FlowControl for ExpireAfterSample {
    fn should_abort(&self) -> bool { self.expired.get() }

    fn step_limit(&self) -> Option<Duration> {
        (!self.expired.get()).then(|| Duration::from_secs(30))
    }

    fn sleep_limit(&self) -> Option<Duration> {
        if self.expired.get() {
            return None;
        }
        let ample = Duration::from_secs(30);
        if self.sampled.replace(true) {
            return Some(ample);
        }
        // A pause between reading the clock and returning the sample lets the
        // deadline pass before the wait starts.
        self.expired.set(true);
        Some(ample)
    }
}

#[rstest]
fn expiry_between_the_budget_check_and_wait_starts_no_sleep(login_request: DeviceFlowLoginRequest) {
    let control = ExpireAfterSample::new();
    let run = run_recorded(&login_request, &control);

    assert!(
        control.sampled.get(),
        "the scenario requires one budget sample before expiry is observed"
    );
    assert!(
        matches!(&run.result, Err(DeviceFlowRunError::Aborted)),
        "expiry after the budget sample must abort, got {:?}",
        run.result
    );
    assert!(
        run.sleeps.is_empty(),
        "a stale budget sample must not start a full polling interval of sleep"
    );
    assert_eq!(
        run.api.poll_requests(),
        0,
        "expiry before the wait must not issue a token poll request"
    );
    assert!(
        run.store.credentials.borrow().is_empty(),
        "expiry before the wait must not commit a credential"
    );
}

/// Control whose budget expires after the first bounded wait slice.
struct ExpireAfterSlice {
    /// Number of budget samples taken so far.
    samples: Cell<u32>,
}

impl ExpireAfterSlice {
    /// Creates a control that allows exactly one budget sample.
    const fn new() -> Self {
        Self {
            samples: Cell::new(0),
        }
    }
}

impl FlowControl for ExpireAfterSlice {
    fn should_abort(&self) -> bool { false }

    fn step_limit(&self) -> Option<Duration> {
        (self.samples.get() <= 1).then(|| Duration::from_secs(30))
    }

    fn sleep_limit(&self) -> Option<Duration> {
        let sample = self.samples.get().saturating_add(1);
        self.samples.set(sample);
        (sample == 1).then(|| Duration::from_secs(30))
    }
}

#[rstest]
fn expiry_during_the_wait_bounds_the_sleep_to_one_slice(login_request: DeviceFlowLoginRequest) {
    let run = run_recorded(&login_request, &ExpireAfterSlice::new());

    assert!(
        matches!(&run.result, Err(DeviceFlowRunError::Aborted)),
        "expiry during the wait must abort, got {:?}",
        run.result
    );
    assert_eq!(
        run.sleeps,
        [POLL_WAIT_SLICE],
        "expiry must stop the wait after one bounded slice"
    );
    assert_eq!(
        run.api.poll_requests(),
        0,
        "expiry during the wait must not issue a token poll request"
    );
    assert!(
        run.store.credentials.borrow().is_empty(),
        "expiry during the wait must not commit a credential"
    );
}

#[rstest]
fn a_normal_polling_wait_uses_bounded_slices_without_aborting(
    login_request: DeviceFlowLoginRequest,
) {
    let run = run_recorded(
        &login_request,
        &TightBudget {
            remaining: Duration::from_secs(60),
        },
    );

    let completed = run.result.expect("a normal polling wait should complete");

    assert_eq!(
        completed.credential.access_token.secret(),
        "gho_secret",
        "a normal polling wait should release the authorized token"
    );
    assert!(
        run.sleeps.iter().all(|slice| *slice <= POLL_WAIT_SLICE),
        "a normal wait must use bounded slices, got {:?}",
        run.sleeps
    );
    assert_eq!(
        run.sleeps.iter().copied().sum::<Duration>(),
        Duration::from_secs(5),
        "a normal wait must total one polling interval"
    );
    assert_eq!(
        run.api.poll_requests(),
        1,
        "a normal wait must issue one token poll after the wait"
    );
    assert_eq!(
        run.store.credentials.borrow().len(),
        1,
        "a completed poll must commit one credential"
    );
}

/// Control whose budget expires after the wait and before the token request.
struct BudgetExpiresBeforeRequest;

impl FlowControl for BudgetExpiresBeforeRequest {
    fn should_abort(&self) -> bool { false }

    fn step_limit(&self) -> Option<Duration> { None }

    fn step_deadline(&self) -> Option<Instant> { None }

    fn sleep_limit(&self) -> Option<Duration> { Some(Duration::from_secs(30)) }
}

#[rstest]
fn expiry_before_the_request_records_no_poll_attempt(login_request: DeviceFlowLoginRequest) {
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let (run, logs) =
        capture_info_logs(|| execute(&login_request, &BudgetExpiresBeforeRequest, &sleeper))
            .expect("capturing tracing logs should succeed");

    assert!(
        matches!(&run.result, Err(DeviceFlowRunError::Aborted)),
        "expiry before the request must abort, got {:?}",
        run.result
    );
    assert_eq!(
        run.api.poll_requests(),
        0,
        "expiry before the request must not issue a token poll"
    );
    assert!(
        !logs.contains("metric.github_device_flow_poll_attempt_total"),
        "a refused request must not record a poll attempt metric: {logs}"
    );
}
