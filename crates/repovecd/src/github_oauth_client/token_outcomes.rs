//! Classification of GitHub token-poll and refresh outcomes.
//!
//! Upstream `oauth2` performs the HTTP request and decodes the body; these
//! helpers interpret the GitHub-specific success and error cases into domain
//! polling and refresh outcomes without retaining server text.

use repovec_core::github_oauth::IssuedCredential;

use super::{
    OAuthClientError,
    token::{GitHubErrorResponse, GitHubOAuthError, GitHubTokenResponse},
};

/// Classifies a single device-token poll response into a polling outcome.
///
/// The upstream polling loop is bypassed for single polls, so this helper
/// applies the same status-independent error classification the adapter has
/// always used: an error code decides the outcome, otherwise success must
/// produce a valid credential.
pub(super) fn device_poll_outcome(
    response: GitHubTokenResponse,
    is_success: bool,
) -> Result<repovec_core::github_oauth::TokenPollOutcome, OAuthClientError> {
    if response.is_conflicting() {
        return Err(OAuthClientError::ConflictingTokenResponse);
    }
    if let Some(error) = response.error() {
        return repovec_core::github_oauth::classify_device_flow_error(error.device_flow_code())
            .ok_or(OAuthClientError::UnsupportedOAuthError);
    }
    if is_success {
        return response
            .into_issued()
            .map(repovec_core::github_oauth::TokenPollOutcome::Authorized);
    }
    Err(OAuthClientError::ReadTokenErrorWithoutErrorField)
}

/// Reports whether a refresh response status can carry a terminal outcome.
pub(super) fn is_classifiable_refresh_status(status: oauth2::reqwest::StatusCode) -> bool {
    status.is_success()
        || status == oauth2::reqwest::StatusCode::BAD_REQUEST
        || status == oauth2::reqwest::StatusCode::UNAUTHORIZED
}

/// Maps a classified refresh error code to its outcome.
const fn refresh_error_outcome(
    code: GitHubOAuthError,
) -> Result<super::RefreshResponse, OAuthClientError> {
    if code.is_terminal_refresh() {
        Ok(super::RefreshResponse::Rejected)
    } else {
        Err(OAuthClientError::UnsupportedOAuthError)
    }
}

/// Validates that an expiring replacement carries a new refresh token.
pub(super) fn validate_refresh_replacement(
    issued: IssuedCredential,
) -> Result<super::RefreshResponse, OAuthClientError> {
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
    Ok(super::RefreshResponse::Refreshed(issued))
}

/// Interprets a refresh response that upstream `oauth2` accepted as `200 OK`.
///
/// GitHub reports an invalid refresh credential as `200` with an `error`
/// member; a body carrying both a token and an error is contradictory and is
/// rejected rather than guessed at.
pub(super) fn refresh_outcome_from_success(
    response: GitHubTokenResponse,
    status: oauth2::reqwest::StatusCode,
) -> Result<super::RefreshResponse, OAuthClientError> {
    if !is_classifiable_refresh_status(status) {
        return Err(OAuthClientError::UnexpectedStatus {
            endpoint: "token",
            status,
        });
    }
    if response.is_conflicting() {
        return Err(OAuthClientError::ConflictingTokenResponse);
    }
    if let Some(error) = response.error() {
        return refresh_error_outcome(error);
    }
    if status.is_success() {
        return validate_refresh_replacement(response.into_issued()?);
    }
    Err(OAuthClientError::ReadTokenErrorWithoutErrorField)
}

/// Interprets a non-`200` refresh response decoded by upstream `oauth2`.
///
/// Only `400` and `401` can carry a terminal rejection. Every other status,
/// including `403`, `429`, and `5xx`, stays uncertain so the lifecycle never
/// retires a pair whose rotation outcome is unknown.
pub(super) fn refresh_outcome_from_error(
    error: &GitHubErrorResponse,
    status: oauth2::reqwest::StatusCode,
) -> Result<super::RefreshResponse, OAuthClientError> {
    if !is_classifiable_refresh_status(status) {
        return Err(OAuthClientError::UnexpectedStatus {
            endpoint: "token",
            status,
        });
    }
    let Some(code) = error.code() else {
        return Err(OAuthClientError::ReadTokenErrorWithoutErrorField);
    };
    refresh_error_outcome(code)
}
