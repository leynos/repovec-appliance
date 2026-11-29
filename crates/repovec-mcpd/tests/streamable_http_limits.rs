//! Raw-encoding body-limit tests for the Streamable HTTP endpoint.
//!
//! `reqwest` cannot send a chunked body, so the chunked case writes HTTP/1.1
//! framing over a raw TCP connection. The closed-admission case proves the
//! denial answers before the body bound can return 413.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use pretty_assertions::assert_eq;
use repovec_mcpd::testing::{AcceptingAdmission, DenyingAdmission, FakeBackend};
use repovec_mcpd_test_support::{
    HarnessResult,
    TestServer,
    content_type,
    partition_support::{Post, oversized_body, send_post},
    raw::{post_chunked, raw_status},
    requests::MODERN_VERSION,
};
use reqwest::StatusCode;

#[tokio::test]
async fn a_chunked_body_over_the_limit_is_refused() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;

    let response = post_chunked(server.address(), &oversized_body()).await?;

    assert_eq!(
        raw_status(&response)?,
        413,
        "the body limit applies to chunked encoding too"
    );
    Ok(())
}
#[tokio::test]
async fn closed_admission_refuses_an_oversized_body_before_reading_it() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), DenyingAdmission::unavailable()).await?;
    let response = send_post(&server, Post::bytes(MODERN_VERSION, oversized_body())).await?;

    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "admission answers before the body bound can return 413"
    );
    assert!(
        content_type(&response).is_empty() || content_type(&response) == "text/plain",
        "the denial response is not an MCP payload"
    );
    Ok(())
}
