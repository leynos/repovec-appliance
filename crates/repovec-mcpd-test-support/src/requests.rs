//! Request builders shared by the endpoint tests.
//!
//! Every builder is infallible; the caller sends the request and handles the
//! transport error.

use reqwest::{Client, RequestBuilder};
use serde_json::{Map, Value, json};

/// The modern MCP revision the tests exercise.
pub const MODERN_VERSION: &str = "2026-07-28";

/// The legacy Streamable HTTP revisions the tests exercise, newest first.
pub const LEGACY_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Starts a JSON POST with the headers every MCP request shares.
fn json_post(client: &Client, url: &str, version: &str) -> RequestBuilder {
    client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", version)
}

/// Builds the `_meta` object a modern request carries.
#[must_use]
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

/// A legacy `tools/call` request description.
#[derive(Clone, Copy, Debug)]
pub struct LegacyCall<'a> {
    /// The legacy protocol version.
    pub version: &'a str,
    /// The JSON-RPC request id.
    pub id: u64,
    /// Whether the request asks for progress.
    pub progress: bool,
}

impl<'a> LegacyCall<'a> {
    /// Creates a legacy call with no progress token.
    #[must_use]
    pub const fn new(version: &'a str, id: u64) -> Self {
        Self {
            version,
            id,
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
#[must_use]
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
    json_post(client, url, MODERN_VERSION)
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", call.tool)
        .json(&modern_call_body(call))
}

/// Builds a modern `server/discover` request.
pub fn discover(client: &Client, url: &str, id: u64) -> RequestBuilder {
    json_post(client, url, MODERN_VERSION)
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
    json_post(client, url, version).json(&json!({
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
pub fn legacy_call(client: &Client, url: &str, call: LegacyCall<'_>) -> RequestBuilder {
    let params = if call.progress {
        json!({
            "name": "echo",
            "arguments": {},
            "_meta": { "progressToken": "legacy-progress" }
        })
    } else {
        json!({ "name": "echo", "arguments": {} })
    };
    json_post(client, url, call.version).json(&json!({
        "jsonrpc": "2.0",
        "id": call.id,
        "method": "tools/call",
        "params": params
    }))
}
