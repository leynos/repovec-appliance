//! Raw HTTP and SSE helpers for the endpoint tests.

use std::net::SocketAddr;

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use crate::{
    server::{HarnessError, HarnessResult},
    wire::read_with_timeout,
};

/// Parses the data payloads of an SSE body into JSON values.
///
/// # Errors
///
/// Returns [`HarnessError::Json`] when a data payload is not JSON.
pub fn sse_events(body: &str) -> HarnessResult<Vec<Value>> {
    let events = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, serde_json::Error>>()?;
    Ok(events)
}

/// Posts a chunked request over a raw TCP connection.
///
/// `reqwest` cannot send a chunked body without an extra stream dependency, so
/// this helper writes HTTP/1.1 framing directly. It returns the raw response.
///
/// # Errors
///
/// Returns [`HarnessError::Io`] when the connection or a write fails.
pub async fn post_chunked(address: SocketAddr, body: &[u8]) -> HarnessResult<String> {
    let mut stream = TcpStream::connect(address).await?;
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAccept: \
         application/json, text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: \
         close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    for chunk in body.chunks(64 * 1024) {
        let head = format!("{:X}\r\n", chunk.len());
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(chunk).await?;
        stream.write_all(b"\r\n").await?;
    }
    stream.write_all(b"0\r\n\r\n").await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}

/// Sends a POST head with a declared body length and withholds the body.
///
/// The response is read within a bounded timeout, so a server that waits for
/// the body fails the test instead of hanging it. This proves admission runs
/// before the body arrives rather than after a full upload.
///
/// # Errors
///
/// Returns [`HarnessError::Io`] when the connection or a write fails, and
/// [`HarnessError::Timeout`] when no response arrives before the deadline.
pub async fn post_pending_body(
    address: SocketAddr,
    content_length: usize,
) -> HarnessResult<String> {
    let mut stream = TcpStream::connect(address).await?;
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAccept: \
         application/json, text/event-stream\r\nContent-Length: {content_length}\r\nConnection: \
         close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    stream.write_all(b"{").await?;
    read_with_timeout(&mut stream, "the denial arrives before the body").await
}

/// Returns the status code from a raw HTTP response.
///
/// # Errors
///
/// Returns [`HarnessError::MissingValue`] when the response does not start
/// with a status line.
pub fn raw_status(response: &str) -> HarnessResult<u16> {
    response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| HarnessError::MissingValue("status line".to_owned()))
}
