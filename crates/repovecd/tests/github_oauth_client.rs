//! Integration tests for the GitHub OAuth HTTP adapter.
//!
//! They drive real blocking HTTP clients against a loopback OAuth server.

use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

use oauth2_test_server::OAuthTestServer;
use repovec_core::github_oauth::{ClientId, DeviceCode, TokenPollOutcome, lifecycle::RefreshToken};
use repovecd::github_oauth_client::{
    DeviceFlowEndpoints,
    GitHubOAuthClient,
    OAuthClientError,
    RefreshResponse,
};
use serde_json::json;

/// Fixture handles needed to exercise the OAuth HTTP adapter.
struct OAuthFixture {
    /// Runtime driving the fixture server.
    runtime: tokio::runtime::Runtime,
    /// Fixture OAuth server.
    server: OAuthTestServer,
    /// Client under test pointed at the server.
    oauth_client: GitHubOAuthClient,
    /// Registered client identifier.
    client_id: ClientId,
}

/// Starts a fixture OAuth server with a registered device-flow client.
fn oauth_fixture(client_name: &str) -> Result<OAuthFixture, Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Runtime::new()?;
    let server = runtime.block_on(OAuthTestServer::start());
    let registered_client = runtime.block_on(server.register_client(json!({
        "scope": "openid profile",
        "grant_types": ["urn:ietf:params:oauth:grant-type:device_code"],
        "client_name": client_name
    })));
    let oauth_client = GitHubOAuthClient::new(DeviceFlowEndpoints::new(
        server.endpoints.device_code.clone(),
        server.endpoints.device_token.clone(),
    ))?;
    let client_id = ClientId::new(registered_client.client_id);
    Ok(OAuthFixture {
        runtime,
        server,
        oauth_client,
        client_id,
    })
}

/// Checks the fields the fixture server returns for a device authorization.
fn assert_device_authorization_shape(
    authorization: &repovec_core::github_oauth::DeviceAuthorization,
) {
    assert_eq!(
        authorization.interval.as_secs(),
        5,
        "an omitted polling interval uses the five-second default"
    );
    assert_ne!(
        authorization.device_code.secret(),
        "",
        "the device authorization carries a non-empty device code"
    );
    assert_ne!(
        authorization.user_code.as_str(),
        "",
        "the device authorization carries a non-empty user code"
    );
}

#[test]
fn oauth2_test_server_exercises_device_code_request_and_token_poll() {
    let OAuthFixture {
        runtime,
        server,
        oauth_client,
        client_id,
    } = oauth_fixture("repovec-device-flow-integration-test")
        .expect("the OAuth fixture should start");

    let authorization = oauth_client
        .request_device_code(&client_id, ["openid", "profile"], Duration::from_secs(30))
        .expect("device-code request should succeed");
    assert_device_authorization_shape(&authorization);

    let pending = oauth_client
        .poll_token(
            &client_id,
            &authorization.device_code,
            Duration::from_secs(30),
        )
        .expect("unapproved device code should produce a polling outcome");
    assert_eq!(
        pending,
        TokenPollOutcome::AuthorizationPending,
        "an unapproved device code keeps the poll pending"
    );

    runtime.block_on(
        server.approve_device_code(authorization.device_code.secret(), "repovec-test-user"),
    );
    let authorized = oauth_client
        .poll_token(
            &client_id,
            &authorization.device_code,
            Duration::from_secs(30),
        )
        .expect("approved device code should return an access token");
    let TokenPollOutcome::Authorized(issued) = authorized else {
        panic!("approved device code should authorize");
    };

    assert_ne!(
        issued.access_token.secret(),
        "",
        "the authorized token response carries a non-empty access token"
    );
    assert!(
        issued
            .access_token
            .scopes()
            .iter()
            .any(|scope| scope == "openid"),
        "the issued token should include the requested openid scope"
    );
    assert!(
        issued
            .access_token
            .scopes()
            .iter()
            .any(|scope| scope == "profile"),
        "the issued token should include the requested profile scope"
    );
}

