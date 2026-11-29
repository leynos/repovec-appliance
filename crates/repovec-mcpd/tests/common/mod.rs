//! Loopback harness for the MCP endpoint contract tests.
//!
//! Each test starts the real `serve` function on an ephemeral port with an
//! injected admission policy and backend. Requests go through `reqwest`, which
//! is not RMCP's client, so a defect shared by an RMCP client and server cannot
//! cancel itself out.
//!
//! This module is compiled into each integration-test binary, and each binary
//! uses only part of the harness. The module-level expectation records that the
//! unused remainder is intentional rather than dead code.

#![expect(
    dead_code,
    reason = "shared test harness; each integration-test binary uses a subset"
)]

pub mod partition_support;
pub mod raw;
pub mod requests;
pub mod wire;

use std::{net::SocketAddr, time::Duration};

use repovec_mcpd::{
    application::Admission,
    testing::FakeBackend,
    transport::{Endpoint, ServeError, ServeSettings, serve},
};
use reqwest::Client;
use tokio::{sync::oneshot, task::JoinHandle};
use wire::{report_ready, required, wait_for_shutdown};

/// A running MCP endpoint.
pub struct TestServer {
    /// The bound address.
    address: SocketAddr,
    /// Triggers graceful shutdown while the handle is alive.
    shutdown: Option<oneshot::Sender<()>>,
    /// The serving task.
    task: Option<JoinHandle<Result<(), ServeError>>>,
    /// The HTTP client the test uses.
    client: Client,
    /// The backend the server was given.
    backend: FakeBackend,
}

impl TestServer {
    /// Starts a server with default ephemeral settings.
    pub async fn start<A: Admission + 'static>(backend: FakeBackend, admission: A) -> Self {
        Self::start_with(backend, admission, ServeSettings::ephemeral()).await
    }

    /// Starts a server with explicit settings.
    pub async fn start_with<A: Admission + 'static>(
        backend: FakeBackend,
        admission: A,
        settings: ServeSettings,
    ) -> Self {
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (shutdown_sender, shutdown_receiver) = oneshot::channel();
        let serving_backend = backend.clone();
        let task = tokio::spawn(async move {
            serve(
                Endpoint::new(serving_backend, admission),
                settings,
                wait_for_shutdown(shutdown_receiver),
                move |address| report_ready(ready_sender, address),
            )
            .await
        });
        let address = required(
            required(
                tokio::time::timeout(Duration::from_secs(5), ready_receiver).await,
                "the test server becomes ready",
            ),
            "the test server reports its address",
        );
        Self {
            address,
            shutdown: Some(shutdown_sender),
            task: Some(task),
            client: Client::new(),
            backend,
        }
    }

    /// Returns the bound address.
    pub const fn address(&self) -> SocketAddr { self.address }

    /// Returns the `/mcp` URL.
    pub fn url(&self) -> String { format!("http://{}/mcp", self.address) }

    /// Returns the test's HTTP client.
    pub const fn client(&self) -> &Client { &self.client }

    /// Returns the backend the server uses.
    pub const fn backend(&self) -> &FakeBackend { &self.backend }

    /// Stops the server and waits for its serving task.
    ///
    /// # Panics
    ///
    /// Panics when the serving task fails or does not stop within five
    /// seconds. A test that reaches this method expects a clean shutdown.
    pub async fn stop(mut self) {
        self.request_shutdown();
        let Some(task) = self.task.take() else {
            return;
        };
        match tokio::time::timeout(Duration::from_secs(5), task).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => panic!("the test server failed: {error}"),
            Ok(Err(join_error)) => panic!("the test server task failed: {join_error}"),
            Err(elapsed) => {
                panic!("the test server did not stop within five seconds: {elapsed}")
            }
        }
    }

    /// Signals graceful shutdown once.
    fn request_shutdown(&mut self) {
        if let Some(sender) = self.shutdown.take()
            && sender.send(()).is_err()
        {
            // The serving task already ended.
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) { self.request_shutdown(); }
}

/// Returns the essential media type of a response.
pub fn content_type(response: &reqwest::Response) -> &str {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map_or("", |value| value.split(';').next().unwrap_or(value))
}

/// Returns whether a response carries an MCP session header.
pub fn has_session_header(response: &reqwest::Response) -> bool {
    response.headers().contains_key("mcp-session-id")
}
