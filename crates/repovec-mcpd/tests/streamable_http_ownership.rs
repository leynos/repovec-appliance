//! Response ownership and shutdown tests for the MCP endpoint.
//!
//! The ownership case uses equal JSON-RPC ids with different admitted callers,
//! so a shared channel or a backend that ignored the caller would return the
//! same marker twice. The disconnect and shutdown cases keep an SSE stream
//! open and prove that the backend call is cancelled.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use std::{net::SocketAddr, time::Duration};

use pretty_assertions::assert_eq;
use repovec_mcpd::{
    testing::{AcceptingAdmission, FakeBackend, HeaderAdmission},
    transport::{Endpoint, ServeError, ServeSettings, serve},
};
use repovec_mcpd_test_support::{
    HarnessError,
    HarnessResult,
    TestServer,
    at,
    content_type,
    raw::sse_events,
    report_ready,
    requests::{LEGACY_VERSIONS, LegacyCall, ModernCall, legacy_call, modern_call},
    wait_for_shutdown,
};
use reqwest::StatusCode;
use rstest::rstest;
use serde_json::Value;
use tokio::{sync::oneshot, task::JoinHandle};

/// Waits until the fake backend has recorded one call.
async fn wait_for_call(backend: &FakeBackend) -> HarnessResult<()> {
    for _ in 0..500 {
        if !backend.calls().is_empty() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err(HarnessError::Timeout("a backend call".to_owned()))
}

/// Waits until the fake backend has observed cancellation.
async fn wait_for_cancellation(backend: &FakeBackend) -> HarnessResult<()> {
    for _ in 0..500 {
        if backend.cancelled_calls() >= 1 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err(HarnessError::Timeout("backend cancellation".to_owned()))
}

/// A directly spawned serving task for the shutdown cases.
struct ShutdownServer {
    /// The bound address.
    address: SocketAddr,
    /// Signals graceful shutdown.
    shutdown: oneshot::Sender<()>,
    /// The serving task.
    task: JoinHandle<Result<(), ServeError>>,
}

impl ShutdownServer {
    /// Starts the serving task on an ephemeral port.
    async fn start(backend: FakeBackend) -> HarnessResult<Self> {
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (shutdown_sender, shutdown_receiver) = oneshot::channel();
        let task = tokio::spawn(async move {
            serve(
                Endpoint::new(backend, AcceptingAdmission::new("alice")),
                ServeSettings::ephemeral(),
                wait_for_shutdown(shutdown_receiver),
                move |address| report_ready(ready_sender, address),
            )
            .await
        });
        let address = ready_receiver.await.map_err(|_| HarnessError::NotReady)?;
        Ok(Self {
            address,
            shutdown: shutdown_sender,
            task,
        })
    }

    /// Returns the `/mcp` URL.
    fn url(&self) -> String { format!("http://{}/mcp", self.address) }

    /// Signals shutdown and joins the serving task.
    async fn stop(self) -> HarnessResult<()> {
        if self.shutdown.send(()).is_err() {
            return Err(HarnessError::Serve(
                "the serving task ended before shutdown".to_owned(),
            ));
        }
        match tokio::time::timeout(Duration::from_secs(5), self.task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(HarnessError::Serve(error.to_string())),
            Ok(Err(join_error)) => Err(HarnessError::Serve(join_error.to_string())),
            Err(_) => Err(HarnessError::StopTimeout),
        }
    }
}

#[tokio::test]
async fn concurrent_requests_with_equal_ids_receive_their_own_result() -> HarnessResult<()> {
    let server = TestServer::start(
        FakeBackend::new().with_barrier(2),
        HeaderAdmission::new("x-test-principal"),
    )
    .await?;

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
    let alice_response = alice_result?;
    let bob_response = bob_result?;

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
    let alice_body: Value = alice_response.json().await?;
    let bob_body: Value = bob_response.json().await?;

    assert_eq!(
        at(&alice_body, "/id")?,
        at(&bob_body, "/id")?,
        "both requests carry the same id"
    );
    assert_eq!(
        at(&alice_body, "/result/content/0/text")?,
        "caller=alice;tool=echo",
        "alice receives only her own result"
    );
    assert_eq!(
        at(&bob_body, "/result/content/0/text")?,
        "caller=bob;tool=echo",
        "bob receives only his own result"
    );
    Ok(())
}

#[rstest]
#[case::modern(true)]
#[case::legacy(false)]
#[tokio::test]
async fn a_client_disconnect_cancels_the_backend_call(
    #[case] is_modern: bool,
) -> HarnessResult<()> {
    let backend = FakeBackend::new()
        .with_progress()
        .with_delay(Duration::from_secs(30));
    let server = TestServer::start(backend.clone(), AcceptingAdmission::new("alice")).await?;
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
    let mut response = request.send().await?;
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "the progress-reporting call keeps an SSE stream open"
    );
    let first = tokio::time::timeout(Duration::from_secs(5), response.chunk())
        .await
        .expect("the first event arrives")?
        .expect("the response has a first chunk");
    assert!(
        !first.is_empty(),
        "the first chunk carries the progress event"
    );
    drop(response);

    wait_for_cancellation(&backend).await
}

#[tokio::test]
async fn shutdown_ends_an_open_stream_and_stops_accepting_connections() -> HarnessResult<()> {
    let backend = FakeBackend::new()
        .with_progress()
        .with_delay(Duration::from_secs(30));
    let server = ShutdownServer::start(backend.clone()).await?;
    let url = server.url();
    let client = reqwest::Client::new();

    let response = modern_call(&client, &url, ModernCall::new(20, "echo").with_progress())
        .send()
        .await?;
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "the progress-reporting call keeps an SSE stream open"
    );
    let body_task = tokio::spawn(async move { response.text().await });
    wait_for_call(&backend).await?;

    server.stop().await?;
    let body = tokio::time::timeout(Duration::from_secs(5), body_task)
        .await
        .expect("shutdown ends the open stream")
        .expect("the body task joins");
    if let Ok(text) = body {
        assert!(
            !sse_events(&text)?.is_empty(),
            "a cleanly ended stream still carries the events already sent"
        );
    }
    wait_for_cancellation(&backend).await?;

    let after = client.post(&url).send().await;
    assert!(
        after.is_err(),
        "shutdown must stop accepting new connections"
    );
    Ok(())
}
