//! Assertion, readiness, and wire helpers for the endpoint tests.

use std::{net::SocketAddr, time::Duration};

use serde_json::Value;
use tokio::{io::AsyncReadExt, net::TcpStream, sync::oneshot, time::timeout};

use crate::server::{HarnessError, HarnessResult};

/// Returns the value at a JSON pointer.
///
/// # Errors
///
/// Returns [`HarnessError::MissingValue`] when the pointer matches nothing.
pub fn at(value: &Value, path: &str) -> HarnessResult<Value> {
    value
        .pointer(path)
        .cloned()
        .ok_or_else(|| HarnessError::MissingValue(path.to_owned()))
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

/// Reads a response within a short timeout.
///
/// # Errors
///
/// Returns [`HarnessError::Timeout`] when no response arrives within two
/// seconds, and [`HarnessError::Io`] when the stream cannot be read.
pub async fn read_with_timeout(stream: &mut TcpStream, context: &str) -> HarnessResult<String> {
    let mut response = String::new();
    timeout(Duration::from_secs(2), stream.read_to_string(&mut response))
        .await
        .map_err(|_| HarnessError::Timeout(context.to_owned()))??;
    Ok(response)
}