#[test]
fn refresh_rotates_the_pair_and_rejects_the_consumed_credential() {
    let OAuthFixture {
        runtime,
        server,
        oauth_client,
        client_id,
    } = oauth_fixture("repovec-refresh-integration-test").expect("the OAuth fixture should start");
    let authorization = oauth_client
        .request_device_code(&client_id, ["openid"], Duration::from_secs(30))
        .expect("device-code request should succeed");
    runtime.block_on(
        server.approve_device_code(authorization.device_code.secret(), "repovec-test-user"),
    );
    let TokenPollOutcome::Authorized(issued) = oauth_client
        .poll_token(
            &client_id,
            &authorization.device_code,
            Duration::from_secs(30),
        )
        .expect("approved device code should return a credential")
    else {
        panic!("approved device code should authorize");
    };
    let refresh = issued
        .refresh_token
        .clone()
        .expect("an expiring token response should include a refresh token");
    // The fixture serves device polling and standard refresh on different
    // paths. Production GitHub uses one token URL for both; the refresh client
    // points at the fixture's generic token endpoint.
    let refresh_client = GitHubOAuthClient::new(DeviceFlowEndpoints::new(
        server.endpoints.device_code.clone(),
        server.endpoints.token.clone(),
    ))
    .expect("the refresh OAuth client should be constructed");

    let rotated = refresh_client
        .refresh_credential(&client_id, &refresh, Duration::from_secs(30))
        .expect("a refresh should succeed");
    let RefreshResponse::Refreshed(replacement) = rotated else {
        panic!("a valid refresh credential should rotate the pair");
    };
    assert_ne!(
        replacement.access_token.secret(),
        issued.access_token.secret(),
        "the replacement access token must differ from the consumed one"
    );
    let replacement_refresh = replacement
        .refresh_token
        .as_ref()
        .expect("an expiring replacement must include a new refresh token");
    assert_ne!(
        replacement_refresh.secret(),
        refresh.secret(),
        "the replacement refresh token must differ from the consumed one"
    );

    let replayed = refresh_client.refresh_credential(&client_id, &refresh, Duration::from_secs(30));

    assert!(
        matches!(replayed, Ok(RefreshResponse::Rejected)),
        "a consumed refresh credential must be rejected, got {replayed:?}"
    );
}

/// Builds a client whose static server answers with malformed JSON.
fn malformed_json_client() -> Result<GitHubOAuthClient, Box<dyn std::error::Error>> {
    let endpoint = malformed_json_endpoint()?;
    GitHubOAuthClient::new(DeviceFlowEndpoints::new(&endpoint, &endpoint)).map_err(Into::into)
}

#[test]
fn malformed_json_responses_report_the_offending_endpoint() {
    let device_code = malformed_json_client()
        .expect("the malformed-JSON fixture should start")
        .request_device_code(&ClientId::new("client"), ["repo"], Duration::from_secs(30));
    assert!(
        matches!(
            device_code,
            Err(OAuthClientError::DecodeResponse {
                endpoint: "device-code",
                ..
            })
        ),
        "malformed device-code JSON must report a decode failure, got {device_code:?}"
    );

    let token = malformed_json_client()
        .expect("the malformed-JSON fixture should start")
        .poll_token(
            &ClientId::new("client"),
            &DeviceCode::new("device"),
            Duration::from_secs(30),
        );
    assert!(
        matches!(
            token,
            Err(OAuthClientError::DecodeResponse {
                endpoint: "token",
                ..
            })
        ),
        "malformed token JSON must report a decode failure, got {token:?}"
    );
}

/// Performs one refresh against a static HTTP response body.
fn refresh_against_static(
    body: &'static str,
) -> Result<Result<RefreshResponse, OAuthClientError>, Box<dyn std::error::Error>> {
    let endpoint = static_response_endpoint(body)?;
    let oauth_client = GitHubOAuthClient::new(DeviceFlowEndpoints::new(&endpoint, &endpoint))?;
    Ok(oauth_client.refresh_credential(
        &ClientId::new("client"),
        &RefreshToken::new("ghr_old"),
        Duration::from_secs(30),
    ))
}

#[test]
fn invalid_refresh_responses_are_rejected() {
    let expiring = refresh_against_static(
        r#"{"access_token":"gho_new","token_type":"bearer","expires_in":60}"#,
    )
    .expect("the static refresh fixture should run");
    assert!(
        matches!(expiring, Err(OAuthClientError::ExpiringRefreshWithoutToken)),
        "an expiring replacement without a refresh token must be rejected, got {expiring:?}"
    );

    let empty_access = refresh_against_static(
        r#"{"access_token":"","token_type":"bearer","expires_in":60,"refresh_token":"ghr_replacement"}"#,
    )
    .expect("the static refresh fixture should run");
    assert!(
        matches!(empty_access, Err(OAuthClientError::MissingAccessToken)),
        "an empty replacement access token must be rejected, got {empty_access:?}"
    );
}

fn malformed_json_endpoint() -> std::io::Result<String> { static_response_endpoint("{") }

fn static_response_endpoint(body: &'static str) -> std::io::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    thread::spawn(move || serve_static_response(&listener, body));
    Ok(format!("http://{address}/oauth"))
}

/// Answers the single request the client under test sends with `body`.
///
/// The helper returns no value because the server thread has no caller to
/// report to; a broken fixture is a test bug, so it panics there. Keeping it
/// out of [`static_response_endpoint`] keeps that fallible function free of
/// panics, which `clippy::panic_in_result_fn` requires.
fn serve_static_response(listener: &TcpListener, body: &str) {
    let (mut stream, _) = match listener.accept() {
        Ok(accepted) => accepted,
        Err(error) => panic!("test server should accept one request: {error}"),
    };
    let mut request = [0_u8; 1024];
    let _bytes_read = match stream.read(&mut request) {
        Ok(bytes_read) => bytes_read,
        Err(error) => panic!("test server should read request: {error}"),
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    if let Err(error) = stream.write_all(response.as_bytes()) {
        panic!("test server should write response: {error}");
    }
}
