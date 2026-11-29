//! Raw HTTP and SSE helpers for the endpoint tests.

use std::net::SocketAddr;

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::wire::{read_with_timeout, required, required_option};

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

/// Sends a POST head with a declared body length and withholds the body.
///
/// The response is read within a bounded timeout, so a server that waits for
/// the body fails the test instead of hanging it. This proves admission runs
/// before the body arrives rather than after a full upload.
pub async fn post_pending_body(address: SocketAddr, content_length: usize) -> String {
    let mut stream = required(TcpStream::connect(address).await, "the raw client connects");
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAccept: \
         application/json, text/event-stream\r\nContent-Length: {content_length}\r\nConnection: \
         close\r\n\r\n"
    );
    required(
        stream.write_all(request.as_bytes()).await,
        "the request head is written",
    );
    required(stream.write_all(b"{").await, "a partial body is written");
    read_with_timeout(&mut stream, "the denial arrives before the body").await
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
