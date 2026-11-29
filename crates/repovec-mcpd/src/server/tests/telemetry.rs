//! Telemetry unit tests for the inbound MCP protocol adapter.
//!
//! The tests capture the adapter's events and spans with a TRACE-level
//! subscriber and assert the bounded fields. The cancellation forwarder is
//! exercised for both a delivered cancellation and a request context that was
//! already dropped.

use rmcp::{model::CallToolRequestParams, service::ServiceError};
use tokio::sync::watch;

use super::{call_tool_for, forward_cancellation, log_progress_failure, test_context};
use crate::{application::Caller, testing::FakeBackend};

#[test]
fn telemetry_does_not_record_the_tool_name() {
    let (_outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            let backend = FakeBackend::new();
            let (_sender, _sink, context) = test_context();
            assert!(
                call_tool_for(
                    &backend,
                    &Caller::for_test("alice"),
                    CallToolRequestParams::new("secret-client-tool"),
                    context,
                )
                .await
                .is_ok(),
                "the tool call succeeds"
            );
        });
    })
    .expect("the logs are captured");

    assert!(
        logs.contains("served a tool call"),
        "the handler must emit its request event"
    );
    assert!(
        !logs.contains("secret-client-tool"),
        "client-supplied tool names must stay out of telemetry"
    );
}

#[test]
fn a_delivered_cancellation_is_recorded() {
    let (_outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            let (sender, receiver) = watch::channel(false);
            forward_cancellation(std::future::ready(()), sender).await;
            assert!(
                *receiver.borrow(),
                "the application context observes the cancellation"
            );
        });
    })
    .expect("the logs are captured");

    assert!(
        logs.contains("mcp_cancellation_propagated"),
        "a delivered cancellation is recorded"
    );
    assert!(
        logs.contains("delivered=true"),
        "the event records that the context received it"
    );
}

#[test]
fn a_closed_receiver_records_undelivered_cancellation() {
    let (_outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            let (sender, receiver) = watch::channel(false);
            drop(receiver);
            forward_cancellation(std::future::ready(()), sender).await;
        });
    })
    .expect("the logs are captured");

    assert!(
        logs.contains("mcp_cancellation_bridge_closed"),
        "a cancellation with no receiver is recorded"
    );
    assert!(
        logs.contains("delivered=false"),
        "the event records that the context was already gone"
    );
    assert!(
        logs.contains("cancelled=true"),
        "the event still records that cancellation fired"
    );
}

#[test]
fn a_progress_failure_logs_only_its_category() {
    let error = ServiceError::Cancelled {
        reason: Some("secret-client-data".to_owned()),
    };
    let (_outcome, logs) = repovec_test_helpers::capture_logs(|| log_progress_failure(&error))
        .expect("the logs are captured");

    assert!(
        logs.contains("progress_delivery"),
        "the failure event records its stable category:\n{logs}"
    );
    assert!(
        !logs.contains("secret-client-data"),
        "the transport error text must not reach telemetry:\n{logs}"
    );
}
