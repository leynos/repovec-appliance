//! End-to-end contract tests for the Streamable HTTP endpoint.
//!
//! Each test drives the real server over loopback with `reqwest`. The fake
//! backend reports the admitted caller in its result, so the tests observe the
//! caller's identity as well as the wire protocol.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use std::sync::Arc;

use pretty_assertions::assert_eq;
use repovec_mcpd::testing::{AcceptingAdmission, FakeBackend};
use repovec_mcpd_test_support::{
    HarnessResult,
    TestServer,
    at,
    content_type,
    has_session_header,
    partition_support::{Post, send_post},
    raw::sse_events,
    requests::{MODERN_VERSION, ModernCall, modern_call},
};
use reqwest::StatusCode;
use rmcp::model::{JsonObject, Tool};
use serde_json::{Value, json};

#[tokio::test]
async fn a_modern_tool_call_returns_one_json_result() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;
    let response = modern_call(server.client(), &server.url(), ModernCall::new(1, "echo"))
        .send()
        .await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a modern tool call must succeed"
    );
    assert_eq!(
        content_type(&response),
        "application/json",
        "a result without notifications uses JSON mode"
    );
    assert!(
        !has_session_header(&response),
        "the stateless server must not issue a session header"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/id")?,
        json!(1),
        "the response carries the request id"
    );
    assert_eq!(
        at(&body, "/result/content/0/text")?,
        json!("caller=alice;tool=echo"),
        "the result is the admitted caller's own result"
    );
    insta::assert_json_snapshot!("modern_tool_call", body);
    Ok(())
}

#[tokio::test]
async fn a_progress_notification_switches_the_response_to_sse() -> HarnessResult<()> {
    let server = TestServer::start(
        FakeBackend::new().with_progress(),
        AcceptingAdmission::new("alice"),
    )
    .await?;
    let response = modern_call(
        server.client(),
        &server.url(),
        ModernCall::new(2, "echo").with_progress(),
    )
    .send()
    .await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a progress-reporting call must succeed"
    );
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "a notification before the result uses SSE mode"
    );
    assert!(
        !has_session_header(&response),
        "the stateless server must not issue a session header"
    );
    let body = response.text().await?;
    let events = sse_events(&body)?;
    assert_eq!(
        events.len(),
        2,
        "the stream carries one notification and one final result"
    );
    let first = events.first().expect("the stream has a first event");
    assert_eq!(
        at(first, "/method")?,
        json!("notifications/progress"),
        "the first event is the progress notification"
    );
    let final_event = events.get(1).expect("the stream has a final event");
    assert_eq!(
        at(final_event, "/id")?,
        json!(2),
        "the final event is the response to the request"
    );
    assert_eq!(
        at(final_event, "/result/content/0/text")?,
        json!("caller=alice;tool=echo"),
        "the final event carries the caller's own result"
    );
    insta::assert_snapshot!("modern_progress_sse", body.trim_end());
    Ok(())
}

#[tokio::test]
async fn progress_without_a_token_returns_json() -> HarnessResult<()> {
    let server = TestServer::start(
        FakeBackend::new().with_progress(),
        AcceptingAdmission::new("alice"),
    )
    .await?;
    let response = modern_call(server.client(), &server.url(), ModernCall::new(50, "echo"))
        .send()
        .await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a call without a progress token succeeds"
    );
    assert_eq!(
        content_type(&response),
        "application/json",
        "a dropped progress update does not force SSE mode"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/id")?,
        json!(50),
        "the response answers the request"
    );
    assert_eq!(
        at(&body, "/result/isError")?,
        json!(false),
        "the dropped progress update is not an error"
    );
    Ok(())
}

#[tokio::test]
async fn get_and_delete_are_refused_with_method_not_allowed() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;

    let get = server
        .client()
        .get(server.url())
        .header("Accept", "text/event-stream")
        .send()
        .await?;
    assert_eq!(
        get.status(),
        StatusCode::METHOD_NOT_ALLOWED,
        "the removed standalone stream must be refused"
    );
    assert_eq!(
        get.headers()
            .get(reqwest::header::ALLOW)
            .and_then(|value| value.to_str().ok()),
        Some("POST"),
        "the endpoint advertises POST only"
    );

    let delete = server.client().delete(server.url()).send().await?;
    assert_eq!(
        delete.status(),
        StatusCode::METHOD_NOT_ALLOWED,
        "the removed session DELETE must be refused"
    );
    Ok(())
}

#[tokio::test]
async fn a_modern_tools_list_returns_the_catalogue_and_cache_hints() -> HarnessResult<()> {
    let tool = Tool::new("echo", "Echo the caller", Arc::new(JsonObject::new()));
    let server = TestServer::start(
        FakeBackend::new().with_tools(vec![tool]),
        AcceptingAdmission::new("alice"),
    )
    .await?;
    let response = send_post(
        &server,
        Post::json(
            MODERN_VERSION,
            &json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/list",
                "params": { "_meta": {
                    "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
                    "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                    "io.modelcontextprotocol/clientCapabilities": {}
                } }
            }),
        )
        .method("tools/list"),
    )
    .await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a modern tools/list request succeeds"
    );
    assert_eq!(
        content_type(&response),
        "application/json",
        "the catalogue is returned as JSON"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/result/tools/0/name")?,
        json!("echo"),
        "the catalogue comes from the backend"
    );
    assert!(
        body.pointer("/result/ttlMs").is_some(),
        "a modern catalogue carries a cache TTL hint"
    );
    assert!(
        body.pointer("/result/cacheScope").is_some(),
        "a modern catalogue carries a cache scope hint"
    );
    Ok(())
}

#[tokio::test]
async fn the_host_allowlist_refuses_an_unlisted_host() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;

    let refused = modern_call(server.client(), &server.url(), ModernCall::new(60, "echo"))
        .header("Host", "evil.example")
        .send()
        .await?;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "an unlisted Host is refused before the protocol service"
    );

    for (id, host) in [(61, "127.0.0.1"), (62, "localhost"), (63, "[::1]")] {
        let accepted = modern_call(server.client(), &server.url(), ModernCall::new(id, "echo"))
            .header("Host", host)
            .send()
            .await?;
        assert_eq!(
            accepted.status(),
            StatusCode::OK,
            "the allowed Host {host} is accepted"
        );
    }
    Ok(())
}
