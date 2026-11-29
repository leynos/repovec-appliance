//! Production-gate tests for the shipped, closed composition.
//!
//! The tests start `serve_closed`, the entry point the production runtime
//! calls, and require it to answer 503 to every `/mcp` method before it reads
//! a body. Sending an oversized body distinguishes a pre-body gate from an
//! implementation that admits first and lets RMCP return 413. The separate
//! observed-backend counter assertion, proving admission never reaches the
//! backend, lives in the closed `rstest-bdd` scenario.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use std::{net::SocketAddr, time::Duration};

use pretty_assertions::assert_eq;
use repovec_mcpd::{
    composition::{run_daemon, serve_closed},
    testing::{AcceptingAdmission, FakeBackend},
    transport::{Endpoint, ServeError, ServeSettings, serve},
};
use repovec_mcpd_test_support::{
    HarnessError,
    HarnessResult,
    content_type,
    has_session_header,
    partition_support::oversized_body,
    raw::{post_pending_body, raw_status},
    report_ready,
    requests::{ModernCall, modern_call},
    wait_for_shutdown,
};
use reqwest::StatusCode;
use tokio::{sync::oneshot, task::JoinHandle};

/// The closed production endpoint for one test.
struct ClosedServer {
    /// The bound address.
    address: SocketAddr,
    /// Triggers shutdown while the handle is alive.
    shutdown: Option<oneshot::Sender<()>>,
    /// The serving task.
    task: Option<JoinHandle<Result<(), ServeError>>>,
}

impl ClosedServer {
    /// Starts the shipped composition on an ephemeral port.
    async fn start() -> HarnessResult<Self> {
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (shutdown_sender, shutdown_receiver) = oneshot::channel();
        let task = tokio::spawn(serve_closed(
            ServeSettings::ephemeral(),
            wait_for_shutdown(shutdown_receiver),
            move |address| report_ready(ready_sender, address),
        ));
        let address = ready_receiver.await.map_err(|_| HarnessError::NotReady)?;
        Ok(Self {
            address,
            shutdown: Some(shutdown_sender),
            task: Some(task),
        })
    }

    /// Returns the `/mcp` URL.
    fn url(&self) -> String { format!("http://{}/mcp", self.address) }

    /// Stops the server and waits for its task.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Serve`] when the serving task failed or
    /// panicked, and [`HarnessError::StopTimeout`] when it did not stop within
    /// five seconds.
    async fn stop(mut self) -> HarnessResult<()> {
        self.request_shutdown();
        let Some(mut task) = self.task.take() else {
            return Ok(());
        };
        match tokio::time::timeout(Duration::from_secs(5), &mut task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(HarnessError::Serve(error.to_string())),
            Ok(Err(join_error)) => Err(HarnessError::Serve(join_error.to_string())),
            Err(_) => {
                task.abort();
                Err(HarnessError::StopTimeout)
            }
        }
    }

    /// Signals shutdown once.
    fn request_shutdown(&mut self) {
        if let Some(sender) = self.shutdown.take()
            && sender.send(()).is_err()
        {
            // The serving task already ended.
        }
    }
}

impl Drop for ClosedServer {
    fn drop(&mut self) { self.request_shutdown(); }
}

#[tokio::test]
async fn the_shipped_composition_refuses_an_oversized_body_before_reading_it() -> HarnessResult<()>
{
    let server = ClosedServer::start().await?;
    let response = reqwest::Client::new()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(oversized_body())
        .send()
        .await?;

    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the production gate runs before the body bound"
    );
    server.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_shipped_composition_answers_before_the_body_arrives() -> HarnessResult<()> {
    let server = ClosedServer::start().await?;
    let response = post_pending_body(server.address, 1_200_000).await?;

    assert_eq!(
        raw_status(&response)?,
        503,
        "the denial must arrive without waiting for the declared body"
    );
    server.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_shipped_composition_refuses_every_mcp_method() -> HarnessResult<()> {
    let server = ClosedServer::start().await?;
    let client = reqwest::Client::new();
    let url = server.url();

    let get = client
        .get(&url)
        .header("Accept", "text/event-stream")
        .send()
        .await?;
    assert_eq!(
        get.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "closed admission takes precedence over RMCP's 405"
    );

    let delete = client.delete(&url).send().await?;
    assert_eq!(
        delete.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "closed admission answers DELETE as unavailable"
    );

    let call = modern_call(&client, &url, ModernCall::new(1, "echo"))
        .send()
        .await?;
    assert_eq!(
        call.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the shipped composition never serves a tool call"
    );
    assert!(
        !has_session_header(&call),
        "a closed composition must not issue a session header"
    );
    assert_eq!(
        content_type(&call),
        "text/plain",
        "the denial is not an MCP payload"
    );
    assert_eq!(
        call.text().await?,
        "unavailable",
        "the denial names the closed policy"
    );
    server.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_startup_handoff_reaches_the_closed_composition() -> HarnessResult<()> {
    let (ready_sender, ready_receiver) = oneshot::channel();
    let (shutdown_sender, shutdown_receiver) = oneshot::channel();
    let handle = std::thread::spawn(move || {
        run_daemon(
            || Ok(()),
            move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| 1)?;
                runtime
                    .block_on(serve_closed(
                        ServeSettings::ephemeral(),
                        wait_for_shutdown(shutdown_receiver),
                        move |address| report_ready(ready_sender, address),
                    ))
                    .map_err(|_| 1)
            },
        )
    });

    let address = tokio::time::timeout(Duration::from_secs(5), ready_receiver)
        .await
        .map_err(|_| HarnessError::NotReady)?
        .map_err(|_| HarnessError::NotReady)?;
    let response = modern_call(
        &reqwest::Client::new(),
        &format!("http://{address}/mcp"),
        ModernCall::new(1, "echo"),
    )
    .send()
    .await?;
    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the startup handoff serves the closed composition"
    );

    shutdown_sender
        .send(())
        .map_err(|()| HarnessError::Serve("the serving thread ended before shutdown".to_owned()))?;
    handle
        .join()
        .map_err(|_| HarnessError::Serve("the serving thread panicked".to_owned()))?
        .map_err(|code| HarnessError::Serve(format!("the daemon exited with {code}")))?;
    Ok(())
}

#[tokio::test]
async fn a_bind_failure_is_reported() -> HarnessResult<()> {
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = occupied.local_addr()?;

    let result = serve(
        Endpoint::new(FakeBackend::new(), AcceptingAdmission::new("alice")),
        ServeSettings::ephemeral().with_bind_address(address),
        async {},
        |_address| {},
    )
    .await;

    assert!(
        matches!(result, Err(ServeError::Bind(_))),
        "an occupied port is reported as a bind failure"
    );
    Ok(())
}

#[tokio::test]
async fn the_shipped_composition_has_no_second_route() -> HarnessResult<()> {
    let server = ClosedServer::start().await?;
    let response = reqwest::Client::new()
        .get(format!("http://{}/other", server.address))
        .send()
        .await?;

    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "the closed composition still has no second route"
    );

    let subpath = reqwest::Client::new()
        .get(format!("http://{}/mcp/missing", server.address))
        .send()
        .await?;
    assert_eq!(
        subpath.status(),
        StatusCode::NOT_FOUND,
        "a subpath is not the MCP route"
    );
    server.stop().await?;
    Ok(())
}
