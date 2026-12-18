//! Tests for device-flow failures raised by the injected adapters.
//!
//! These cases script an unusable wall clock or random source and assert the
//! flow ends before any credential is committed.

use std::cell::RefCell;

use repovec_core::github_oauth::{
    ClientId,
    TokenPollOutcome,
    lifecycle::{ClockError, GenerationError, UnixSeconds},
};
use rstest::{fixture, rstest};

use super::support::{
    CountingGenerations,
    FailingGenerations,
    FailingWallClock,
    FakeApi,
    FakeStore,
    FixedWallClock,
    RecordingSleeper,
    issued,
};
use crate::github_device_flow::{
    DeviceFlowLoginRequest,
    DeviceFlowRunError,
    DeviceFlowRuntime,
    NeverAbort,
    StdMonotonicClock,
    complete_device_flow,
};

#[rstest]
fn an_unusable_wall_clock_ends_the_flow(login_request: DeviceFlowLoginRequest) {
    let api = FakeApi::new(Vec::new());
    let store = FakeStore::new();
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let clock = StdMonotonicClock;
    let wall = FailingWallClock;
    let generations = CountingGenerations::starting_at(1);
    let control = NeverAbort;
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
        matches!(
            result,
            Err(DeviceFlowRunError::Clock(ClockError::BeforeEpoch))
        ),
        "an unusable clock must end the flow before any request"
    );
    assert_eq!(
        api.device_code_requests(),
        0,
        "an unusable clock must prevent the device-code request"
    );
    assert!(
        store.credentials.borrow().is_empty(),
        "no credential may be committed without an issuance time"
    );
}

#[rstest]
fn an_unavailable_generation_source_ends_the_flow(login_request: DeviceFlowLoginRequest) {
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
    let generations = FailingGenerations;
    let control = NeverAbort;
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
        matches!(
            result,
            Err(DeviceFlowRunError::Generation(GenerationError::Unavailable))
        ),
        "an unavailable random source must end the flow without a commit"
    );
    assert_eq!(
        api.device_code_requests(),
        1,
        "the flow requests one device code before polling"
    );
    assert!(
        store.credentials.borrow().is_empty(),
        "no credential may be committed without a generation"
    );
}

#[fixture]
fn login_request() -> DeviceFlowLoginRequest {
    DeviceFlowLoginRequest {
        client_id: ClientId::new("client"),
        scopes: vec!["repo".into()],
    }
}
