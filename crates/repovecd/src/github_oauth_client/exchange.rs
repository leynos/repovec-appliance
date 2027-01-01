//! Upstream `oauth2`-driven GitHub refresh and device-authorization exchanges.
//!
//! The crate builds the form requests, applies RFC 6749 status rules, and
//! decodes typed responses. This module supplies GitHub's response and error
//! types and translates the upstream results into the domain values.

use oauth2::{
    AuthType,
    Client,
    DeviceAuthorizationResponse,
    DeviceAuthorizationUrl,
    EmptyExtraDeviceAuthorizationFields,
    EndpointNotSet,
    EndpointSet,
    RefreshToken as OAuthRefreshToken,
    RequestTokenError,
    Scope,
    StandardRevocableToken,
    TokenUrl,
    basic::BasicTokenIntrospectionResponse,
    reqwest::StatusCode,
};
use repovec_core::github_oauth::{
    ClientId,
    DeviceAuthorization,
    DeviceCode,
    UserCode,
    lifecycle::RefreshToken,
};

use super::{
    OAuthClientError,
    RefreshResponse,
    token::{GitHubErrorResponse, GitHubTokenResponse},
    token_outcomes::{
        is_classifiable_refresh_status,
        refresh_outcome_from_error,
        refresh_outcome_from_success,
    },
    transport::OAuthHttpClient,
};

/// Upstream client specialized for GitHub's refresh and device grants.
///
/// Introspection and revocation are never invoked; the upstream placeholder
/// types satisfy `Client`'s generic contract.
pub(super) type UpstreamClient = Client<
    GitHubErrorResponse,
    GitHubTokenResponse,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    GitHubErrorResponse,
    EndpointNotSet,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointSet,
>;

/// Builds the upstream client for a public GitHub OAuth app.
///
/// GitHub's device and refresh grants take the client identifier in the form
/// body with no client secret, so the client uses `AuthType::RequestBody`.
pub(super) fn upstream_client(
    client_id: &ClientId,
    token_url: TokenUrl,
    device_code_url: DeviceAuthorizationUrl,
) -> UpstreamClient {
    Client::new(oauth2::ClientId::new(client_id.as_str().to_owned()))
        .set_auth_type(AuthType::RequestBody)
        .set_token_uri(token_url)
        .set_device_authorization_url(device_code_url)
}

/// Runs one upstream device-authorization request.
pub(super) fn request_device_code(
    client: &UpstreamClient,
    transport: &OAuthHttpClient<'_>,
    scopes: &[String],
) -> Result<DeviceAuthorization, OAuthClientError> {
    let request = client
        .exchange_device_code()
        .add_scopes(scopes.iter().map(|scope| Scope::new(scope.clone())));
    match request.request::<_, EmptyExtraDeviceAuthorizationFields>(transport) {
        Ok(response) => Ok(device_authorization(&response)),
        Err(error) => Err(map_device_error(error, transport)),
    }
}

/// Runs one upstream refresh exchange.
pub(super) fn refresh(
    client: &UpstreamClient,
    transport: &OAuthHttpClient<'_>,
    refresh_token: &RefreshToken,
) -> Result<RefreshResponse, OAuthClientError> {
    let token = OAuthRefreshToken::new(refresh_token.secret().to_owned());
    let request = client.exchange_refresh_token(&token);
    match request.request(transport) {
        Ok(response) => {
            let status = transport.last_status().unwrap_or(StatusCode::OK);
            refresh_outcome_from_success(response, status)
        }
        Err(RequestTokenError::ServerResponse(error)) => {
            let status = transport.last_status().unwrap_or(StatusCode::BAD_REQUEST);
            refresh_outcome_from_error(&error, status)
        }
        Err(error) => Err(map_refresh_request_error(error, transport)),
    }
}

/// Converts an upstream device authorization into the domain value.
fn device_authorization(
    response: &DeviceAuthorizationResponse<EmptyExtraDeviceAuthorizationFields>,
) -> DeviceAuthorization {
    DeviceAuthorization {
        device_code: DeviceCode::new(response.device_code().secret().to_owned()),
        user_code: UserCode::new(response.user_code().secret().to_owned()),
        verification_uri: response.verification_uri().to_string(),
        expires_in: response.expires_in(),
        interval: response.interval(),
    }
}

