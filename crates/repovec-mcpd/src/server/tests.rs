//! Unit tests for the inbound MCP protocol adapter.
//!
//! The tests exercise the handler's mapping helpers directly, with the
//! application ports replaced by fakes. The loopback contract tests in
//! `tests/` exercise the same handler through RMCP and HTTP.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rmcp::{
    ErrorData as McpError,
    ServerHandler,
    model::{
        CallToolRequestParams,
        CallToolResponse,
        ErrorCode,
        Extensions,
        JsonObject,
        ProtocolVersion,
        Tool,
    },
};
use rstest::rstest;
use tokio::sync::watch;

use super::{
    McpServerHandler,
    SUPPORTED_PROTOCOL_VERSIONS,
    admitted_caller,
    call_tool_for,
    list_tools_for,
};
use crate::{
    application::{
        BackendError,
        CallContext,
        Caller,
        Cancellation,
        ProgressFuture,
        ProgressSink,
        ProgressUpdate,
    },
    testing::{FakeBackend, FakeResult, RecordedCall},
};

/// Records the progress updates a handler forwards.
#[derive(Debug, Default)]
struct RecordingSink {
    /// Updates received, in order.
    updates: Mutex<Vec<ProgressUpdate>>,
}

impl RecordingSink {
    /// Returns the recorded updates.
    fn updates(&self) -> Vec<ProgressUpdate> {
        self.updates
            .lock()
            .expect("the recording sink mutex is not poisoned")
            .clone()
    }
}

