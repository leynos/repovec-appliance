//! Scenario state and the closed production endpoint.
//!
//! The world owns the started server, the observed responses, and the closed
//! composition used by the production scenario. It is a child module of
//! `streamable_http_bdd` so the scenario file stays within the repository's
//! file-size limit.

use std::sync::{Arc, atomic::AtomicUsize};

use repovec_mcpd::{
    application::ClosedAdmission,
    composition::ClosedBackend,
    testing::{AcceptingAdmission, FakeBackend},
    transport::{Endpoint, ServeError, ServeSettings, serve},
};
use repovec_mcpd_test_support::{
    HarnessError,
    HarnessResult,
    TestServer,
    content_type,
    has_session_header,
    report_ready,
    wait_for_shutdown,
};
use reqwest::StatusCode;
use serde_json::Value;
use tokio::{sync::oneshot, task::JoinHandle};

/// One observed HTTP response.
pub(crate) struct Observed {
    /// The HTTP status.
    pub(crate) status: StatusCode,
    /// The essential media type.
    pub(crate) media_type: String,
    /// Whether the response carried a session header.
    pub(crate) has_session: bool,
    /// The JSON body, when the response is JSON.
    pub(crate) json: Option<Value>,
    /// The raw body, used for SSE.
    pub(crate) text: String,
}

/// The closed production endpoint started for one scenario.
pub(crate) struct ClosedServer {
    /// The bound address.
    address: std::net::SocketAddr,
    /// Signals shutdown while the handle is alive.
    shutdown: Option<oneshot::Sender<()>>,
    /// The serving task.
    task: Option<JoinHandle<Result<(), ServeError>>>,
    /// Counts attempted calls on the closed backend.
    pub(crate) calls: Arc<AtomicUsize>,
}

impl ClosedServer {
    /// Starts the shipped composition on an ephemeral port.
    pub(crate) async fn start() -> HarnessResult<Self> {
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (shutdown_sender, shutdown_receiver) = oneshot::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(serve(
            Endpoint::new(ClosedBackend::observed(calls.clone()), ClosedAdmission),
            ServeSettings::ephemeral(),
            wait_for_shutdown(shutdown_receiver),
            move |address| report_ready(ready_sender, address),
        ));
        let address = ready_receiver.await.map_err(|_| HarnessError::NotReady)?;
        Ok(Self {
            address,
            shutdown: Some(shutdown_sender),
            task: Some(task),
            calls,
        })
    }

    /// Returns the `/mcp` URL.
    fn url(&self) -> String { format!("http://{}/mcp", self.address) }
}

impl Drop for ClosedServer {
    fn drop(&mut self) {
        if let Some(sender) = self.shutdown.take()
            && sender.send(()).is_err()
        {
            // The serving task already ended.
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// The state one scenario observes.
#[derive(Default)]
pub(crate) struct McpWorld {
    /// The open test server, when the scenario uses one.
    pub(crate) server: Option<TestServer>,
    /// The closed production server, when the scenario uses one.
    pub(crate) closed: Option<ClosedServer>,
    /// Responses in request order.
    pub(crate) responses: Vec<Observed>,
}

impl McpWorld {
    /// Starts the test server with the given backend.
    pub(crate) async fn start_backend(&mut self, backend: FakeBackend) -> HarnessResult<()> {
        self.server =
            Some(TestServer::start(backend, AcceptingAdmission::new("bdd-caller")).await?);
        Ok(())
    }

    /// Returns the URL a scenario should call.
    pub(crate) fn url(&self) -> HarnessResult<String> {
        match (&self.server, &self.closed) {
            (Some(server), None) => Ok(server.url()),
            (None, Some(closed)) => Ok(closed.url()),
            _ => Err(HarnessError::MissingValue(
                "exactly one started server".to_owned(),
            )),
        }
    }

    /// Returns the test's HTTP client.
    pub(crate) fn client(&self) -> HarnessResult<&reqwest::Client> {
        match (&self.server, &self.closed) {
            (Some(server), None) => Ok(server.client()),
            (None, Some(_)) => Ok(&CLOSED_CLIENT),
            _ => Err(HarnessError::MissingValue(
                "exactly one started server".to_owned(),
            )),
        }
    }

    /// Sends a prepared request and records its response.
    pub(crate) async fn send(&mut self, request: reqwest::RequestBuilder) -> HarnessResult<()> {
        let response = request.send().await?;
        self.observe(response).await
    }

    /// Records a response.
    pub(crate) async fn observe(&mut self, response: reqwest::Response) -> HarnessResult<()> {
        let status = response.status();
        let media_type = content_type(&response).to_owned();
        let has_session = has_session_header(&response);
        let text = response.text().await?;
        let json = if media_type == "application/json" {
            Some(serde_json::from_str(&text)?)
        } else {
            None
        };
        self.responses.push(Observed {
            status,
            media_type,
            has_session,
            json,
            text,
        });
        Ok(())
    }

    /// Returns the last observed response.
    pub(crate) fn last(&self) -> HarnessResult<&Observed> {
        self.responses
            .last()
            .ok_or_else(|| HarnessError::MissingValue("an observed response".to_owned()))
    }
}

/// A client for the closed server, which has no `TestServer` handle.
static CLOSED_CLIENT: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(reqwest::Client::new);
