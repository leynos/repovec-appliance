//! The loopback server fixture and its error type.

use std::{net::SocketAddr, time::Duration};

use repovec_mcpd::{
    application::Admission,
    testing::FakeBackend,
    transport::{Endpoint, ServeError, ServeSettings, serve},
};
use reqwest::Client;
use thiserror::Error;
use tokio::{sync::oneshot, task::JoinHandle};

use crate::wire::{report_ready, wait_for_shutdown};

/// A failure while starting, stopping, or observing the test server.
#[derive(Debug, Error)]
pub enum HarnessError {
    /// The server did not report a bound address within the readiness budget.
    #[error("the test server did not become ready")]
    NotReady,
    /// The server did not stop within the shutdown budget.
    #[error("the test server did not stop before the deadline")]
    StopTimeout,
    /// The serving task failed or panicked.
    #[error("the test server failed: {0}")]
    Serve(String),
    /// An HTTP request failed before a response was available.
    #[error("the HTTP request failed: {0}")]
    Request(#[from] reqwest::Error),
    /// A response body was not valid JSON.
    #[error("the response body is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The raw TCP client failed.
    #[error("the raw client failed: {0}")]
    Io(#[from] std::io::Error),
    /// An operation did not complete within its budget.
    #[error("the operation timed out: {0}")]
    Timeout(String),
    /// A JSON pointer found no value.
    #[error("the JSON value at {0} is missing")]
    MissingValue(String),
    /// A tracing capture helper failed.
    #[error("the tracing capture failed: {0}")]
    Capture(String),
}

/// The result type every fallible harness operation returns.
pub type HarnessResult<T> = Result<T, HarnessError>;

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
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotReady`] when the server does not report its
    /// bound address within five seconds.
    pub async fn start<A: Admission + 'static>(
        backend: FakeBackend,
        admission: A,
    ) -> HarnessResult<Self> {
        Self::start_with(backend, admission, ServeSettings::ephemeral()).await
    }

    /// Starts a server with explicit settings.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotReady`] when the server does not report its
    /// bound address within five seconds.
    pub async fn start_with<A: Admission + 'static>(
        backend: FakeBackend,
        admission: A,
        settings: ServeSettings,
    ) -> HarnessResult<Self> {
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
        let address = tokio::time::timeout(Duration::from_secs(5), ready_receiver)
            .await
            .map_err(|_| HarnessError::NotReady)?
            .map_err(|_| HarnessError::NotReady)?;
        Ok(Self {
            address,
            shutdown: Some(shutdown_sender),
            task: Some(task),
            client: Client::new(),
            backend,
        })
    }

    /// Returns the bound address.
    #[must_use]
    pub const fn address(&self) -> SocketAddr { self.address }

    /// Returns the `/mcp` URL.
    #[must_use]
    pub fn url(&self) -> String { format!("http://{}/mcp", self.address) }

    /// Returns the test's HTTP client.
    #[must_use]
    pub const fn client(&self) -> &Client { &self.client }

    /// Returns the backend the server uses.
    #[must_use]
    pub const fn backend(&self) -> &FakeBackend { &self.backend }

    /// Stops the server and waits for its serving task.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Serve`] when the serving task failed or
    /// panicked, and [`HarnessError::StopTimeout`] when it did not stop within
    /// five seconds. A timed-out task is aborted before the error returns.
    pub async fn stop(mut self) -> HarnessResult<()> {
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
#[must_use]
pub fn content_type(response: &reqwest::Response) -> &str {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map_or("", |value| value.split(';').next().unwrap_or(value))
}

/// Returns whether a response carries an MCP session header.
#[must_use]
pub fn has_session_header(response: &reqwest::Response) -> bool {
    response.headers().contains_key("mcp-session-id")
}

/// Waits until the fake backend has observed cancellation.
///
/// # Errors
///
/// Returns [`HarnessError::Timeout`] when no cancellation is recorded within
/// five seconds.
pub async fn wait_for_cancellation(backend: &FakeBackend) -> HarnessResult<()> {
    for _ in 0..500 {
        if backend.cancelled_calls() >= 1 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err(HarnessError::Timeout("backend cancellation".to_owned()))
}
