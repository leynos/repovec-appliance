//! Tests for device-flow orchestration.
//!
//! They cover prompt ordering, polling, expiry, and storage publication.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use monotony::test_util::QueuedMonotonicClock;
use repovec_core::github_oauth::{ClientId, TokenPollOutcome, lifecycle::UnixSeconds};
use rstest::{fixture, rstest};

use super::{
    DeviceFlowLoginRequest,
    DeviceFlowRunError,
    DeviceFlowRuntime,
    NeverAbort,
    StdMonotonicClock,
    TerminalDeviceFlowError,
    complete_device_flow,
    polling::POLL_WAIT_SLICE,
};
use crate::tracing_test::capture_info_logs;

#[path = "tests_support.rs"]
mod support;

use support::{
    CountingGenerations,
    FakeApi,
    FakeApiError,
    FakeStore,
    FakeStoreError,
    FixedWallClock,
    RecordingSleeper,
    issued,
};

#[rstest]
fn happy_path_stores_the_authorized_token(
    login_request: DeviceFlowLoginRequest,
    recording_sleeper: RecordingSleeper,
) {
    let api = FakeApi::new(vec![
        TokenPollOutcome::AuthorizationPending,
        TokenPollOutcome::Authorized(issued("gho_secret")),
    ]);
    let store = FakeStore::new();

    let runtime = DeviceFlowRuntime::new(&api, &store, &recording_sleeper);
    let result = complete_device_flow(&runtime, &login_request, |_| {})
        .expect("device flow should complete");

    assert_eq!(
        result.prompt.user_code.as_str(),
        "ABCD-1234",
        "the completed flow returns the prompt user code"
    );
    assert_eq!(
        result.credential.access_token.secret(),
        "gho_secret",
        "the completed flow returns the authorized access token"
    );
    assert_eq!(
        store
            .credentials
            .borrow()
            .first()
            .expect("one credential should be committed")
            .credential
            .access_token
            .secret(),
        "gho_secret",
        "the stored credential carries the authorized access token"
    );
    let sleeps = recording_sleeper.sleeps.borrow();
    assert!(
        sleeps.iter().all(|slice| *slice <= POLL_WAIT_SLICE),
        "each wait slice must stay within the bounded slice, got {sleeps:?}"
    );
    assert_eq!(
        sleeps.iter().copied().sum::<Duration>(),
        Duration::from_secs(10),
        "two polling attempts must wait two advertised intervals"
    );
}

#[rstest]
fn slow_down_increases_the_next_sleep(
    login_request: DeviceFlowLoginRequest,
    recording_sleeper: RecordingSleeper,
) {
    let api = FakeApi::new(vec![
        TokenPollOutcome::SlowDown,
        TokenPollOutcome::Authorized(issued("gho_secret")),
    ]);
    let store = FakeStore::new();

    let runtime = DeviceFlowRuntime::new(&api, &store, &recording_sleeper);
    complete_device_flow(&runtime, &login_request, |_| {}).expect("device flow should complete");

    let sleeps = recording_sleeper.sleeps.borrow();
    assert!(
        sleeps.iter().all(|slice| *slice <= POLL_WAIT_SLICE),
        "each wait slice must stay within the bounded slice, got {sleeps:?}"
    );
    assert_eq!(
        sleeps.iter().copied().sum::<Duration>(),
        Duration::from_secs(15),
        "a slowdown must extend the cumulative polling wait from 5 to 15 seconds"
    );
}

#[rstest]
fn expiry_uses_the_injected_clock(login_request: DeviceFlowLoginRequest) {
    let api = FakeApi::new(vec![TokenPollOutcome::AuthorizationPending])
        .with_expires_in(Duration::from_secs(9));
    let store = FakeStore::new();
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let started_at = Instant::now()
        .checked_add(Duration::from_secs(60))
        .expect("test instant should support adding one minute");
    let clock =
        QueuedMonotonicClock::from_instants([started_at, started_at + Duration::from_secs(5)]);

    let runtime = DeviceFlowRuntime::with_clock(&api, &store, &sleeper, &clock);
    let result = complete_device_flow(&runtime, &login_request, |_| {});

    assert!(
        matches!(
            result,
            Err(DeviceFlowRunError::Terminal(
                TerminalDeviceFlowError::ExpiredToken
            ))
        ),
        "the injected clock must expose local expiry, got {result:?}"
    );
    assert!(
        sleeper.sleeps.borrow().is_empty(),
        "expiry before the first wait must not sleep"
    );
}

#[rstest]
fn local_expiry_emits_terminal_metric(login_request: DeviceFlowLoginRequest) {
    let api = FakeApi::new(vec![TokenPollOutcome::AuthorizationPending])
        .with_expires_in(Duration::from_secs(4));
    let store = FakeStore::new();
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let runtime = DeviceFlowRuntime::new(&api, &store, &sleeper);

    let (result, logs) =
        capture_info_logs(|| complete_device_flow(&runtime, &login_request, |_| {}))
            .expect("capturing tracing logs should succeed");

    assert!(
        matches!(
            result,
            Err(DeviceFlowRunError::Terminal(
                TerminalDeviceFlowError::ExpiredToken
            ))
        ),
        "local expiry must return ExpiredToken, got {result:?}"
    );
    assert!(
        logs.contains("metric.github_device_flow_terminal_total"),
        "local expiry must emit the terminal outcome metric"
    );
    assert!(
        logs.contains("expired_token"),
        "the terminal metric labels the expired outcome"
    );
}

