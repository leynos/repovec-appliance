//! Behavioural scenarios for the Streamable HTTP endpoint.
//!
//! Each scenario starts the real endpoint on an ephemeral loopback port and
//! drives it with `reqwest`. The production scenario starts the shipped closed
//! composition instead.

// The `#[fixture]` macro re-emits the fixture body as an inner block, so the
// `let`-and-return shape it generates is reported in macro-expanded code that
// an item-scoped expectation cannot cover.
#![expect(
    clippy::let_and_return,
    reason = "the fixture macro requires a multi-statement body to avoid a macro-generated \
              unused-braces report"
)]

mod common;

use common::{
    TestServer,
    content_type,
    has_session_header,
    raw::sse_events,
    requests::{
        LEGACY_VERSIONS,
        ModernCall,
        discover,
        legacy_call,
        legacy_initialize,
        modern_call,
    },
    wire::{at, report_ready, required, required_option, wait_for_shutdown},
};
use repovec_mcpd::{
    composition::serve_closed,
    testing::{AcceptingAdmission, FakeBackend},
    transport::{ServeError, ServeSettings},
};
use reqwest::StatusCode;
use rstest::fixture;
use rstest_bdd_macros::{given, scenarios, then, when};
use serde_json::{Value, json};
use tokio::{sync::oneshot, task::JoinHandle};

/// One observed HTTP response.
struct Observed {
    /// The HTTP status.
    status: StatusCode,
    /// The essential media type.
    media_type: String,
    /// Whether the response carried a session header.
    has_session: bool,
    /// The JSON body, when the response is JSON.
    json: Option<Value>,
    /// The raw body, used for SSE.
    text: String,
}

/// The closed production endpoint started for one scenario.
struct ClosedServer {
    /// The bound address.
    address: std::net::SocketAddr,
    /// Signals shutdown while the handle is alive.
    shutdown: Option<oneshot::Sender<()>>,
    /// The serving task.
    task: Option<JoinHandle<Result<(), ServeError>>>,
}

