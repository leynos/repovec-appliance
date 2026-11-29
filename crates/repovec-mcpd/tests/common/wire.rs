//! Assertion, readiness, and wire helpers shared by the endpoint tests.

use std::{fmt::Display, net::SocketAddr, time::Duration};

use serde_json::Value;
use tokio::{io::AsyncReadExt, net::TcpStream, sync::oneshot, time::timeout};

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

/// Reads a response within a short timeout, failing the test if it is absent.
pub async fn read_with_timeout(stream: &mut TcpStream, context: &str) -> String {
    let mut response = String::new();
    required(
        required(
            timeout(Duration::from_secs(2), stream.read_to_string(&mut response)).await,
            context,
        ),
        "the response is read",
    );
    response
}
