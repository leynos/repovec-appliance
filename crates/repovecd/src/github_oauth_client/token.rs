//! GitHub token responses bound to the upstream `oauth2` token traits.
//!
//! `oauth2` owns OAuth request construction, status rules, and error decoding.
//! This module supplies the `TokenResponse` type that captures GitHub's extra
//! `refresh_token_expires_in` and `200`-status error bodies, and splits GitHub
//! scopes on commas as well as spaces.

use std::time::Duration;

use oauth2::{
    AccessToken as OAuthAccessToken,
    RefreshToken as OAuthRefreshToken,
    Scope,
    TokenResponse,
    TokenType,
};
use repovec_core::github_oauth::{
    AccessToken,
    DeviceFlowErrorCode,
    IssuedCredential,
    lifecycle::{CredentialLifetime, RefreshToken},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::OAuthClientError;

/// Largest lifetime the adapter accepts, in whole seconds.
///
/// The domain computes deadlines with signed 64-bit arithmetic, so a lifetime
/// beyond that range is a typed protocol error rather than a wrapped instant.
const MAX_LIFETIME_SECONDS: u64 = i64::MAX.unsigned_abs();

/// Classified GitHub OAuth error code without the raw server text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GitHubOAuthError {
    /// The operator has not approved the device flow yet.
    AuthorizationPending,
    /// The server asked the client to poll less frequently.
    SlowDown,
    /// The operator denied the authorization request.
    AccessDenied,
    /// The device code expired before approval.
    ExpiredToken,
    /// GitHub's name for an invalid, expired, or rotated refresh credential.
    BadRefreshToken,
    /// RFC 6749 name for a rejected refresh credential.
    InvalidGrant,
    /// Any other code, retained only as an unsupported category.
    Unsupported,
}

impl GitHubOAuthError {
    /// Classifies a raw OAuth error code without retaining its text.
    /// For example, `bad_refresh_token` is terminal for a refresh exchange.
    pub(super) fn classify(raw: &str) -> Self {
        match raw {
            "authorization_pending" => Self::AuthorizationPending,
            "slow_down" => Self::SlowDown,
            "access_denied" => Self::AccessDenied,
            "expired_token" => Self::ExpiredToken,
            "bad_refresh_token" => Self::BadRefreshToken,
            "invalid_grant" => Self::InvalidGrant,
            _ => Self::Unsupported,
        }
    }

    /// Reports whether this code terminates a refresh exchange.
    /// For example, both `bad_refresh_token` and `invalid_grant` do.
    pub(super) const fn is_terminal_refresh(self) -> bool {
        matches!(self, Self::BadRefreshToken | Self::InvalidGrant)
    }

    /// Returns the device-flow category for the poll decision.
    /// For example, `slow_down` maps to the slowdown category.
    pub(super) const fn device_flow_code(self) -> DeviceFlowErrorCode {
        match self {
            Self::AuthorizationPending => DeviceFlowErrorCode::AuthorizationPending,
            Self::SlowDown => DeviceFlowErrorCode::SlowDown,
            Self::AccessDenied => DeviceFlowErrorCode::AccessDenied,
            Self::ExpiredToken => DeviceFlowErrorCode::ExpiredToken,
            Self::BadRefreshToken | Self::InvalidGrant | Self::Unsupported => {
                DeviceFlowErrorCode::Unsupported
            }
        }
    }

    /// Returns the stable wire name used when re-serializing the value.
    const fn wire_name(self) -> &'static str {
        match self {
            Self::AuthorizationPending => "authorization_pending",
            Self::SlowDown => "slow_down",
            Self::AccessDenied => "access_denied",
            Self::ExpiredToken => "expired_token",
            Self::BadRefreshToken => "bad_refresh_token",
            Self::InvalidGrant => "invalid_grant",
            Self::Unsupported => "unsupported",
        }
    }
}

impl Serialize for GitHubOAuthError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.wire_name())
    }
}

impl<'de> Deserialize<'de> for GitHubOAuthError {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::classify(&raw))
    }
}

/// GitHub `token_type` value, compared case-insensitively.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) enum GitHubTokenType {
    /// A bearer token, matching `bearer` in any ASCII case.
    Bearer,
    /// A token type other than bearer.
    Unsupported,
    /// The response omitted `token_type`.
    #[default]
    Missing,
}

impl TokenType for GitHubTokenType {}

impl Serialize for GitHubTokenType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match self {
            Self::Bearer => "bearer",
            Self::Unsupported => "unsupported",
            Self::Missing => "missing",
        })
    }
}