impl ClosedServer {
    /// Starts the shipped composition on an ephemeral port.
    async fn start() -> Self {
        let (ready_sender, ready_receiver) = oneshot::channel();
        let (shutdown_sender, shutdown_receiver) = oneshot::channel();
        let task = tokio::spawn(serve_closed(
            ServeSettings::ephemeral(),
            wait_for_shutdown(shutdown_receiver),
            move |address| report_ready(ready_sender, address),
        ));
        let address = required(ready_receiver.await, "the closed server is ready");
        Self {
            address,
            shutdown: Some(shutdown_sender),
            task: Some(task),
        }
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
struct McpWorld {
    /// The open test server, when the scenario uses one.
    server: Option<TestServer>,
    /// The closed production server, when the scenario uses one.
    closed: Option<ClosedServer>,
    /// Responses in request order.
    responses: Vec<Observed>,
}

impl McpWorld {
    /// Starts the test server with the given backend.
    async fn start_backend(&mut self, backend: FakeBackend) {
        self.server = Some(TestServer::start(backend, AcceptingAdmission::new("bdd-caller")).await);
    }

    /// Returns the URL a scenario should call.
    fn url(&self) -> String {
        match (&self.server, &self.closed) {
            (Some(server), None) => server.url(),
            (None, Some(closed)) => closed.url(),
            _ => panic!("the scenario must start exactly one server"),
        }
    }

    /// Returns the test's HTTP client.
    fn client(&self) -> &reqwest::Client {
        match (&self.server, &self.closed) {
            (Some(server), None) => server.client(),
            (None, Some(_)) => &CLOSED_CLIENT,
            _ => panic!("the scenario must start exactly one server"),
        }
    }

    /// Sends a request and records its response.
    async fn observe(&mut self, response: reqwest::Response) {
        let status = response.status();
        let media_type = content_type(&response).to_owned();
        let has_session = has_session_header(&response);
        let text = required(response.text().await, "the response body is read");
        let json = if media_type == "application/json" {
            Some(required(
                serde_json::from_str(&text),
                "the JSON body parses",
            ))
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
    }

    /// Returns the last observed response.
    fn last(&self) -> &Observed {
        required_option(self.responses.last(), "a response was observed")
    }
}

/// A client for the closed server, which has no `TestServer` handle.
static CLOSED_CLIENT: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(reqwest::Client::new);

/// Provides a fresh world to each scenario.
#[fixture]
fn world() -> McpWorld {
    let world = McpWorld::default();
    world
}

#[given("the MCP test server has an accepting fake backend")]
async fn accepting_backend(world: &mut McpWorld) { world.start_backend(FakeBackend::new()).await; }

#[given("the MCP test server has a fake backend that reports progress")]
async fn progress_backend(world: &mut McpWorld) {
    world
        .start_backend(FakeBackend::new().with_progress())
        .await;
}

#[given("the MCP daemon has no backend or accepted security policies")]
async fn closed_daemon(world: &mut McpWorld) { world.closed = Some(ClosedServer::start().await); }

#[when("a modern client posts a tool call")]
async fn modern_tool_call(world: &mut McpWorld) {
    let url = world.url();
    let response = required(
        modern_call(world.client(), &url, ModernCall::new(1, "echo"))
            .send()
            .await,
        "the request is sent",
    );
    world.observe(response).await;
}

#[when("a modern client posts a tool call with a progress token")]
async fn modern_progress_call(world: &mut McpWorld) {
    let url = world.url();
    let response = required(
        modern_call(
            world.client(),
            &url,
            ModernCall::new(1, "echo").with_progress(),
        )
        .send()
        .await,
        "the request is sent",
    );
    world.observe(response).await;
}

#[when("a modern client posts server/discover")]
async fn modern_discover(world: &mut McpWorld) {
    let url = world.url();
    let response = required(
        discover(world.client(), &url, 2).send().await,
        "the request is sent",
    );
    world.observe(response).await;
}

#[when("a legacy client initializes and then posts a tool call")]
async fn legacy_initialize_and_call(world: &mut McpWorld) {
    let url = world.url();
    let version = required_option(LEGACY_VERSIONS.first(), "a legacy version exists");
    let initialize = required(
        legacy_initialize(world.client(), &url, version, 3)
            .send()
            .await,
        "initialize is sent",
    );
    world.observe(initialize).await;
    let call = required(
        legacy_call(world.client(), &url, version, 4).send().await,
        "the tool call is sent",
    );
    world.observe(call).await;
}

#[when("a client sends GET to the MCP endpoint")]
async fn get_endpoint(world: &mut McpWorld) {
    let url = world.url();
    let response = required(
        world
            .client()
            .get(url)
            .header("Accept", "text/event-stream")
            .send()
            .await,
        "the GET request is sent",
    );
    world.observe(response).await;
}

#[when("a client posts a tool call")]
async fn closed_tool_call(world: &mut McpWorld) {
    let url = world.url();
    let response = required(
        modern_call(world.client(), &url, ModernCall::new(5, "echo"))
            .send()
            .await,
        "the request is sent",
    );
    world.observe(response).await;
}

#[then("the response is one JSON result with status 200")]
fn json_result(world: &McpWorld) {
    let response = world.last();
    assert_eq!(response.status, StatusCode::OK, "the tool call succeeds");
    assert_eq!(
        response.media_type, "application/json",
        "a result without notifications uses JSON mode"
    );
    let json = required_option(response.json.as_ref(), "the body is JSON");
    assert_eq!(
        at(json, "/result/content/0/text"),
        "caller=bdd-caller;tool=echo",
        "the result belongs to the admitted caller"
    );
}

#[then("the response is an event stream ending with the result")]
fn sse_result(world: &McpWorld) {
    let response = world.last();
    assert_eq!(
        response.media_type, "text/event-stream",
        "a progress notification switches to SSE"
    );
    let events = sse_events(&response.text);
    assert_eq!(
        events.len(),
        2,
        "the stream carries one notification and one final result"
    );
    let notification = required_option(events.first(), "the stream has a first event");
    assert_eq!(
        at(notification, "/method"),
        json!("notifications/progress"),
        "the first event is a progress notification"
    );
    let final_event = required_option(events.last(), "the stream has a final event");
    assert_eq!(
        at(final_event, "/id"),
        json!(1),
        "the final event answers the request"
    );
    assert!(
        final_event.pointer("/error").is_none(),
        "the final event is a result, not an error"
    );
    assert_eq!(
        at(final_event, "/result/content/0/text"),
        json!("caller=bdd-caller;tool=echo"),
        "the final event carries the admitted caller's result"
    );
}

#[then("the response lists the supported versions and the tools capability")]
fn discover_result(world: &McpWorld) {
    let response = world.last();
    let json = required_option(response.json.as_ref(), "the body is JSON");
    assert_eq!(
        at(json, "/result/capabilities"),
        json!({ "tools": {} }),
        "discover advertises tools only"
    );
    let versions_json = at(json, "/result/supportedVersions");
    let versions = required_option(versions_json.as_array(), "the versions are an array");
    assert!(
        versions.contains(&json!("2026-07-28")),
        "the modern revision is advertised"
    );
    assert!(
        versions.contains(&json!("2025-03-26")),
        "the oldest legacy revision is advertised"
    );
}

#[then("both responses succeed and neither carries a session header")]
fn legacy_without_session(world: &McpWorld) {
    assert_eq!(
        world.responses.len(),
        2,
        "the scenario observes initialize and the tool call"
    );
    let initialize = required_option(world.responses.first(), "initialize was observed");
    let call = required_option(world.responses.get(1), "the tool call was observed");
    for response in [initialize, call] {
        assert_eq!(
            response.status,
            StatusCode::OK,
            "both legacy requests succeed"
        );
        assert!(
            !response.has_session,
            "neither legacy response carries a session header"
        );
        let json = required_option(response.json.as_ref(), "the body is JSON");
        assert!(
            json.pointer("/error").is_none(),
            "neither legacy response is a JSON-RPC error"
        );
    }
    let initialize_json = required_option(initialize.json.as_ref(), "initialize returns JSON");
    assert_eq!(
        at(initialize_json, "/result/protocolVersion"),
        json!("2025-11-25"),
        "initialize negotiates the requested legacy revision"
    );
    let call_json = required_option(call.json.as_ref(), "the tool call returns JSON");
    assert_eq!(
        at(call_json, "/result/content/0/text"),
        json!("caller=bdd-caller;tool=echo"),
        "the tool call reaches the admitted backend"
    );
}

#[then("the response status is 405")]
fn status_405(world: &McpWorld) {
    assert_eq!(
        world.last().status,
        StatusCode::METHOD_NOT_ALLOWED,
        "the removed standalone stream is refused"
    );
}

#[then("the response status is 503 and no backend is called")]
fn status_503(world: &McpWorld) {
    let response = world.last();
    assert_eq!(
        response.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "the shipped composition refuses the request"
    );
    assert_eq!(
        response.text, "unavailable",
        "the denial names the closed policy"
    );
    assert!(
        world.server.is_none(),
        "the shipped scenario has no backend at all"
    );
}

scenarios!(
    "tests/features/streamable_http.feature",
    runtime = "tokio-current-thread",
    fixtures = [world: McpWorld]
);
