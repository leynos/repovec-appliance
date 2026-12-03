//! Interoperability smoke with RMCP's own client.
//!
//! The contract tests use `reqwest` so an RMCP client and server cannot agree
//! on a shared defect. These two tests add the complementary check: a current
//! RMCP client completes a tool call through each of its lifecycles.

use pretty_assertions::assert_eq;
use repovec_mcpd::testing::{AcceptingAdmission, FakeBackend};
use repovec_mcpd_test_support::TestServer;
use rmcp::{
    ClientHandler,
    ClientLifecycleMode,
    ClientServiceExt,
    model::{CallToolRequestParams, CallToolResult, ContentBlock, ProtocolVersion},
    transport::{
        StreamableHttpClientTransport,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};

/// A client handler with every default behaviour.
#[derive(Clone, Copy, Debug, Default)]
struct NoopClient;

impl ClientHandler for NoopClient {}

/// Extracts the first text block from a tool result.
fn first_text(result: &CallToolResult) -> &str {
    result
        .content
        .first()
        .and_then(ContentBlock::as_text)
        .map_or("", |text| text.text.as_str())
}

/// Starts a server for the interoperability smoke.
async fn start() -> repovec_mcpd_test_support::HarnessResult<TestServer> {
    TestServer::start(FakeBackend::new(), AcceptingAdmission::new("rmcp-client")).await
}

#[tokio::test]
async fn rmcp_discover_client_completes_a_tool_call() -> repovec_mcpd_test_support::HarnessResult<()>
{
    let server = start().await?;
    let client = NoopClient
        .serve_with_lifecycle(
            StreamableHttpClientTransport::from_config(
                StreamableHttpClientTransportConfig::with_uri(server.url()),
            ),
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("the discover lifecycle completes");

    let result = client
        .call_tool(CallToolRequestParams::new("echo"))
        .await
        .expect("the tool call succeeds");
    assert_eq!(
        first_text(&result),
        "caller=rmcp-client;tool=echo",
        "the modern client reaches the admitted backend"
    );
    client.cancel().await.expect("the client cancels");
    Ok(())
}

#[tokio::test]
async fn rmcp_initialize_client_completes_a_tool_call()
-> repovec_mcpd_test_support::HarnessResult<()> {
    let server = start().await?;
    let client = NoopClient
        .serve_with_lifecycle(
            StreamableHttpClientTransport::from_config(
                StreamableHttpClientTransportConfig::with_uri(server.url()),
            ),
            ClientLifecycleMode::Initialize,
        )
        .await
        .expect("the initialize lifecycle completes");

    let result = client
        .call_tool(CallToolRequestParams::new("echo"))
        .await
        .expect("the tool call succeeds");
    assert_eq!(
        first_text(&result),
        "caller=rmcp-client;tool=echo",
        "the legacy client reaches the admitted backend without a session"
    );
    client.cancel().await.expect("the client cancels");
    Ok(())
}
