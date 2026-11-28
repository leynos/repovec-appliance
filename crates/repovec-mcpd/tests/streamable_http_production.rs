//! Production-gate tests for the shipped, closed composition.
//!
//! The shipped composition must answer 503 to every `/mcp` method before it
//! reads a body. Sending an oversized body distinguishes a pre-body gate from
//! an implementation that admits first and lets RMCP return 413.

mod common;

use std::{net::SocketAddr, time::Duration};

use common::{
    ModernCall,
    content_type,
    has_session_header,
    modern_call,
    report_ready,
    required,
    wait_for_shutdown,
};
use pretty_assertions::assert_eq;
use repovec_mcpd::{
    composition::serve_closed,
    transport::{ServeError, ServeSettings},
};
use reqwest::StatusCode;
use tokio::{sync::oneshot, task::JoinHandle};

/// A body larger than the 1 MiB limit.
fn oversized_body() -> Vec<u8> { vec![b'a'; 1_200_000] }

/// The closed production endpoint for one test.
struct ClosedServer {
    /// The bound address.
    address: SocketAddr,
    /// Triggers shutdown while the handle is alive.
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

    /// Stops the server and waits for its task.
    async fn stop(mut self) {
        self.request_shutdown();
        if let Some(task) = self.task.take()
            && tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .is_err()
        {
            // The server did not stop within the test's budget.
        }
    }

    /// Signals shutdown once.
    fn request_shutdown(&mut self) {
        if let Some(sender) = self.shutdown.take()
            && sender.send(()).is_err()
        {
            // The serving task already ended.
        }
    }
}

impl Drop for ClosedServer {
    fn drop(&mut self) { self.request_shutdown(); }
}

#[tokio::test]
async fn the_shipped_composition_refuses_an_oversized_body_before_reading_it() {
    let server = ClosedServer::start().await;
    let response = reqwest::Client::new()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(oversized_body())
        .send()
        .await
        .expect("the oversized request is sent");

    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the production gate runs before the body bound"
    );
    server.stop().await;
}

#[tokio::test]
async fn the_shipped_composition_refuses_every_mcp_method() {
    let server = ClosedServer::start().await;
    let client = reqwest::Client::new();
    let url = server.url();

    let get = client
        .get(&url)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .expect("the GET request is sent");
    assert_eq!(
        get.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "closed admission takes precedence over RMCP's 405"
    );

    let delete = client
        .delete(&url)
        .send()
        .await
        .expect("the DELETE request is sent");
    assert_eq!(
        delete.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "closed admission answers DELETE as unavailable"
    );

    let call = modern_call(&client, &url, ModernCall::new(1, "echo"))
        .send()
        .await
        .expect("the tool call is sent");
    assert_eq!(
        call.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the shipped composition never serves a tool call"
    );
    assert!(
        !has_session_header(&call),
        "a closed composition must not issue a session header"
    );
    assert_eq!(
        content_type(&call),
        "text/plain",
        "the denial is not an MCP payload"
    );
    assert_eq!(
        call.text().await.expect("the denial body is read"),
        "unavailable",
        "the denial names the closed policy"
    );
    server.stop().await;
}

#[tokio::test]
async fn the_shipped_composition_has_no_second_route() {
    let server = ClosedServer::start().await;
    let response = reqwest::Client::new()
        .get(format!("http://{}/other", server.address))
        .send()
        .await
        .expect("the unknown-path request is sent");

    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "the closed composition still has no second route"
    );
    server.stop().await;
}