impl<'de> Deserialize<'de> for GitHubTokenType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(if raw.eq_ignore_ascii_case("bearer") {
            Self::Bearer
        } else {
            Self::Unsupported
        })
    }
}

/// Raw GitHub token body before validation and redaction.
#[derive(Deserialize)]
struct RawGitHubTokenResponse {
    /// Access token text, retained only long enough to build the secret type.
    #[serde(default)]
    access_token: Option<String>,
    /// Raw token type before case-insensitive classification.
    #[serde(default)]
    token_type: Option<String>,
    /// Advertised access lifetime in seconds.
    #[serde(default)]
    expires_in: Option<u64>,
    /// Replacement refresh token text.
    #[serde(default)]
    refresh_token: Option<String>,
    /// Advertised refresh lifetime in seconds.
    #[serde(default)]
    refresh_token_expires_in: Option<u64>,
    /// Raw scope text, comma- or space-separated.
    #[serde(default)]
    scope: Option<String>,
    /// Optional OAuth error code.
    #[serde(default)]
    error: Option<String>,
}

/// GitHub token response parsed by upstream `oauth2` token requests.
///
/// `oauth2` supplies the request body and status rules. This type adds
/// GitHub's `refresh_token_expires_in`, accepts a `200` body carrying `error`,
/// and splits scopes on commas as well as spaces. The upstream trait is the
/// extension point intended for non-compliant providers.
#[derive(Clone, Debug, Serialize)]
pub(super) struct GitHubTokenResponse {
    /// Access token, empty when the response carried only an error.
    access_token: OAuthAccessToken,
    /// Whether the body carried an `access_token` member at all.
    has_access_token: bool,
    /// Classified token type.
    token_type: GitHubTokenType,
    /// Advertised access lifetime in seconds.
    expires_in: Option<u64>,
    /// Replacement refresh token, when rotated.
    refresh_token: Option<OAuthRefreshToken>,
    /// Advertised refresh lifetime in seconds, when GitHub sends it.
    refresh_token_expires_in: Option<u64>,
    /// Granted scopes split on commas or spaces.
    #[serde(rename = "scope", skip_serializing_if = "Option::is_none")]
    scopes: Option<Vec<Scope>>,
    /// Classified OAuth error code carried by the body.
    error: Option<GitHubOAuthError>,
}

impl<'de> Deserialize<'de> for GitHubTokenResponse {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawGitHubTokenResponse::deserialize(deserializer)?;
        Ok(Self::from_raw(raw))
    }
}

impl GitHubTokenResponse {
    /// Converts the raw body without retaining any rejected text.
    fn from_raw(raw: RawGitHubTokenResponse) -> Self {
        let has_access_token = raw.access_token.is_some();
        let access_token = OAuthAccessToken::new(raw.access_token.unwrap_or_default());
        let token_type = match raw.token_type {
            None => GitHubTokenType::Missing,
            Some(kind) if kind.eq_ignore_ascii_case("bearer") => GitHubTokenType::Bearer,
            Some(_) => GitHubTokenType::Unsupported,
        };
        let refresh_token = raw.refresh_token.map(OAuthRefreshToken::new);
        let scopes = raw.scope.map(|text| split_scopes(&text));
        let error = raw.error.map(|code| GitHubOAuthError::classify(&code));
        Self {
            access_token,
            has_access_token,
            token_type,
            expires_in: raw.expires_in,
            refresh_token,
            refresh_token_expires_in: raw.refresh_token_expires_in,
            scopes,
            error,
        }
    }

    /// Returns the classified OAuth error carried by the body.
    pub(super) const fn error(&self) -> Option<GitHubOAuthError> { self.error }

    /// Reports whether the body carried both a token and an error code.
    pub(super) const fn is_conflicting(&self) -> bool {
        self.error.is_some() && self.has_access_token
    }

    /// Converts a successful response into the domain credential pair.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the token type is not bearer, the access
    /// token is missing or empty, or an advertised lifetime is unusable.
    pub(super) fn into_issued(self) -> Result<IssuedCredential, OAuthClientError> {
        match self.token_type {
            GitHubTokenType::Bearer => {}
            GitHubTokenType::Missing => return Err(OAuthClientError::MissingTokenType),
            GitHubTokenType::Unsupported => return Err(OAuthClientError::UnsupportedTokenType),
        }
        if !self.has_access_token || self.access_token.secret().is_empty() {
            return Err(OAuthClientError::MissingAccessToken);
        }
        let has_refresh = self.refresh_token.is_some();
        let refresh = self
            .refresh_token
            .as_ref()
            .map(|token| token.secret().to_owned());
        let lifetime =
            credential_lifetime(self.expires_in, self.refresh_token_expires_in, has_refresh)?;
        let scopes: Vec<String> = self
            .scopes
            .unwrap_or_default()
            .into_iter()
            .map(|scope| scope.as_ref().to_owned())
            .collect();
        Ok(IssuedCredential {
            access_token: AccessToken::new(self.access_token.secret().to_owned(), scopes),
            refresh_token: refresh.map(RefreshToken::new),
            lifetime,
        })
    }
}

