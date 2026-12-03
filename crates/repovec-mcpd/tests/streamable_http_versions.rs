//! Version negotiation contract tests for the Streamable HTTP endpoint.
//!
//! Discovery, legacy `initialize`, the unavailable-version fallback, and the
//! ignored session and replay headers are exercised here so the endpoint file
//! stays within the repository's file-size limit.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use pretty_assertions::assert_eq;
use repovec_mcpd::testing::{AcceptingAdmission, FakeBackend};
use repovec_mcpd_test_support::{
    HarnessResult,
    TestServer,
    at,
    has_session_header,
    requests::{
        LEGACY_VERSIONS,
        LegacyCall,
        ModernCall,
        discover,
        legacy_call,
        legacy_initialize,
        modern_call,
    },
};
use reqwest::StatusCode;
use rstest::rstest;
use serde_json::{Value, json};

#[tokio::test]
async fn server_discover_lists_the_supported_versions_and_tools() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;
    let response = discover(server.client(), &server.url(), 3).send().await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "server/discover must succeed before any other request"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/result/supportedVersions")?,
        json!(["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"]),
        "discover lists the modern revision and the three legacy revisions in order"
    );
    assert_eq!(
        at(&body, "/result/capabilities")?,
        json!({ "tools": {} }),
        "discover advertises tools only"
    );
    insta::with_settings!(
        { filters => vec![(r#""version": "[^"]+""#, r#""version": "[version]""#)] },
        { insta::assert_json_snapshot!("server_discover", body); }
    );
    Ok(())
}

#[rstest]
#[case::newest_legacy(LEGACY_VERSIONS[0])]
#[case::middle_legacy(LEGACY_VERSIONS[1])]
#[case::oldest_legacy(LEGACY_VERSIONS[2])]
#[tokio::test]
async fn a_legacy_client_initializes_and_calls_without_a_session(
    #[case] version: &str,
) -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;

    let initialize = legacy_initialize(server.client(), &server.url(), version, 10)
        .send()
        .await?;
    assert_eq!(
        initialize.status(),
        StatusCode::OK,
        "initialize must succeed for {version}"
    );
    assert!(
        !has_session_header(&initialize),
        "initialize must not issue a session header for {version}"
    );
    let initialize_body: Value = initialize.json().await?;
    assert_eq!(
        at(&initialize_body, "/result/protocolVersion")?,
        json!(version),
        "the server negotiates the requested legacy version"
    );

    let call = legacy_call(server.client(), &server.url(), LegacyCall::new(version, 11))
        .send()
        .await?;
    assert_eq!(
        call.status(),
        StatusCode::OK,
        "a legacy tool call must succeed without a session for {version}"
    );
    assert!(
        !has_session_header(&call),
        "a legacy tool call must not issue a session header for {version}"
    );
    let call_body: Value = call.json().await?;
    assert_eq!(
        at(&call_body, "/result/content/0/text")?,
        json!("caller=alice;tool=echo"),
        "the legacy call reaches the admitted caller's backend"
    );
    Ok(())
}

#[tokio::test]
async fn received_session_and_replay_headers_change_nothing() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;
    let response = modern_call(server.client(), &server.url(), ModernCall::new(4, "echo"))
        .header("Mcp-Session-Id", "bogus-session")
        .header("Last-Event-ID", "9")
        .send()
        .await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a received session header must be ignored"
    );
    assert!(
        !has_session_header(&response),
        "the server must not echo or issue a session header"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/id")?,
        json!(4),
        "the response still answers the request"
    );
    Ok(())
}

#[tokio::test]
async fn an_initialize_with_an_unavailable_version_falls_back() -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?;
    let response = legacy_initialize(server.client(), &server.url(), "2024-11-05", 7)
        .send()
        .await?;

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "initialize does not reject an unavailable version"
    );
    assert!(
        !has_session_header(&response),
        "the fallback still issues no session header"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/result/protocolVersion")?,
        json!("2025-11-25"),
        "RMCP falls back to the newest supported handshake version"
    );
    Ok(())
}
