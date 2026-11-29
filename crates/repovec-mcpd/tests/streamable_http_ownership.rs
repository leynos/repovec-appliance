//! Response ownership and shutdown tests for the MCP endpoint.
//!
//! The ownership case uses equal JSON-RPC ids with different admitted callers,
//! so a shared channel or a backend that ignored the caller would return the
//! same marker twice. The shutdown case keeps an SSE stream open and proves
//! that graceful shutdown ends it and stops accepting connections.

mod common;

use std::time::Duration;

use common::{
    TestServer,
    content_type,
    raw::sse_events,
    requests::{LEGACY_VERSIONS, LegacyCall, ModernCall, legacy_call, modern_call},
    wire::{at, report_ready, wait_for_shutdown},
};
use pretty_assertions::assert_eq;
use repovec_mcpd::{
    testing::{AcceptingAdmission, FakeBackend, HeaderAdmission},
    transport::{Endpoint, ServeSettings, serve},
};
use reqwest::StatusCode;
use rstest::rstest;
use serde_json::Value;
use tokio::sync::oneshot;

#[tokio::test]
async fn concurrent_requests_with_equal_ids_receive_their_own_result() {
    let server = TestServer::start(
        FakeBackend::new().with_barrier(2),
        HeaderAdmission::new("x-test-principal"),
    )
    .await;

    let alice_request = modern_call(server.client(), &server.url(), ModernCall::new(7, "echo"))
        .header("X-Test-Principal", "alice")
        .send();
    let bob_request = modern_call(server.client(), &server.url(), ModernCall::new(7, "echo"))
        .header("X-Test-Principal", "bob")
        .send();
    let (alice_result, bob_result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(alice_request, bob_request)
    })
    .await
    .expect("both calls reach the backend before either returns");
    let alice_response = alice_result.expect("alice's request is sent");
    let bob_response = bob_result.expect("bob's request is sent");

    assert_eq!(
        alice_response.status(),
        StatusCode::OK,
        "alice's request must succeed"
    );
    assert_eq!(
        bob_response.status(),
        StatusCode::OK,
        "bob's request must succeed"
    );
    let alice_body: Value = alice_response.json().await.expect("alice's body is JSON");
    let bob_body: Value = bob_response.json().await.expect("bob's body is JSON");

    assert_eq!(
        at(&alice_body, "/id"),
        at(&bob_body, "/id"),
        "both requests carry the same id"
    );
    assert_eq!(
        at(&alice_body, "/result/content/0/text"),
        "caller=alice;tool=echo",
        "alice receives only her own result"
    );
    assert_eq!(
        at(&bob_body, "/result/content/0/text"),
        "caller=bob;tool=echo",
        "bob receives only his own result"
    );
}

#[rstest]
#[case::modern(true)]
#[case::legacy(false)]
#[tokio::test]
async fn a_client_disconnect_cancels_the_backend_call(#[case] is_modern: bool) {
    let backend = FakeBackend::new()
        .with_progress()
        .with_delay(Duration::from_secs(30));
    let server = TestServer::start(backend.clone(), AcceptingAdmission::new("alice")).await;
    let client = reqwest::Client::new();
    let request = if is_modern {
        modern_call(
            &client,
            &server.url(),
            ModernCall::new(30, "echo").with_progress(),
        )
    } else {
        legacy_call(
            &client,
            &server.url(),
            LegacyCall::new(LEGACY_VERSIONS[0], 30).with_progress(),
        )
    };
    let mut response = request.send().await.expect("the request is sent");
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "the progress-reporting call keeps an SSE stream open"
    );
    let first = tokio::time::timeout(Duration::from_secs(5), response.chunk())
        .await
        .expect("the first event arrives")
        .expect("the response body is readable")
        .expect("the response has a first chunk");
    assert!(
        !first.is_empty(),
        "the first chunk carries the progress event"
    );
    drop(response);

    for _ in 0..500 {
        if backend.cancelled_calls() >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        backend.cancelled_calls() >= 1,
        "a client disconnect must cancel the backend call in both eras"
    );
}

#[tokio::test]
async fn shutdown_ends_an_open_stream_and_stops_accepting_connections() {
    let backend = FakeBackend::new()
        .with_progress()
        .with_delay(Duration::from_secs(30));
    let (ready_sender, ready_receiver) = oneshot::channel();
    let (shutdown_sender, shutdown_receiver) = oneshot::channel();
    let serving_backend = backend.clone();
    let task = tokio::spawn(async move {
        serve(
            Endpoint::new(serving_backend, AcceptingAdmission::new("alice")),
            ServeSettings::ephemeral(),
            wait_for_shutdown(shutdown_receiver),
            move |address| report_ready(ready_sender, address),
        )
        .await
    });
    let address = ready_receiver
        .await
        .expect("the server reports its address");
    let url = format!("http://{address}/mcp");
    let client = reqwest::Client::new();

    let response = modern_call(&client, &url, ModernCall::new(20, "echo").with_progress())
        .send()
        .await
        .expect("the request is sent");
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "the progress-reporting call keeps an SSE stream open"
    );
    let body_task = tokio::spawn(async move { response.text().await });

    for _ in 0..200 {
        if !backend.calls().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !backend.calls().is_empty(),
        "the backend must have started the call before shutdown"
    );

    shutdown_sender
        .send(())
        .expect("the server is still listening");
    let body = tokio::time::timeout(Duration::from_secs(5), body_task)
        .await
        .expect("shutdown ends the open stream")
        .expect("the body task joins");
    if let Ok(text) = body {
        assert!(
            !sse_events(&text).is_empty(),
            "a cleanly ended stream still carries the events already sent"
        );
    }

    assert!(
        backend.cancelled_calls() >= 1,
        "shutdown must cancel the backend call that owned the open stream"
    );

    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("the server stops after shutdown")
        .expect("the server task joins")
        .expect("the server stops without an error");

    let after = client.post(&url).send().await;
    assert!(
        after.is_err(),
        "shutdown must stop accepting new connections"
    );
}