/// Endpoint-specific request-error policy for one upstream exchange.
#[derive(Clone, Copy)]
struct RequestErrorPolicy {
    /// OAuth endpoint name used in diagnostics.
    endpoint: &'static str,
    /// Classifies a status as unexpected for this exchange.
    is_unexpected_status: fn(StatusCode) -> bool,
}

/// Error policy for the device-authorization endpoint.
const DEVICE_CODE_POLICY: RequestErrorPolicy = RequestErrorPolicy {
    endpoint: "device-code",
    is_unexpected_status: |status| !status.is_success(),
};

/// Error policy for the token endpoint refresh exchange.
const REFRESH_POLICY: RequestErrorPolicy = RequestErrorPolicy {
    endpoint: "token",
    is_unexpected_status: |status| !is_classifiable_refresh_status(status),
};

/// Maps a device-authorization request error into the adapter taxonomy.
fn map_device_error(
    error: RequestTokenError<OAuthClientError, GitHubErrorResponse>,
    transport: &OAuthHttpClient<'_>,
) -> OAuthClientError {
    map_request_error(error, transport, DEVICE_CODE_POLICY)
}

/// Maps a refresh request error outside the server-response path.
fn map_refresh_request_error(
    error: RequestTokenError<OAuthClientError, GitHubErrorResponse>,
    transport: &OAuthHttpClient<'_>,
) -> OAuthClientError {
    map_request_error(error, transport, REFRESH_POLICY)
}

/// Maps an upstream request error according to the exchange's policy.
fn map_request_error(
    error: RequestTokenError<OAuthClientError, GitHubErrorResponse>,
    transport: &OAuthHttpClient<'_>,
    policy: RequestErrorPolicy,
) -> OAuthClientError {
    match error {
        RequestTokenError::Request(source) => source,
        RequestTokenError::ServerResponse(_) => status_error(transport, policy.endpoint),
        RequestTokenError::Parse(source, _body) => map_parse_error(
            transport,
            ParsePosition {
                endpoint: policy.endpoint,
                line: source.inner().line(),
                column: source.inner().column(),
            },
            policy.is_unexpected_status,
        ),
        RequestTokenError::Other(_) => {
            map_other_error(transport, policy.endpoint, policy.is_unexpected_status)
        }
    }
}

/// Parsed-body position and endpoint for a decode failure.
#[derive(Clone, Copy)]
struct ParsePosition {
    /// OAuth endpoint name used in diagnostics.
    endpoint: &'static str,
    /// Decoder-reported line.
    line: usize,
    /// Decoder-reported column.
    column: usize,
}

/// Maps a parse failure according to whether the last status is classifiable.
fn map_parse_error(
    transport: &OAuthHttpClient<'_>,
    position: ParsePosition,
    is_unexpected_status: impl Fn(StatusCode) -> bool,
) -> OAuthClientError {
    match transport.last_status() {
        Some(status) if is_unexpected_status(status) => OAuthClientError::UnexpectedStatus {
            endpoint: position.endpoint,
            status,
        },
        _ => OAuthClientError::DecodeResponse {
            endpoint: position.endpoint,
            line: position.line,
            column: position.column,
        },
    }
}

/// Maps an unclassified error according to whether the last status is unexpected.
fn map_other_error(
    transport: &OAuthHttpClient<'_>,
    endpoint: &'static str,
    is_unexpected_status: impl Fn(StatusCode) -> bool,
) -> OAuthClientError {
    match transport.last_status() {
        Some(status) if is_unexpected_status(status) => {
            OAuthClientError::UnexpectedStatus { endpoint, status }
        }
        _ => OAuthClientError::UnacceptableResponse { endpoint },
    }
}

/// Builds an unexpected-status error from the transport's last status.
fn status_error(transport: &OAuthHttpClient<'_>, endpoint: &'static str) -> OAuthClientError {
    transport.last_status().map_or(
        OAuthClientError::UnacceptableResponse { endpoint },
        |status| OAuthClientError::UnexpectedStatus { endpoint, status },
    )
}