impl TokenResponse for GitHubTokenResponse {
    type TokenType = GitHubTokenType;

    fn access_token(&self) -> &OAuthAccessToken { &self.access_token }

    fn token_type(&self) -> &Self::TokenType { &self.token_type }

    fn expires_in(&self) -> Option<Duration> { self.expires_in.map(Duration::from_secs) }

    fn refresh_token(&self) -> Option<&OAuthRefreshToken> { self.refresh_token.as_ref() }

    fn scopes(&self) -> Option<&Vec<Scope>> { self.scopes.as_ref() }
}

/// Validates and converts the advertised lifetimes.
fn credential_lifetime(
    access: Option<u64>,
    refresh: Option<u64>,
    has_refresh: bool,
) -> Result<CredentialLifetime, OAuthClientError> {
    if refresh.is_some() && !has_refresh {
        return Err(OAuthClientError::RefreshLifetimeWithoutToken);
    }
    Ok(CredentialLifetime {
        access: access.map(lifetime).transpose()?,
        refresh: refresh.map(lifetime).transpose()?,
    })
}

/// Converts one advertised lifetime, rejecting an unrepresentable value.
const fn lifetime(seconds: u64) -> Result<Duration, OAuthClientError> {
    if seconds > MAX_LIFETIME_SECONDS {
        return Err(OAuthClientError::UnrepresentableLifetime { seconds });
    }
    Ok(Duration::from_secs(seconds))
}

/// Splits returned scopes on commas or spaces, dropping empty entries.
/// For example, `repo,read:org gist` yields three scope names.
fn split_scopes(scopes: &str) -> Vec<Scope> {
    scopes
        .split([',', ' '])
        .filter(|scope| !scope.is_empty())
        .map(|scope| Scope::new(scope.to_owned()))
        .collect()
}

/// GitHub error body decoded by upstream `oauth2` on a non-`200` response.
///
/// `oauth2` requires a non-`200` error body to decode into an `ErrorResponse`;
/// this type keeps only the classified code and never retains free-form server
/// text, so a hostile response cannot leak into diagnostics.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct GitHubErrorResponse {
    /// Classified OAuth error code, when the body named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<GitHubOAuthError>,
}

impl GitHubErrorResponse {
    /// Returns the classified OAuth error code, when present.
    pub(super) const fn code(&self) -> Option<GitHubOAuthError> { self.error }
}

impl std::fmt::Display for GitHubErrorResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GitHub OAuth authorization server returned an error response")
    }
}

impl oauth2::ErrorResponse for GitHubErrorResponse {}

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

#[cfg(test)]
mod tests {
    //! Unit tests for GitHub token response classification.

    use super::{GitHubOAuthError, GitHubTokenResponse, split_scopes};

    #[test]
    fn returned_scopes_accept_github_commas_and_oauth_spaces() {
        let scopes = split_scopes("repo,read:org gist")
            .into_iter()
            .map(|scope| scope.as_ref().to_owned())
            .collect::<Vec<_>>();

        assert_eq!(
            scopes,
            ["repo", "read:org", "gist"],
            "scopes must split on both commas and spaces"
        );
    }

    #[test]
    fn terminal_refresh_error_codes_are_classified() {
        let bad_refresh = GitHubOAuthError::classify("bad_refresh_token");
        let invalid_grant = GitHubOAuthError::classify("invalid_grant");
        let pending = GitHubOAuthError::classify("authorization_pending");

        assert!(
            bad_refresh.is_terminal_refresh(),
            "bad_refresh_token must terminate a refresh exchange"
        );
        assert!(
            invalid_grant.is_terminal_refresh(),
            "invalid_grant must terminate a refresh exchange"
        );
        assert!(
            !pending.is_terminal_refresh(),
            "a device-flow code must not terminate a refresh exchange"
        );
    }

    #[test]
    fn raw_error_text_is_not_retained_in_the_response() {
        let response: GitHubTokenResponse =
            serde_json::from_str(r#"{"error":"gho_secret_sentinel"}"#)
                .expect("an error body should deserialize");

        assert_eq!(
            response.error(),
            Some(GitHubOAuthError::Unsupported),
            "an unknown code must be retained only as the unsupported category"
        );
    }
}
