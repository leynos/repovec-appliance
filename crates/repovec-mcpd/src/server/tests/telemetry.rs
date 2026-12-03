//! Telemetry unit tests for the inbound MCP protocol adapter.
//!
//! The tests capture the adapter's events and spans with a TRACE-level
//! subscriber and assert the bounded fields. The cancellation forwarder is
//! exercised for both a delivered cancellation and a request context that was
//! already dropped.

use std::sync::Arc;

use rmcp::{
    model::{CallToolRequestParams, NumberOrString, ProgressNotificationParam, ProgressToken},
    service::ServiceError,
};
use tokio::sync::watch;

use super::{
    NotifyFuture,
    PeerProgressSink,
    ProgressNotifier,
    call_tool_for,
    forward_cancellation,
    test_context,
};
use crate::{
    application::{BackendError, Caller, ProgressSink, ProgressUpdate},
    testing::FakeBackend,
};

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

/// A notifier whose delivery always fails with sensitive error text.
struct FailingNotifier;

impl ProgressNotifier for FailingNotifier {
    fn notify(&self, _notification: ProgressNotificationParam) -> NotifyFuture<'_> {
        Box::pin(async {
            Err(ServiceError::Cancelled {
                reason: Some("secret-client-data".to_owned()),
            })
        })
    }
}

#[test]
fn a_progress_failure_returns_internal_and_hides_the_error_text() {
    let sink = PeerProgressSink {
        notifier: Arc::new(FailingNotifier),
        token: Some(ProgressToken(NumberOrString::String("progress-1".into()))),
    };
    let (outcome, logs) = repovec_test_helpers::capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test runtime builds");
        runtime.block_on(async {
            sink.report(ProgressUpdate {
                completed: 1,
                total: None,
                message: None,
            })
            .await
        })
    })
    .expect("the logs are captured");

    assert!(
        matches!(outcome, Err(BackendError::Internal)),
        "a delivery failure becomes an internal backend error"
    );
    assert!(
        logs.contains("progress_delivery"),
        "the failure event records its stable category:\n{logs}"
    );
    assert!(
        !logs.contains("secret-client-data"),
        "the transport error text must not reach telemetry:\n{logs}"
    );
}
