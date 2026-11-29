//! Request helpers shared by the negotiation and body-bound partition tests.

use serde_json::{Value, json};

use super::{TestServer, requests::MODERN_VERSION, wire::required};

/// The media types every compliant request accepts.
const BOTH_MEDIA_TYPES: &str = "application/json, text/event-stream";

/// A body larger than the 1 MiB limit.
pub fn oversized_body() -> Vec<u8> { vec![b'a'; 1_200_000] }

/// One raw POST the partition tests send.
pub struct Post<'a> {
    /// Protocol version sent in the header.
    version: &'a str,
    /// The `Mcp-Method` header, when supplied.
    method: Option<&'a str>,
    /// The `Mcp-Name` header, when supplied.
    name: Option<&'a str>,
    /// The `Accept` header, when supplied.
    accept: Option<&'a str>,
    /// The `Content-Type` header.
    content_type: &'a str,
    /// The request body.
    body: Vec<u8>,
}

impl<'a> Post<'a> {
    /// Builds a JSON POST with the usual headers.
    pub fn json(version: &'a str, body: &Value) -> Self {
        Self::bytes(
            version,
            required(serde_json::to_vec(body), "the request body serializes"),
        )
    }

    /// Builds a raw POST with the usual headers.
    pub const fn bytes(version: &'a str, body: Vec<u8>) -> Self {
        Self {
            version,
            method: None,
            name: None,
            accept: Some(BOTH_MEDIA_TYPES),
            content_type: "application/json",
            body,
        }
    }

    /// Sets the `Mcp-Method` header.
    pub const fn method(mut self, method: &'a str) -> Self {
        self.method = Some(method);
        self
    }

    /// Sets the `Mcp-Name` header.
    pub const fn name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Sets the `Accept` header.
    pub const fn accept(mut self, accept: &'a str) -> Self {
        self.accept = Some(accept);
        self
    }

    /// Omits the `Accept` header.
    pub const fn without_accept(mut self) -> Self {
        self.accept = None;
        self
    }

    /// Replaces the `Content-Type` header.
    pub const fn content_type(mut self, content_type: &'a str) -> Self {
        self.content_type = content_type;
        self
    }
}

/// Sends one POST to the endpoint and returns the response.
pub async fn send_post(server: &TestServer, post: Post<'_>) -> reqwest::Response {
    let mut request = server
        .client()
        .post(server.url())
        .header("Content-Type", post.content_type)
        .header("MCP-Protocol-Version", post.version);
    if let Some(accept) = post.accept {
        request = request.header("Accept", accept);
    }
    if let Some(method) = post.method {
        request = request.header("Mcp-Method", method);
    }
    if let Some(name) = post.name {
        request = request.header("Mcp-Name", name);
    }
    required(request.body(post.body).send().await, "the request is sent")
}

/// Builds a modern `tools/call` body.
pub fn modern_call_body(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": "echo",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
                "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    })
}
