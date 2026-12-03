//! Telemetry tests for the Streamable HTTP endpoint.
//!
//! The tests install a TRACE-level formatting subscriber, drive the real
//! endpoint through `reqwest`, and assert the events reach the application's
//! collection path. One test proves the handler span excludes the
//! client-supplied tool name; the other proves that progress drops and
//! cancellation propagation carry their bounded fields.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use std::time::Duration;

use pretty_assertions::assert_eq;
use repovec_mcpd::testing::{AcceptingAdmission, DenyingAdmission, FakeBackend};
use repovec_mcpd_test_support::{
    HarnessError,
    HarnessResult,
    TestServer,
    at,
    content_type,
    requests::{ModernCall, modern_call},
    wait_for_cancellation,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

#[test]
fn handler_telemetry_does_not_record_the_tool_name() -> HarnessResult<()> {
    let (outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            let server =
                TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;
            let response = modern_call(
                server.client(),
                &server.url(),
                ModernCall::new(41, "secret-client-tool"),
            )
            .send()
            .await?;
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "the telemetry request succeeds"
            );
            server.stop().await
        })
    })
    .map_err(HarnessError::Capture)?;
    outcome?;

    let handler_lines: Vec<&str> = logs
        .lines()
        .filter(|line| line.contains("call_tool"))
        .collect();
    assert!(
        !handler_lines.is_empty(),
        "the handler's request span was captured"
    );
    for line in handler_lines {
        assert!(
            !line.contains("secret-client-tool"),
            "the handler span and event must not carry the tool name: {line}"
        );
    }
    Ok(())
}

/// Drives a progress-reporting call that supplied no progress token.
async fn drop_progress_without_token() -> HarnessResult<()> {
    let server = TestServer::start(
        FakeBackend::new().with_progress(),
        AcceptingAdmission::new("alice"),
    )
    .await?;
    let response = modern_call(server.client(), &server.url(), ModernCall::new(70, "echo"))
        .send()
        .await?;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the call without a progress token succeeds"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/result/isError")?,
        json!(false),
        "dropping the progress update is not an error"
    );
    server.stop().await
}

/// Drops an open progress stream and waits for the backend cancellation.
async fn cancel_open_call() -> HarnessResult<()> {
    let backend = FakeBackend::new()
        .with_progress()
        .with_delay(Duration::from_secs(30));
    let server = TestServer::start(backend.clone(), AcceptingAdmission::new("alice")).await?;
    let mut response = modern_call(
        server.client(),
        &server.url(),
        ModernCall::new(71, "echo").with_progress(),
    )
    .send()
    .await?;
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "a progress token keeps the response open until cancellation"
    );
    let first = tokio::time::timeout(Duration::from_secs(5), response.chunk())
        .await
        .map_err(|_| HarnessError::Timeout("the first SSE event".to_owned()))??
        .ok_or_else(|| HarnessError::MissingValue("the first SSE chunk".to_owned()))?;
    assert!(!first.is_empty(), "the first chunk is not empty");
    drop(response);

    wait_for_cancellation(&backend).await?;
    tokio::task::yield_now().await;
    server.stop().await
}

#[test]
fn endpoint_events_report_progress_and_cancellation() -> HarnessResult<()> {
    let (outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            drop_progress_without_token().await?;
            cancel_open_call().await
        })
    })
    .map_err(HarnessError::Capture)?;
    outcome?;

    for expected in [
        "mcp_progress_dropped",
        "has_token=false",
        "mcp_cancellation_propagated",
        "cancelled=true",
        "delivered=true",
    ] {
        assert!(
            logs.contains(expected),
            "the captured events should contain {expected}; logs were:\n{logs}"
        );
    }
    Ok(())
}

#[test]
fn admission_telemetry_bounds_a_custom_method() -> HarnessResult<()> {
    let (outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            let server =
                TestServer::start(FakeBackend::new(), DenyingAdmission::unavailable()).await?;
            let method = Method::from_bytes(b"X-Secret-Method").map_err(|error| {
                HarnessError::MissingValue(format!("the custom method: {error}"))
            })?;
            let response = server.client().request(method, server.url()).send().await?;
            assert_eq!(
                response.status(),
                StatusCode::SERVICE_UNAVAILABLE,
                "the custom method is denied before the protocol service"
            );
            server.stop().await
        })
    })
    .map_err(HarnessError::Capture)?;
    outcome?;

    assert!(
        logs.contains("method=\"OTHER\""),
        "the admission span records the bounded method class:\n{logs}"
    );
    assert!(
        !logs.contains("X-Secret-Method"),
        "the client-supplied method must not reach telemetry:\n{logs}"
    );
    Ok(())
}
