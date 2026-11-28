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

use std::{fmt::Display, net::SocketAddr, time::Duration};

use repovec_mcpd::{
    application::Admission,
    testing::FakeBackend,
    transport::{Endpoint, ServeError, ServeSettings, serve},
};
use reqwest::{Client, RequestBuilder};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    task::JoinHandle,
};

/// The modern MCP revision the tests exercise.
pub const MODERN_VERSION: &str = "2026-07-28";

/// The legacy Streamable HTTP revisions the tests exercise, newest first.
pub const LEGACY_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Unwraps a harness operation or panics with its context.
///
/// The harness is test-only code, so a failed setup step is a test failure. A
/// named helper keeps the diagnosis at the call site instead of an `expect`
/// that a strict lint configuration rejects outside `#[test]` functions.
pub fn required<T, E: Display>(result: Result<T, E>, context: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{context}: {error}"),
    }
}

/// Unwraps a harness option or panics with its context.
#[expect(
    clippy::option_if_let_else,
    reason = "the panicking fallback is clearer as a match than as a closure"
)]
pub fn required_option<T>(candidate: Option<T>, context: &str) -> T {
    match candidate {
        Some(found) => found,
        None => panic!("{context}"),
    }
}

/// Returns the value at a JSON pointer, panicking when it is absent.
#[expect(
    clippy::option_if_let_else,
    reason = "the panicking fallback is clearer as a match than as a closure"
)]
pub fn at(value: &Value, path: &str) -> Value {
    match value.pointer(path).cloned() {
        Some(found) => found,
        None => panic!("missing JSON value at {path}"),
    }
}

/// Waits for the shutdown signal or records that the test dropped it.
pub async fn wait_for_shutdown(receiver: oneshot::Receiver<()>) {
    if receiver.await.is_err() {
        // The test dropped its handle without asking for shutdown.
    }
}

/// Reports the bound address or records that the test stopped waiting.
pub fn report_ready(sender: oneshot::Sender<SocketAddr>, address: SocketAddr) {
    if sender.send(address).is_err() {
        // The test stopped waiting for readiness.
    }
}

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
    pub async fn stop(mut self) {
        self.request_shutdown();
        if let Some(task) = self.task.take()
            && tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .is_err()
        {
            // The server did not stop within the test's budget.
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

/// Builds the `_meta` object a modern request carries.
pub fn modern_meta(progress: bool) -> Value {
    let mut meta = Map::new();
    meta.insert(
        "io.modelcontextprotocol/protocolVersion".to_owned(),
        json!(MODERN_VERSION),
    );
    meta.insert(
        "io.modelcontextprotocol/clientInfo".to_owned(),
        json!({ "name": "repovec-test", "version": "0.1.0" }),
    );
    meta.insert(
        "io.modelcontextprotocol/clientCapabilities".to_owned(),
        json!({}),
    );
    if progress {
        meta.insert("progressToken".to_owned(), json!("progress-1"));
    }
    Value::Object(meta)
}

/// A modern `tools/call` request description.
#[derive(Clone, Copy, Debug)]
pub struct ModernCall<'a> {
    /// The JSON-RPC request id.
    pub id: u64,
    /// The tool to call.
    pub tool: &'a str,
    /// Whether the request asks for progress.
    pub progress: bool,
}

impl<'a> ModernCall<'a> {
    /// Creates a call with no progress token.
    #[must_use]
    pub const fn new(id: u64, tool: &'a str) -> Self {
        Self {
            id,
            tool,
            progress: false,
        }
    }

    /// Requests progress notifications.
    #[must_use]
    pub const fn with_progress(mut self) -> Self {
        self.progress = true;
        self
    }
}

/// Builds a modern `tools/call` body.
pub fn modern_call_body(call: ModernCall<'_>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": call.id,
        "method": "tools/call",
        "params": {
            "name": call.tool,
            "arguments": {},
            "_meta": modern_meta(call.progress)
        }
    })
}

/// Builds a modern `tools/call` request.
pub fn modern_call(client: &Client, url: &str, call: ModernCall<'_>) -> RequestBuilder {
    client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MODERN_VERSION)
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", call.tool)
        .json(&modern_call_body(call))
}

/// Builds a modern `server/discover` request.
pub fn discover(client: &Client, url: &str, id: u64) -> RequestBuilder {
    client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MODERN_VERSION)
        .header("Mcp-Method", "server/discover")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "server/discover",
            "params": { "_meta": modern_meta(false) }
        }))
}

/// Builds a legacy `initialize` request.
pub fn legacy_initialize(client: &Client, url: &str, version: &str, id: u64) -> RequestBuilder {
    client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", version)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": { "name": "repovec-test", "version": "0.1.0" }
            }
        }))
}

/// Builds a legacy `tools/call` request.
pub fn legacy_call(client: &Client, url: &str, version: &str, id: u64) -> RequestBuilder {
    client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", version)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": "echo", "arguments": {} }
        }))
}

/// Parses the data payloads of an SSE body into JSON values.
pub fn sse_events(body: &str) -> Vec<Value> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| required(serde_json::from_str(data), "an SSE payload is JSON"))
        .collect()
}

/// Posts a chunked request over a raw TCP connection.
///
/// `reqwest` cannot send a chunked body without an extra stream dependency, so
/// this helper writes HTTP/1.1 framing directly. It returns the raw response.
pub async fn post_chunked(address: SocketAddr, body: &[u8]) -> String {
    let mut stream = required(TcpStream::connect(address).await, "the raw client connects");
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAccept: \
         application/json, text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: \
         close\r\n\r\n"
    );
    required(
        stream.write_all(request.as_bytes()).await,
        "the request head is written",
    );
    for chunk in body.chunks(64 * 1024) {
        let head = format!("{:X}\r\n", chunk.len());
        required(
            stream.write_all(head.as_bytes()).await,
            "the chunk head is written",
        );
        required(stream.write_all(chunk).await, "the chunk body is written");
        required(
            stream.write_all(b"\r\n").await,
            "the chunk trailer is written",
        );
    }
    required(
        stream.write_all(b"0\r\n\r\n").await,
        "the final chunk is written",
    );
    let mut response = String::new();
    required(
        stream.read_to_string(&mut response).await,
        "the response is read",
    );
    response
}

/// Returns the status code from a raw HTTP response.
pub fn raw_status(response: &str) -> u16 {
    required_option(
        response
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok()),
        "the raw response starts with a status line",
    )
}
