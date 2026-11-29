//! Negotiation, media-type, body-bound, and admission partition tests.
//!
//! The cases table in the `ExecPlan` names each partition. These tests pin the
//! ones a client can reach over the socket, including the rows EP-M1 added for
//! behaviour the specification leaves to the implementation.

mod common;

use common::{
    TestServer,
    content_type,
    has_session_header,
    raw::{post_chunked, raw_status},
    requests::{MODERN_VERSION, ModernCall, modern_call},
    wire::at,
};
use pretty_assertions::assert_eq;
use repovec_mcpd::{
    application::Denial,
    testing::{AcceptingAdmission, DenyingAdmission, FakeBackend},
};
use reqwest::StatusCode;
use rstest::rstest;
use serde_json::{Value, json};

/// A body larger than the 1 MiB limit.
fn oversized_body() -> Vec<u8> { vec![b'a'; 1_200_000] }

#[tokio::test]
async fn an_unsupported_version_is_refused_with_the_supported_list() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2099-01-01")
        .header("Mcp-Method", "tools/list")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": { "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2099-01-01",
                "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {}
            } }
        }))
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "an unsupported version is a client error"
    );
    let body: Value = response.json().await.expect("the error is JSON");
    assert_eq!(
        at(&body, "/error/code"),
        json!(-32022),
        "the error identifies an unsupported protocol version"
    );
    assert_eq!(
        at(&body, "/error/data/supported"),
        json!(["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"]),
        "the error lists every supported version"
    );
}

#[tokio::test]
async fn a_header_and_meta_version_mismatch_is_refused() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MODERN_VERSION)
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", "echo")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "echo",
                "arguments": {},
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2025-11-25",
                    "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        }))
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a header and body version mismatch is a client error"
    );
    let body: Value = response.json().await.expect("the error is JSON");
    assert_eq!(
        at(&body, "/error/code"),
        json!(-32020),
        "the error identifies a header mismatch"
    );
}

#[tokio::test]
async fn an_unimplemented_method_returns_method_not_found() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MODERN_VERSION)
        .header("Mcp-Method", "tools/nope")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/nope",
            "params": { "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
                "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {}
            } }
        }))
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "an unimplemented method is reported as not found"
    );
    let body: Value = response.json().await.expect("the error is JSON");
    assert_eq!(
        at(&body, "/error/code"),
        json!(-32601),
        "the JSON-RPC error identifies an unknown method"
    );
}

#[tokio::test]
async fn a_modern_request_without_standard_headers_is_refused() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let mut request = modern_call(server.client(), &server.url(), ModernCall::new(4, "echo"))
        .build()
        .expect("the request builds");
    request.headers_mut().remove("mcp-method");
    let response = server
        .client()
        .execute(request)
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a modern request must carry the SEP-2243 method header"
    );
    let body: Value = response.json().await.expect("the error is JSON");
    assert_eq!(
        at(&body, "/error/code"),
        json!(-32020),
        "a missing standard header is a header mismatch"
    );
}

#[tokio::test]
async fn a_post_without_both_accepted_media_types_is_refused() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("MCP-Protocol-Version", MODERN_VERSION)
        .body("{}")
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::NOT_ACCEPTABLE,
        "the client must accept both response modes"
    );
}

#[tokio::test]
async fn a_non_json_content_type_is_refused() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "text/plain")
        .header("Accept", "application/json, text/event-stream")
        .body("{}")
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "the endpoint accepts JSON request bodies only"
    );
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused_with_content_length() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(oversized_body())
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "a body over the limit is refused before parsing"
    );
}

#[tokio::test]
async fn a_chunked_body_over_the_limit_is_refused() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;

    let response = post_chunked(server.address(), &oversized_body()).await;

    assert_eq!(
        raw_status(&response),
        413,
        "the body limit applies to chunked encoding too"
    );
}

#[tokio::test]
async fn a_subpath_is_not_an_mcp_route() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .get(format!("http://{}/mcp/missing", server.address()))
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "only the exact /mcp path is a route"
    );
}

#[tokio::test]
async fn an_unknown_path_returns_not_found() {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await;
    let response = server
        .client()
        .get(format!("http://{}/other", server.address()))
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "no second MCP route exists"
    );
}

#[rstest]
#[case::unauthorized(Denial::Unauthorized, StatusCode::UNAUTHORIZED)]
#[case::forbidden(Denial::Forbidden, StatusCode::FORBIDDEN)]
#[case::unavailable(Denial::Unavailable, StatusCode::SERVICE_UNAVAILABLE)]
#[tokio::test]
async fn a_denial_returns_its_status_before_the_protocol(
    #[case] denial: Denial,
    #[case] expected: StatusCode,
) {
    let server = TestServer::start(FakeBackend::new(), DenyingAdmission::new(denial)).await;
    let response = modern_call(server.client(), &server.url(), ModernCall::new(5, "echo"))
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        expected,
        "the denial status is returned before the protocol service runs"
    );
    assert!(
        !has_session_header(&response),
        "a denial must not carry a session header"
    );
    assert_eq!(
        response.text().await.expect("the denial body is read"),
        denial.category(),
        "the denial body names the category"
    );
    assert!(
        server.backend().calls().is_empty(),
        "a denied request must not reach the backend"
    );
}

#[tokio::test]
async fn closed_admission_refuses_an_oversized_body_before_reading_it() {
    let server = TestServer::start(FakeBackend::new(), DenyingAdmission::unavailable()).await;
    let response = server
        .client()
        .post(server.url())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(oversized_body())
        .send()
        .await
        .expect("the request is sent");

    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "admission answers before the body bound can return 413"
    );
    assert!(
        content_type(&response).is_empty() || content_type(&response) == "text/plain",
        "the denial response is not an MCP payload"
    );
}
