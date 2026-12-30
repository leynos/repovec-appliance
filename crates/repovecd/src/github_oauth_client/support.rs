//! Response handling and request-shaping helpers for the OAuth adapter.
//!
//! It bounds bodies, decodes wire types, and classifies OAuth outcomes.

use std::io::Read;

use oauth2::reqwest::{StatusCode, blocking::Response};
use repovec_core::github_oauth::{IssuedCredential, TokenPollOutcome, classify_device_flow_error};
use serde::de::DeserializeOwned;
use tracing::Span;

use super::{
    OAuthClientError,
    RefreshResponse,
    observability::info_adapter_failure,
    wire::TokenResponseWire,
};

/// Accepts successful device-code statuses and records failures on the span.
/// For example, `200 OK` succeeds while `502` becomes `UnexpectedStatus`.
pub(super) fn ensure_device_code_status(
    status: StatusCode,
    span: &Span,
) -> Result<(), OAuthClientError> {
    if status.is_success() {
        return Ok(());
    }
    info_adapter_failure(span, status);
    Err(OAuthClientError::UnexpectedStatus {
        endpoint: "device-code",
        status,
    })
}

/// Interprets an OAuth poll body according to its HTTP status and error code.
/// For example, `authorization_pending` yields `AuthorizationPending`.
pub(super) fn token_poll_outcome(
    body: TokenResponseWire,
    is_success: bool,
) -> Result<TokenPollOutcome, OAuthClientError> {
    if body.is_conflicting() {
        return Err(OAuthClientError::ConflictingTokenResponse);
    }
    if let Some(error) = body.oauth_error() {
        return classify_device_flow_error(error.code)
            .ok_or(OAuthClientError::UnsupportedOAuthError);
    }
    if is_success {
        return body.into_issued().map(TokenPollOutcome::Authorized);
    }
    Err(OAuthClientError::ReadTokenErrorWithoutErrorField)
}

/// Returns whether `status` can carry a terminal refresh OAuth outcome.
fn is_classifiable_refresh_status(status: StatusCode) -> bool {
    status.is_success() || status == StatusCode::BAD_REQUEST || status == StatusCode::UNAUTHORIZED
}

/// Maps a terminal refresh OAuth error code to its outcome.
fn refresh_error_outcome(error: &str) -> Result<RefreshResponse, OAuthClientError> {
    match error {
        "bad_refresh_token" | "invalid_grant" => Ok(RefreshResponse::Rejected),
        _ => Err(OAuthClientError::UnsupportedOAuthError),
    }
}

/// Validates that an expiring replacement carries a new refresh token.
fn validate_refresh_replacement(
    issued: IssuedCredential,
) -> Result<RefreshResponse, OAuthClientError> {
    let has_refresh = issued
        .refresh_token
        .as_ref()
        .is_some_and(|token| !token.secret().is_empty());
    // GitHub's rotation contract invalidates the previous refresh token once a
    // refresh succeeds; an expiring replacement without a new refresh token can
    // never be refreshed again.
    if issued.lifetime.access.is_some() && !has_refresh {
        return Err(OAuthClientError::ExpiringRefreshWithoutToken);
    }
    Ok(RefreshResponse::Refreshed(issued))
}

/// Interprets a refresh body according to its status and OAuth outcome.
///
/// A refresh credential is rejected only by a successful response carrying a
/// terminal OAuth error, or by a `400`/`401` response that names one. Every
/// other non-success status, including `403`, `429`, and `5xx`, is an adapter
/// error. GitHub rotates the refresh token once an exchange succeeds, so an
/// uncertain exchange may already have consumed the pair; the lifecycle treats
/// it as unreplayable and retires it rather than risking a second exchange.
pub(super) fn refresh_outcome(
    body: TokenResponseWire,
    status: StatusCode,
) -> Result<RefreshResponse, OAuthClientError> {
    if body.is_conflicting() {
        return Err(OAuthClientError::ConflictingTokenResponse);
    }
    if !is_classifiable_refresh_status(status) {
        return Err(OAuthClientError::UnexpectedStatus {
            endpoint: "token",
            status,
        });
    }
    if let Some(error) = body.error.as_deref() {
        return refresh_error_outcome(error);
    }
    if status.is_success() {
        return validate_refresh_replacement(body.into_issued()?);
    }
    Err(OAuthClientError::ReadTokenErrorWithoutErrorField)
}

/// Reads a response body through a hard cap.
pub(super) fn read_body(
    response: Response,
    limit: u64,
    endpoint: &'static str,
) -> Result<Vec<u8>, OAuthClientError> {
    if response
        .content_length()
        .is_some_and(|declared| declared > limit)
    {
        return Err(OAuthClientError::ResponseTooLarge { endpoint });
    }
    let mut body = Vec::new();
    response
        .take(limit.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(OAuthClientError::ReadBody)?;
    if u64::try_from(body.len()).unwrap_or(u64::MAX) > limit {
        return Err(OAuthClientError::ResponseTooLarge { endpoint });
    }
    Ok(body)
}

/// Decodes a bounded response body into its wire type.
pub(super) fn decode<T: DeserializeOwned>(
    body: &[u8],
    endpoint: &'static str,
) -> Result<T, OAuthClientError> {
    serde_json::from_slice(body).map_err(|error| OAuthClientError::DecodeResponse {
        endpoint,
        line: error.line(),
        column: error.column(),
    })
}

/// Counts non-empty whitespace-separated scope names for span metadata.
/// For example, `repo read:org` produces the count `2`.
pub(super) fn scope_count(scopes: &str) -> usize {
    scopes
        .split_whitespace()
        .filter(|scope| !scope.is_empty())
        .count()
}

/// Joins scope names with the space separator expected by the request API.
/// For example, scope names `repo` and `read:org` become `repo read:org`.
pub(super) fn join_scopes<I, S>(scopes: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut joined = String::new();
    for scope in scopes {
        if !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(scope.as_ref());
    }
    joined
}
