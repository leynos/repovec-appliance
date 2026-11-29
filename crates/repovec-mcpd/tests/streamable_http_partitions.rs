//! Negotiation, media-type, body-bound, and admission partition tests.
//!
//! The cases table in the `ExecPlan` names each partition. Most rows share one
//! table here, so the status contract is stated once and each row differs only
//! in its request and expected outcome. The chunked-body and denial cases keep
//! their own tests because they observe more than a status.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use pretty_assertions::assert_eq;
use repovec_mcpd::{
    application::Denial,
    testing::{AcceptingAdmission, DenyingAdmission, FakeBackend},
};
use repovec_mcpd_test_support::{
    HarnessResult,
    TestServer,
    at,
    content_type,
    has_session_header,
    partition_support::{Post, modern_call_body, oversized_body, send_post},
    raw::{post_chunked, raw_status},
    requests::{MODERN_VERSION, ModernCall, modern_call},
};
use reqwest::StatusCode;
use rstest::rstest;
use serde_json::{Value, json};

/// How a table case admits its request.
enum Role {
    /// A policy that admits every request.
    Accepting,
    /// A policy that refuses every request with the given denial.
    Denial(Denial),
}

/// The request a table case sends.
enum Target {
    /// A prepared POST.
    Post(Post<'static>),
    /// A GET to the given path.
    Get(&'static str),
}

/// What a table case expects after its request.
enum Expect {
    /// Only the HTTP status matters.
    Status(StatusCode),
    /// A JSON-RPC error with an optional supported-version list.
    Error {
        /// The expected HTTP status for the error response.
        status: StatusCode,
        /// The expected JSON-RPC error code.
        code: i64,
        /// The expected supported versions, when the case checks them.
        supported: Option<Value>,
    },
    /// A plain-text body with the given content.
    Body(&'static str),
}

/// One row of the partition status contract.
struct Case {
    /// The case name used in assertion diagnostics.
    name: &'static str,
    /// The admission policy.
    role: Role,
    /// The request.
    target: Target,
    /// The expected outcome.
    expect: Expect,
}

/// Returns the HTTP status a case expects.
const fn expected_status(expect: &Expect) -> StatusCode {
    match expect {
        Expect::Status(status) | Expect::Error { status, .. } => *status,
        Expect::Body(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// Asserts the JSON-RPC error shape a case expects.
fn assert_error(
    body: &Value,
    code: i64,
    supported: Option<&Value>,
    name: &str,
) -> HarnessResult<()> {
    assert_eq!(
        at(body, "/error/code")?,
        json!(code),
        "the case '{name}' produces its stated JSON-RPC error"
    );
    if let Some(expected) = supported {
        assert_eq!(
            at(body, "/error/data/supported")?,
            *expected,
            "the case '{name}' lists every supported version"
        );
    }
    Ok(())
}

/// Returns the version-negotiation rows.
fn version_cases() -> Vec<Case> {
    let supported = json!(["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"]);
    vec![
        Case {
            name: "unsupported version",
            role: Role::Accepting,
            target: Target::Post(
                Post::json(
                    "2099-01-01",
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/list",
                        "params": { "_meta": {
                            "io.modelcontextprotocol/protocolVersion": "2099-01-01",
                            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                            "io.modelcontextprotocol/clientCapabilities": {}
                        } }
                    }),
                )
                .method("tools/list"),
            ),
            expect: Expect::Error {
                status: StatusCode::BAD_REQUEST,
                code: -32022,
                supported: Some(supported),
            },
        },
        Case {
            name: "header and metadata mismatch",
            role: Role::Accepting,
            target: Target::Post(
                Post::json(
                    MODERN_VERSION,
                    &json!({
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
                    }),
                )
                .method("tools/call")
                .name("echo"),
            ),
            expect: Expect::Error {
                status: StatusCode::BAD_REQUEST,
                code: -32020,
                supported: None,
            },
        },
    ]
}

/// Returns the method-dispatch rows.
fn method_cases() -> Vec<Case> {
    vec![
        Case {
            name: "unimplemented method",
            role: Role::Accepting,
            target: Target::Post(
                Post::json(
                    MODERN_VERSION,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/nope",
                        "params": { "_meta": {
                            "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
                            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                            "io.modelcontextprotocol/clientCapabilities": {}
                        } }
                    }),
                )
                .method("tools/nope"),
            ),
            expect: Expect::Error {
                status: StatusCode::NOT_FOUND,
                code: -32601,
                supported: None,
            },
        },
        Case {
            name: "missing standard header",
            role: Role::Accepting,
            target: Target::Post(Post::json(MODERN_VERSION, &modern_call_body(4))),
            expect: Expect::Error {
                status: StatusCode::BAD_REQUEST,
                code: -32020,
                supported: None,
            },
        },
        Case {
            name: "missing tool name header",
            role: Role::Accepting,
            target: Target::Post(
                Post::json(MODERN_VERSION, &modern_call_body(6)).method("tools/call"),
            ),
            expect: Expect::Error {
                status: StatusCode::BAD_REQUEST,
                code: -32020,
                supported: None,
            },
        },
    ]
}

/// Returns the media-type rows.
fn media_cases() -> Vec<Case> {
    vec![
        Case {
            name: "missing Accept",
            role: Role::Accepting,
            target: Target::Post(Post::json(MODERN_VERSION, &json!({})).without_accept()),
            expect: Expect::Status(StatusCode::NOT_ACCEPTABLE),
        },
        Case {
            name: "one-sided Accept",
            role: Role::Accepting,
            target: Target::Post(Post::json(MODERN_VERSION, &json!({})).accept("application/json")),
            expect: Expect::Status(StatusCode::NOT_ACCEPTABLE),
        },
        Case {
            name: "non-JSON content type",
            role: Role::Accepting,
            target: Target::Post(Post::json(MODERN_VERSION, &json!({})).content_type("text/plain")),
            expect: Expect::Status(StatusCode::UNSUPPORTED_MEDIA_TYPE),
        },
    ]
}

/// Returns the body-bound and routing rows.
fn bound_and_route_cases() -> Vec<Case> {
    vec![
        Case {
            name: "body over the limit",
            role: Role::Accepting,
            target: Target::Post(Post::bytes(MODERN_VERSION, oversized_body())),
            expect: Expect::Status(StatusCode::PAYLOAD_TOO_LARGE),
        },
        Case {
            name: "subpath",
            role: Role::Accepting,
            target: Target::Get("/mcp/missing"),
            expect: Expect::Status(StatusCode::NOT_FOUND),
        },
        Case {
            name: "unknown path",
            role: Role::Accepting,
            target: Target::Get("/other"),
            expect: Expect::Status(StatusCode::NOT_FOUND),
        },
    ]
}

/// Returns the closed-admission row.
fn admission_cases() -> Vec<Case> {
    vec![Case {
        name: "closed admission with an oversized body",
        role: Role::Denial(Denial::Unavailable),
        target: Target::Post(Post::bytes(MODERN_VERSION, oversized_body())),
        expect: Expect::Body("unavailable"),
    }]
}

/// Builds every table row.
fn cases() -> Vec<Case> {
    let mut all = version_cases();
    all.extend(method_cases());
    all.extend(media_cases());
    all.extend(bound_and_route_cases());
    all.extend(admission_cases());
    all
}

#[tokio::test]
async fn the_partition_status_contract_holds() -> HarnessResult<()> {
    for case in cases() {
        let server = match case.role {
            Role::Accepting => {
                TestServer::start(FakeBackend::new(), AcceptingAdmission::new("alice")).await?
            }
            Role::Denial(denial) => {
                TestServer::start(FakeBackend::new(), DenyingAdmission::new(denial)).await?
            }
        };
        let response = match case.target {
            Target::Post(post) => send_post(&server, post).await?,
            Target::Get(path) => {
                server
                    .client()
                    .get(format!("http://{}{path}", server.address()))
                    .send()
                    .await?
            }
        };
        let expected = expected_status(&case.expect);

        assert_eq!(
            response.status(),
            expected,
            "the case '{}' must produce its stated status",
            case.name
        );
        match case.expect {
            Expect::Status(_) => {}
            Expect::Error {
                code, supported, ..
            } => {
                let body: Value = response.json().await?;
                assert_error(&body, code, supported.as_ref(), case.name)?;
            }
            Expect::Body(text) => {
                assert_eq!(
                    response.text().await?,
                    text,
                    "the case '{}' produces its stated body",
                    case.name
                );
            }
        }
    }
    Ok(())
}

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

#[rstest]
#[case::unauthorized(Denial::Unauthorized, StatusCode::UNAUTHORIZED)]
#[case::forbidden(Denial::Forbidden, StatusCode::FORBIDDEN)]
#[case::unavailable(Denial::Unavailable, StatusCode::SERVICE_UNAVAILABLE)]
#[tokio::test]
async fn a_denial_returns_its_status_before_the_protocol(
    #[case] denial: Denial,
    #[case] expected: StatusCode,
) -> HarnessResult<()> {
    let server = TestServer::start(FakeBackend::new(), DenyingAdmission::new(denial)).await?;
    let response = modern_call(server.client(), &server.url(), ModernCall::new(5, "echo"))
        .send()
        .await?;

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
        response.text().await?,
        denial.category(),
        "the denial body names the category"
    );
    assert!(
        server.backend().calls().is_empty(),
        "a denied request must not reach the backend"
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