impl ProgressSink for RecordingSink {
    fn report(&self, update: ProgressUpdate) -> ProgressFuture<'_> {
        self.updates
            .lock()
            .expect("the recording sink mutex is not poisoned")
            .push(update);
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Builds a call context with a live cancellation sender and a recording sink.
fn test_context() -> (watch::Sender<bool>, Arc<RecordingSink>, CallContext) {
    let (sender, receiver) = watch::channel(false);
    let sink = Arc::new(RecordingSink::default());
    let context = CallContext::new(Cancellation::new(receiver), sink.clone());
    (sender, sink, context)
}

/// Builds RMCP extensions containing an HTTP request that carries the caller.
fn extensions_with_caller(caller: Caller) -> Extensions {
    let (mut parts, ()) = axum::http::Request::builder()
        .uri("/mcp")
        .body(())
        .expect("the test request builds")
        .into_parts();
    parts.extensions.insert(caller);
    let mut extensions = Extensions::new();
    extensions.insert(parts);
    extensions
}

/// Builds a minimal catalogue entry.
fn echo_tool() -> Tool { Tool::new("echo", "Echo the caller", Arc::new(JsonObject::new())) }

/// Extracts the first text block from a tool result.
fn first_text(result: &rmcp::model::CallToolResult) -> &str {
    result
        .content
        .first()
        .and_then(rmcp::model::ContentBlock::as_text)
        .map_or("", |text| text.text.as_str())
}

#[test]
fn capabilities_advertise_tools_only() {
    let handler = McpServerHandler::new(FakeBackend::new());
    let capabilities = handler.get_info().capabilities;

    assert!(
        capabilities.tools.is_some(),
        "the handler must advertise tools"
    );
    assert!(
        capabilities.resources.is_none(),
        "resources must stay unadvertised"
    );
    assert!(
        capabilities.prompts.is_none(),
        "prompts must stay unadvertised"
    );
    assert!(
        capabilities.completions.is_none(),
        "completions must stay unadvertised"
    );
    assert!(
        capabilities.logging.is_none(),
        "logging must stay unadvertised"
    );
    assert!(
        capabilities.experimental.is_none(),
        "experimental capabilities must stay unadvertised"
    );
    assert!(
        capabilities.extensions.is_none(),
        "extensions such as tasks must stay unadvertised"
    );
    let tools = capabilities.tools.expect("tools are advertised");
    assert!(
        tools.list_changed.is_none(),
        "the catalogue is static, so list-change notifications stay off"
    );
}

#[test]
fn supported_versions_cover_both_eras_without_the_removed_transport() {
    let handler = McpServerHandler::new(FakeBackend::new());
    let versions = handler.supported_protocol_versions();

    assert_eq!(
        versions.as_ref(),
        SUPPORTED_PROTOCOL_VERSIONS,
        "the advertised versions must match the transport contract"
    );
    assert!(
        versions.contains(&ProtocolVersion::V_2026_07_28),
        "the modern revision must be served"
    );
    assert!(
        versions.contains(&ProtocolVersion::V_2025_11_25),
        "the newest legacy revision must be served"
    );
    assert!(
        versions.contains(&ProtocolVersion::V_2025_03_26),
        "the oldest Streamable HTTP revision must be served"
    );
    assert!(
        !versions.contains(&ProtocolVersion::V_2024_11_05),
        "the removed HTTP+SSE revision must not be advertised"
    );
}

#[test]
fn admitted_caller_returns_the_inserted_caller() {
    let extensions = extensions_with_caller(Caller::for_test("alice"));
    let caller = admitted_caller(&extensions).expect("the request carries a caller");

    assert_eq!(
        caller.subject(),
        "alice",
        "the handler must use the caller admission produced"
    );
}

#[test]
fn admitted_caller_refuses_an_unadmitted_request() {
    let error = admitted_caller(&Extensions::new())
        .expect_err("a request without admission must be refused");

    assert_eq!(
        error.code,
        ErrorCode::INTERNAL_ERROR,
        "an unadmitted request is a server defect, not a client error"
    );
}

#[tokio::test]
async fn list_tools_returns_the_backend_catalogue() {
    let tool = echo_tool();
    let backend = FakeBackend::new().with_tools(vec![tool.clone()]);
    let caller = Caller::for_test("alice");

    let result = list_tools_for(&backend, &caller)
        .await
        .expect("the catalogue is served");

    assert_eq!(
        result.tools,
        vec![tool],
        "the handler must return the backend's catalogue unchanged"
    );
    assert_eq!(
        backend.catalogue_callers(),
        vec!["alice".to_owned()],
        "the catalogue must be requested on behalf of the admitted caller"
    );
}

#[tokio::test]
async fn list_tools_reports_a_backend_failure_instead_of_an_empty_catalogue() {
    let backend = FakeBackend::new().with_catalogue_error(BackendError::Unavailable);

    let error = list_tools_for(&backend, &Caller::for_test("alice"))
        .await
        .expect_err("a failed catalogue must not become an empty success");

    assert_eq!(
        error.code,
        ErrorCode::INTERNAL_ERROR,
        "an unavailable backend is a protocol-level internal error"
    );
}

#[tokio::test]
async fn call_tool_returns_the_backend_result() {
    let backend = FakeBackend::new();
    let (_sender, _sink, context) = test_context();
    let caller = Caller::for_test("alice");

    let response = call_tool_for(
        &backend,
        &caller,
        CallToolRequestParams::new("echo"),
        context,
    )
    .await
    .expect("the tool call succeeds");

    let CallToolResponse::Complete(result) = response else {
        panic!("the fake backend completes every call");
    };
    assert_eq!(
        result.is_error,
        Some(false),
        "a successful call must not be marked as an error"
    );
    assert_eq!(
        first_text(&result),
        "caller=alice;tool=echo",
        "the result must be the backend's own result"
    );
    assert_eq!(
        backend.calls(),
        vec![RecordedCall {
            caller: "alice".to_owned(),
            tool: "echo".to_owned(),
        }],
        "the call must reach the backend on behalf of the admitted caller"
    );
}

#[tokio::test]
async fn call_tool_reports_an_invalid_request_as_a_tool_error() {
    let backend =
        FakeBackend::new().with_result(FakeResult::InvalidRequest("bad argument".to_owned()));
    let (_sender, _sink, context) = test_context();

    let response = call_tool_for(
        &backend,
        &Caller::for_test("alice"),
        CallToolRequestParams::new("echo"),
        context,
    )
    .await
    .expect("an invalid request is a tool error, not a protocol error");

    let CallToolResponse::Complete(result) = response else {
        panic!("an invalid request still completes the call");
    };
    assert_eq!(
        result.is_error,
        Some(true),
        "an invalid request must be marked as an error"
    );
    assert_eq!(
        first_text(&result),
        "bad argument",
        "the caller must see why the request was invalid"
    );
}

#[rstest]
#[case::unavailable(FakeResult::Unavailable)]
#[case::internal(FakeResult::Internal)]
#[tokio::test]
async fn call_tool_reports_an_operational_failure_as_a_protocol_error(#[case] result: FakeResult) {
    let backend = FakeBackend::new().with_result(result);
    let (_sender, _sink, context) = test_context();

    let error = call_tool_for(
        &backend,
        &Caller::for_test("alice"),
        CallToolRequestParams::new("echo"),
        context,
    )
    .await
    .expect_err("an operational failure must not fabricate a result");

    assert_eq!(
        error.code,
        ErrorCode::INTERNAL_ERROR,
        "an operational failure is a protocol-level internal error"
    );
}

#[tokio::test]
async fn call_tool_forwards_progress_updates() {
    let backend = FakeBackend::new().with_progress();
    let (_sender, sink, context) = test_context();

    let _response = call_tool_for(
        &backend,
        &Caller::for_test("alice"),
        CallToolRequestParams::new("echo"),
        context,
    )
    .await
    .expect("the tool call succeeds");

    assert_eq!(
        sink.updates(),
        vec![ProgressUpdate {
            completed: 1,
            total: Some(2),
            message: Some("halfway".to_owned()),
        }],
        "the handler must forward the backend's progress update"
    );
}

#[tokio::test]
async fn cancellation_signal_reports_and_resolves() {
    let (sender, receiver) = watch::channel(false);
    let mut cancellation = Cancellation::new(receiver);

    assert!(
        !cancellation.is_cancelled(),
        "a fresh request is not cancelled"
    );
    sender.send(true).expect("the receiver is alive");
    assert!(
        cancellation.is_cancelled(),
        "a signalled request reports cancellation"
    );
    tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
        .await
        .expect("cancellation resolves immediately");
}

#[tokio::test]
async fn a_dropped_sender_ends_cancellation_waits() {
    let (sender, receiver) = watch::channel(false);
    let mut cancellation = Cancellation::new(receiver);
    drop(sender);

    tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
        .await
        .expect("a closed cancellation channel ends the wait");
}

#[test]
fn protocol_errors_carry_a_stable_message() {
    let error = McpError::internal_error(BackendError::Unavailable.to_string(), None);

    assert_eq!(
        error.message.as_ref(),
        "the tool backend is unavailable",
        "the protocol error keeps the semantic failure message"
    );
}