#[rstest]
fn prompt_is_presented_before_first_sleep_or_poll(login_request: DeviceFlowLoginRequest) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let api = FakeApi::new(vec![TokenPollOutcome::AccessDenied]).with_events(Rc::clone(&events));
    let store = FakeStore::new();
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: Some(Rc::clone(&events)),
    };

    let runtime = DeviceFlowRuntime::new(&api, &store, &sleeper);
    let result = complete_device_flow(&runtime, &login_request, |prompt| {
        assert_eq!(
            prompt.user_code.as_str(),
            "ABCD-1234",
            "the prompt presents the server-issued user code"
        );
        events.borrow_mut().push("prompt");
    });

    assert!(
        matches!(
            result,
            Err(DeviceFlowRunError::Terminal(
                TerminalDeviceFlowError::AccessDenied
            ))
        ),
        "the scripted denial must end the flow, got {result:?}"
    );
    let recorded = events.borrow();
    let first = recorded.first().copied();
    assert_eq!(first, Some("prompt"), "prompt must be first");
    assert_eq!(
        recorded.last().copied(),
        Some("poll"),
        "the token poll must follow every wait slice, got {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .skip(1)
            .take(recorded.len().saturating_sub(2))
            .all(|event| *event == "sleep"),
        "only bounded wait slices may separate the prompt and poll, got {recorded:?}"
    );
}

#[rstest]
fn reused_sleeper_starts_expiry_clock_per_login(
    login_request: DeviceFlowLoginRequest,
    recording_sleeper: RecordingSleeper,
) {
    let store = FakeStore::new();
    let first_api = FakeApi::new(vec![TokenPollOutcome::AccessDenied]);
    let first_runtime = DeviceFlowRuntime::new(&first_api, &store, &recording_sleeper);
    let first_result = complete_device_flow(&first_runtime, &login_request, |_| {});

    assert!(
        matches!(
            first_result,
            Err(DeviceFlowRunError::Terminal(
                TerminalDeviceFlowError::AccessDenied
            ))
        ),
        "the first login must end with access denial, got {first_result:?}"
    );

    let second_api = FakeApi::new(vec![TokenPollOutcome::Authorized(issued("gho_secret"))])
        .with_expires_in(Duration::from_secs(6));
    let second_runtime = DeviceFlowRuntime::new(&second_api, &store, &recording_sleeper);
    let second_result = complete_device_flow(&second_runtime, &login_request, |_| {});

    let completed = second_result.expect("second login should complete");
    assert_eq!(
        completed.credential.access_token.secret(),
        "gho_secret",
        "the second login returns its own access token"
    );
    assert_eq!(
        store
            .credentials
            .borrow()
            .first()
            .expect("one credential should be committed")
            .credential
            .access_token
            .secret(),
        "gho_secret",
        "the second login stores its own access token"
    );
}

#[rstest]
#[case::request_device_code(
    FakeApi::request_fails(FakeApiError::Request),
    FakeStore::new(),
    ExpectedRunError::OAuth(FakeApiError::Request)
)]
#[case::poll_token(
    FakeApi::poll_fails(FakeApiError::Poll),
    FakeStore::new(),
    ExpectedRunError::OAuth(FakeApiError::Poll)
)]
#[case::store(
    FakeApi::new(vec![TokenPollOutcome::Authorized(issued("gho_secret"))]),
    FakeStore::failing(FakeStoreError::Store),
    ExpectedRunError::Storage(FakeStoreError::Store),
)]
fn adapter_errors_are_propagated(
    login_request: DeviceFlowLoginRequest,
    #[case] api: FakeApi,
    #[case] store: FakeStore,
    #[case] expected_error: ExpectedRunError,
) {
    let sleeper = RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    };
    let runtime = DeviceFlowRuntime::new(&api, &store, &sleeper);
    let result = complete_device_flow(&runtime, &login_request, |_| {});

    match (result, expected_error) {
        (Err(DeviceFlowRunError::OAuth(actual)), ExpectedRunError::OAuth(expected_oauth)) => {
            assert_eq!(
                actual, expected_oauth,
                "the OAuth adapter error is propagated unchanged"
            );
        }
        (Err(DeviceFlowRunError::Storage(actual)), ExpectedRunError::Storage(expected_storage)) => {
            assert_eq!(
                actual, expected_storage,
                "the storage adapter error is propagated unchanged"
            );
        }
        (actual, unmatched_expected) => {
            panic!("expected {unmatched_expected:?}, got {actual:?}");
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExpectedRunError {
    OAuth(FakeApiError),
    Storage(FakeStoreError),
}

#[rstest]
fn the_issuance_time_and_generation_are_committed(login_request: DeviceFlowLoginRequest) {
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
    let generations = CountingGenerations::starting_at(7);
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

    let completed = complete_device_flow(&runtime, &login_request, |_| {})
        .expect("the device flow should complete");

    assert_eq!(
        completed.generation.to_u128(),
        7,
        "the completed flow should report the committed generation"
    );
    let stored = store.credentials.borrow();
    let record = stored.first().expect("one credential should be committed");
    assert_eq!(
        record.metadata.issued_at,
        UnixSeconds::new(1_000),
        "the conservative issuance time should be persisted"
    );
    assert_eq!(
        record.metadata.generation.to_u128(),
        7,
        "the committed record should carry the drawn generation"
    );
    assert!(
        !record.metadata.has_refresh,
        "a response without a refresh token must not claim refresh capability"
    );
}

#[fixture]
fn login_request() -> DeviceFlowLoginRequest {
    DeviceFlowLoginRequest {
        client_id: ClientId::new("client"),
        scopes: vec!["repo".into()],
    }
}

#[fixture]
fn recording_sleeper() -> RecordingSleeper {
    RecordingSleeper {
        sleeps: RefCell::new(Vec::new()),
        events: None,
    }
}

#[path = "tests_budget.rs"]
mod budget;
#[path = "tests_fallible_adapters.rs"]
mod fallible_adapters;
#[path = "tests_terminal.rs"]
mod terminal;
